//! An established, encrypted connection.
//!
//! Two tasks own the socket halves: the reader decrypts frames, answers
//! keep-alives and reassembles payloads into [`ConnectionEvent`]s; the
//! writer serialises every outgoing frame and sends the periodic
//! keep-alive. [`ConnectionHandle`] talks to the writer and is cheap to
//! clone, so a file can stream out while events keep arriving.
//!
//! Both tasks run on the ambient tokio runtime.

use std::collections::VecDeque;
use std::time::Duration;

use sendling_proto::connections::bandwidth_upgrade_negotiation_frame::{
    EventType, UpgradePathInfo,
};
use sendling_proto::connections::payload_transfer_frame::payload_header::PayloadType;
use sendling_proto::connections::{
    BandwidthUpgradeNegotiationFrame, OfflineFrame, v1_frame::FrameType,
};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{MissedTickBehavior, interval, timeout};

use crate::frame_io::{FrameReader, FrameWriter, frame_type, v1};
use crate::handshake::PeerEndpoint;
use crate::payload::{FILE_CHUNK_LEN, IncomingPayloads, chunk, header};
use crate::transport::{BoxedReader, BoxedWriter};
use crate::upgrade::{Membership, NewChannel, Responder, UpgradeError};
use crate::{ConnectionError, IncomingFileChunk, PayloadId, frames};

const KEEP_ALIVE_INTERVAL: Duration =
    Duration::from_millis(frames::KEEP_ALIVE_INTERVAL_MILLIS.unsigned_abs() as u64);
const KEEP_ALIVE_TIMEOUT: Duration =
    Duration::from_millis(frames::KEEP_ALIVE_TIMEOUT_MILLIS.unsigned_abs() as u64);
const EVENT_QUEUE: usize = 16;
const COMMAND_QUEUE: usize = 16;

/// Something the peer did.
#[derive(Debug)]
pub enum ConnectionEvent {
    /// A complete BYTES payload (Quick Share frames travel as these).
    Bytes { id: PayloadId, data: Vec<u8> },
    /// One chunk of a FILE payload, in order.
    FileChunk(IncomingFileChunk),
    /// The peer canceled or failed a payload.
    PayloadCanceled(PayloadId),
    /// The connection is over; no event follows.
    Disconnected(DisconnectReason),
}

#[derive(Debug)]
pub enum DisconnectReason {
    /// The peer sent a DISCONNECTION frame.
    Peer,
    /// Nothing arrived within the keep-alive timeout.
    Timeout,
    /// The socket or the decryption failed.
    Failed(ConnectionError),
}

/// The read side of a connection.
#[derive(Debug)]
pub struct Connection {
    events: mpsc::Receiver<ConnectionEvent>,
    handle: ConnectionHandle,
    peer: Option<PeerEndpoint>,
}

/// Sends frames on a connection. Dropping every handle (and the
/// [`Connection`]) closes the socket.
#[derive(Debug, Clone)]
pub struct ConnectionHandle {
    commands: mpsc::Sender<Command>,
    /// New channels for the reader, from whichever side set them up.
    joined: mpsc::Sender<Joined>,
}

enum Command {
    Frame {
        frame: Box<OfflineFrame>,
        written: Option<oneshot::Sender<Result<(), ConnectionError>>>,
    },
    Close {
        closed: oneshot::Sender<()>,
    },
    /// Written even while data frames are held for an upgrade.
    Control(Box<OfflineFrame>),
    /// `LAST_WRITE_TO_PRIOR_CHANNEL` on the old channel, then hold data
    /// frames for `next`.
    BeginSwitch {
        next: BoxedWriter,
        encrypted: bool,
    },
    /// Close the old channel and write on `next`, held frames first.
    FinishSwitch,
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Frame { frame, .. } => f.debug_tuple("Frame").field(frame).finish(),
            Self::Close { .. } => f.write_str("Close"),
            Self::Control(frame) => f.debug_tuple("Control").field(frame).finish(),
            Self::BeginSwitch { .. } => f.write_str("BeginSwitch"),
            Self::FinishSwitch => f.write_str("FinishSwitch"),
        }
    }
}

impl Connection {
    pub(crate) fn spawn(
        reader: FrameReader,
        writer: FrameWriter,
        peer: Option<PeerEndpoint>,
        responder: Option<Responder>,
    ) -> Self {
        let (events_tx, events) = mpsc::channel(EVENT_QUEUE);
        let (commands_tx, commands) = mpsc::channel(COMMAND_QUEUE);
        let (joined_tx, joined) = mpsc::channel(1);
        let handle = ConnectionHandle {
            commands: commands_tx,
            joined: joined_tx,
        };
        tokio::spawn(write_loop(writer, commands));
        tokio::spawn(read_loop(
            reader,
            Loop {
                events: events_tx,
                handle: handle.clone(),
                responder,
                joined,
            },
        ));
        Self {
            events,
            handle,
            peer,
        }
    }

    /// The next event; `None` once [`ConnectionEvent::Disconnected`] was
    /// delivered.
    pub async fn next_event(&mut self) -> Option<ConnectionEvent> {
        self.events.recv().await
    }

    #[must_use]
    pub fn handle(&self) -> ConnectionHandle {
        self.handle.clone()
    }

    /// The peer's `ConnectionRequest`; `None` when we dialed.
    #[must_use]
    pub const fn peer(&self) -> Option<&PeerEndpoint> {
        self.peer.as_ref()
    }
}

impl ConnectionHandle {
    async fn send_frame(&self, frame: OfflineFrame) -> Result<(), ConnectionError> {
        let (written, done) = oneshot::channel();
        self.commands
            .send(Command::Frame {
                frame: Box::new(frame),
                written: Some(written),
            })
            .await
            .map_err(|_| ConnectionError::Closed)?;
        done.await.map_err(|_| ConnectionError::Closed)?
    }

    /// A frame written even while data frames are held for an upgrade.
    async fn control(&self, frame: OfflineFrame) {
        self.command(Command::Control(Box::new(frame))).await;
    }

    /// Hand `command` to the writer, waiting for room in its queue.
    async fn command(&self, command: Command) {
        if self.commands.send(command).await.is_err() {
            tracing::debug!("writer gone; dropping an upgrade step");
        }
    }

    /// Queue a frame without waiting for it to be written.
    fn queue_frame(&self, frame: OfflineFrame) {
        let command = Command::Frame {
            frame: Box::new(frame),
            written: None,
        };
        if self.commands.try_send(command).is_err() {
            tracing::debug!("writer busy or gone; dropping a control frame");
        }
    }

    /// Send `data` as one BYTES payload.
    ///
    /// # Errors
    /// The connection is closed or the socket fails.
    pub async fn send_bytes(&self, data: Vec<u8>) -> Result<PayloadId, ConnectionError> {
        let id = PayloadId::random();
        self.send_bytes_as(id, data).await?;
        Ok(id)
    }

    /// Send `data` as the BYTES payload `id`, one announced beforehand
    /// (Quick Share texts are introduced with their payload id).
    ///
    /// # Errors
    /// The connection is closed or the socket fails.
    pub async fn send_bytes_as(&self, id: PayloadId, data: Vec<u8>) -> Result<(), ConnectionError> {
        let total = i64::try_from(data.len()).unwrap_or(i64::MAX);
        self.send_frame(frames::data_frame(
            header(id, PayloadType::Bytes, total, None),
            chunk(0, data, false),
        ))
        .await?;
        self.send_frame(frames::data_frame(
            header(id, PayloadType::Bytes, total, None),
            chunk(total, Vec::new(), true),
        ))
        .await?;
        Ok(())
    }

    /// Stream `size` bytes from `source` as the FILE payload `id`, in
    /// 512 KiB chunks. Each chunk is written before the next one is read,
    /// so a slow peer slows the read down. `sent` gets the bytes written
    /// so far after each chunk.
    ///
    /// # Errors
    /// `source` fails or ends early, the connection is closed, or the
    /// socket fails.
    pub async fn send_file(
        &self,
        id: PayloadId,
        file_name: &str,
        size: u64,
        mut source: impl AsyncRead + Unpin,
        mut sent: impl FnMut(u64),
    ) -> Result<(), ConnectionError> {
        let total = i64::try_from(size).unwrap_or(i64::MAX);
        let mut offset: u64 = 0;
        while offset < size {
            let want = usize::try_from(size - offset)
                .map_or(FILE_CHUNK_LEN, |left| left.min(FILE_CHUNK_LEN));
            let mut body = vec![0; want];
            source
                .read_exact(&mut body)
                .await
                .map_err(ConnectionError::io("reading the file to send"))?;
            self.send_frame(frames::data_frame(
                header(id, PayloadType::File, total, Some(file_name)),
                chunk(i64::try_from(offset).unwrap_or(i64::MAX), body, false),
            ))
            .await?;
            offset += want as u64;
            sent(offset);
        }
        self.send_frame(frames::data_frame(
            header(id, PayloadType::File, total, Some(file_name)),
            chunk(total, Vec::new(), true),
        ))
        .await
    }

    /// Tell the peer the payload `id` is canceled (`PAYLOAD_CANCELED`), so it
    /// drops what it received of it instead of reporting a failure.
    ///
    /// # Errors
    /// The connection is closed or the socket fails.
    pub async fn cancel_payload(&self, id: PayloadId) -> Result<(), ConnectionError> {
        self.send_frame(frames::payload_canceled(
            header(id, PayloadType::File, 0, None),
            0,
        ))
        .await
    }

    /// Offer to move the connection to Wi-Fi LAN: the peer dials `listener`
    /// at `address`. Returns once the peer introduced itself there; the
    /// switch then finishes on its own, and frames sent meanwhile go out on
    /// the new socket.
    ///
    /// # Errors
    /// The connection is closed, or the peer did not dial and introduce
    /// itself in time; the connection stays where it was.
    pub async fn offer_wifi_lan(
        &self,
        listener: tokio::net::TcpListener,
        address: std::net::Ipv4Addr,
    ) -> Result<(), UpgradeError> {
        let port = listener
            .local_addr()
            .map_err(|err| UpgradeError(format!("reading the upgrade port: {err}")))?
            .port();
        self.send_frame(frames::wifi_lan_upgrade(address, port))
            .await
            .map_err(|err| UpgradeError(format!("offering the upgrade: {err}")))?;
        let joined = crate::upgrade::host(listener).await?;
        self.joined
            .send(Ok(joined))
            .await
            .map_err(|_| UpgradeError("the connection closed".into()))
    }

    /// Ask the peer to host its Wi-Fi hotspot and offer it
    /// (`UPGRADE_PATH_REQUEST`). An answer arrives as an ordinary offer,
    /// taken if this connection has an upgrader; a peer that will not host
    /// answers `UPGRADE_FAILURE` or nothing, and the connection stays where
    /// it is.
    ///
    /// # Errors
    /// The connection is closed or the socket fails.
    pub async fn request_hotspot(&self, supports_5_ghz: bool) -> Result<(), ConnectionError> {
        self.send_frame(frames::hotspot_request(supports_5_ghz))
            .await
    }

    /// Send DISCONNECTION and close the socket once queued frames are out.
    pub async fn disconnect(&self) {
        let (closed, done) = oneshot::channel();
        if self.commands.send(Command::Close { closed }).await.is_ok() {
            let _ = done.await;
        }
    }
}

/// The writer during a bandwidth upgrade: the new socket waits, and so
/// do data frames, until the old channel is drained.
struct Switching {
    next: BoxedWriter,
    encrypted: bool,
    held: VecDeque<Command>,
}

async fn write_loop(mut writer: FrameWriter, mut commands: mpsc::Receiver<Command>) {
    let mut keep_alive = interval(KEEP_ALIVE_INTERVAL);
    keep_alive.set_missed_tick_behavior(MissedTickBehavior::Delay);
    keep_alive.tick().await; // the first tick is immediate
    let mut seq: u32 = 0;
    let mut switching: Option<Switching> = None;
    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else { break };
                match command {
                    Command::Frame { .. } if switching.is_some() => {
                        if let Some(switching) = switching.as_mut() {
                            switching.held.push_back(command);
                        }
                    }
                    Command::Frame { frame, written } => {
                        if !write_command(&mut writer, &frame, written).await {
                            break;
                        }
                    }
                    Command::Control(frame) => {
                        if let Err(err) = writer.write_frame(&frame).await {
                            tracing::debug!("writing a control frame: {err}");
                        }
                    }
                    Command::BeginSwitch { next, encrypted } => {
                        tracing::debug!("upgrade: LAST_WRITE_TO_PRIOR_CHANNEL sent, holding data frames");
                        if let Err(err) = writer.write_frame(&frames::last_write_to_prior_channel()).await {
                            tracing::debug!("writing LAST_WRITE_TO_PRIOR_CHANNEL: {err}");
                        }
                        switching = Some(Switching { next, encrypted, held: VecDeque::new() });
                    }
                    Command::FinishSwitch => {
                        let Some(Switching { next, encrypted, held }) = switching.take() else { continue };
                        // The old channel closes with a DISCONNECTION in clear.
                        if let Err(err) = writer.write_plain_frame(&frames::disconnection(false)).await {
                            tracing::debug!("closing the prior channel: {err}");
                        }
                        writer.shutdown().await;
                        drop(writer.replace_transport(next));
                        if !encrypted {
                            writer.disable_encryption();
                        }
                        tracing::info!("connection moved to the new medium");
                        for command in held {
                            if let Command::Frame { frame, written } = command
                                && !write_command(&mut writer, &frame, written).await
                            {
                                return;
                            }
                        }
                    }
                    Command::Close { closed } => {
                        if let Err(err) = writer.write_frame(&frames::disconnection(false)).await {
                            tracing::debug!("writing DISCONNECTION: {err}");
                        }
                        writer.shutdown().await;
                        let _ = closed.send(());
                        return;
                    }
                }
            }
            // No keep-alives while the channels change hands.
            _ = keep_alive.tick(), if switching.is_none() => {
                seq = seq.wrapping_add(1);
                if let Err(err) = writer.write_frame(&frames::keep_alive(false, seq)).await {
                    tracing::debug!("writing KEEP_ALIVE: {err}");
                    break;
                }
            }
        }
    }
    writer.shutdown().await;
}

/// Write one queued frame and report it; `false` when the socket failed.
async fn write_command(
    writer: &mut FrameWriter,
    frame: &OfflineFrame,
    written: Option<oneshot::Sender<Result<(), ConnectionError>>>,
) -> bool {
    let result = writer.write_frame(frame).await;
    let failed = result.is_err();
    match written {
        Some(written) => {
            let _ = written.send(result);
        }
        None => {
            if let Err(err) = result {
                tracing::debug!("writing a control frame: {err}");
            }
        }
    }
    !failed
}

/// The reader's side of a bandwidth upgrade.
#[derive(Default)]
struct Upgrade {
    /// The offer being joined, to name in `UPGRADE_FAILURE`.
    path: Option<UpgradePathInfo>,
    /// The joined channel, read once the old one is done.
    next: Option<BoxedReader>,
    /// The peer's `LAST_WRITE_TO_PRIOR_CHANNEL` came before ours.
    peer_done_writing: bool,
    /// Whether the joined channel keeps the encryption.
    encrypted: bool,
}

type Joined = Result<NewChannel, UpgradeError>;

impl Upgrade {
    /// The join of the offered medium finished.
    async fn joined(&mut self, result: Joined, handle: &ConnectionHandle) {
        match result {
            Ok(NewChannel {
                reader,
                writer,
                encrypted,
                ..
            }) => {
                self.next = Some(reader);
                self.encrypted = encrypted;
                handle
                    .command(Command::BeginSwitch {
                        next: writer,
                        encrypted,
                    })
                    .await;
                if self.peer_done_writing {
                    handle.control(frames::safe_to_close_prior_channel()).await;
                }
            }
            Err(err) => {
                tracing::warn!("bandwidth upgrade failed: {err}");
                if let Some(path) = self.path.take() {
                    handle.control(frames::upgrade_failure(path)).await;
                }
                *self = Self::default();
            }
        }
    }

    /// A bandwidth-upgrade frame from the peer. `true` once the old channel
    /// is done and the reader must move to the new one.
    async fn negotiate(
        &mut self,
        negotiation: BandwidthUpgradeNegotiationFrame,
        responder: Option<&Responder>,
        joined: &mpsc::Sender<Joined>,
        handle: &ConnectionHandle,
    ) -> bool {
        let event = negotiation
            .event_type
            .and_then(|event| EventType::try_from(event).ok());
        match (event, responder) {
            (Some(EventType::UpgradePathAvailable), Some(responder)) if self.path.is_none() => {
                let path = negotiation.upgrade_path_info.unwrap_or_default();
                self.path = Some(path.clone());
                let responder = responder.clone();
                let joined = joined.clone();
                tokio::spawn(async move {
                    let _ = joined.send(responder.join(&path).await).await;
                });
            }
            (Some(EventType::UpgradePathAvailable), _) => {
                // No upgrader, or one upgrade at a time: the peer stays on
                // the current medium.
                if let Some(path) = negotiation.upgrade_path_info {
                    handle.queue_frame(frames::upgrade_failure(path));
                }
            }
            (Some(EventType::LastWriteToPriorChannel), _) => {
                tracing::debug!(
                    switched = self.next.is_some(),
                    "upgrade: peer sent LAST_WRITE_TO_PRIOR_CHANNEL"
                );
                if self.next.is_some() {
                    handle.control(frames::safe_to_close_prior_channel()).await;
                } else {
                    self.peer_done_writing = true;
                }
            }
            (Some(EventType::SafeToClosePriorChannel), _) if self.next.is_some() => {
                tracing::debug!("upgrade: peer sent SAFE_TO_CLOSE_PRIOR_CHANNEL");
                return true;
            }
            (other, _) => tracing::debug!(?other, "ignoring a bandwidth upgrade frame"),
        }
        false
    }
}

/// What the reader works with besides the socket.
struct Loop {
    events: mpsc::Sender<ConnectionEvent>,
    handle: ConnectionHandle,
    responder: Option<Responder>,
    joined: mpsc::Receiver<Joined>,
}

async fn read_loop(
    mut reader: FrameReader,
    Loop {
        events,
        handle,
        responder,
        mut joined,
    }: Loop,
) {
    let mut moved = false;
    let mut payloads = IncomingPayloads::default();
    let mut upgrade = Upgrade::default();
    let joined_tx = handle.joined.clone();
    // Held until the connection ends: dropping one leaves its network.
    #[expect(
        clippy::collection_is_never_read,
        reason = "kept for its drop, which leaves the joined networks"
    )]
    let mut memberships: Vec<Membership> = Vec::new();
    let reason = loop {
        let read = tokio::select! {
            read = timeout(KEEP_ALIVE_TIMEOUT, reader.read_frame()) => read,
            Some(mut result) = joined.recv() => {
                if let Ok(channel) = result.as_mut() {
                    memberships.extend(channel.membership.take());
                }
                upgrade.joined(result, &handle).await;
                continue;
            }
            // Nobody listens any more: drop our handle so the writer, and
            // with it the socket, can go.
            () = events.closed() => return,
        };
        let frame = match read {
            Err(_) => break DisconnectReason::Timeout,
            Ok(Err(err)) => break DisconnectReason::Failed(err),
            Ok(Ok((frame, _))) => frame,
        };
        let kind = frame_type(&frame);
        let v1 = v1(frame);
        if moved && !matches!(kind, Some(FrameType::KeepAlive)) {
            tracing::debug!(?kind, "frame on the new medium");
        }
        let event = match kind {
            Some(FrameType::KeepAlive) => {
                let keep_alive = v1.keep_alive.unwrap_or_default();
                if !keep_alive.ack.unwrap_or_default() {
                    handle.queue_frame(frames::keep_alive(
                        true,
                        keep_alive.seq_num.unwrap_or_default(),
                    ));
                }
                None
            }
            Some(FrameType::PayloadTransfer) => {
                v1.payload_transfer.and_then(|t| payloads.handle(t))
            }
            // The peer closing the prior channel: carry on on the new one.
            Some(FrameType::Disconnection) if upgrade.next.is_some() => {
                switch_reader(&mut reader, &mut upgrade, &handle).await;
                None
            }
            Some(FrameType::Disconnection) => {
                let disconnection = v1.disconnection.unwrap_or_default();
                if disconnection.request_safe_to_disconnect.unwrap_or_default() {
                    handle.queue_frame(frames::disconnection(true));
                }
                break DisconnectReason::Peer;
            }
            Some(FrameType::BandwidthUpgradeNegotiation) => {
                let negotiation = v1.bandwidth_upgrade_negotiation.unwrap_or_default();
                if upgrade
                    .negotiate(negotiation, responder.as_ref(), &joined_tx, &handle)
                    .await
                {
                    switch_reader(&mut reader, &mut upgrade, &handle).await;
                    moved = true;
                }
                None
            }
            other => {
                tracing::debug!("ignoring frame {other:?}");
                None
            }
        };
        if let Some(event) = event
            && events.send(event).await.is_err()
        {
            return;
        }
    };
    tracing::debug!(?reason, "connection closed");
    let _ = events.send(ConnectionEvent::Disconnected(reason)).await;
}

/// The old channel is done: read and write on the new one from here.
async fn switch_reader(reader: &mut FrameReader, upgrade: &mut Upgrade, handle: &ConnectionHandle) {
    if let Some(next) = upgrade.next.take() {
        drop(reader.replace_transport(next));
        if !upgrade.encrypted {
            reader.disable_encryption();
        }
        handle.command(Command::FinishSwitch).await;
    }
    *upgrade = Upgrade::default();
}
