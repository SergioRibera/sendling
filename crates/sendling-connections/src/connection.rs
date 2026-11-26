//! An established, encrypted connection.
//!
//! Two tasks own the socket halves: the reader decrypts frames, answers
//! keep-alives and reassembles payloads into [`ConnectionEvent`]s; the
//! writer serialises every outgoing frame and sends the periodic
//! keep-alive. [`ConnectionHandle`] talks to the writer and is cheap to
//! clone, so a file can stream out while events keep arriving.
//!
//! Both tasks run on the ambient tokio runtime.

use std::time::Duration;

use sendling_proto::connections::payload_transfer_frame::payload_header::PayloadType;
use sendling_proto::connections::{OfflineFrame, v1_frame::FrameType};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{MissedTickBehavior, interval, timeout};

use crate::frame_io::{FrameReader, FrameWriter, frame_type, v1};
use crate::handshake::PeerEndpoint;
use crate::payload::{FILE_CHUNK_LEN, IncomingPayloads, chunk, header};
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
}

#[derive(Debug)]
enum Command {
    Frame {
        frame: Box<OfflineFrame>,
        written: Option<oneshot::Sender<Result<(), ConnectionError>>>,
    },
    Close {
        closed: oneshot::Sender<()>,
    },
}

impl Connection {
    pub(crate) fn spawn(
        reader: FrameReader,
        writer: FrameWriter,
        peer: Option<PeerEndpoint>,
    ) -> Self {
        let (events_tx, events) = mpsc::channel(EVENT_QUEUE);
        let (commands_tx, commands) = mpsc::channel(COMMAND_QUEUE);
        let handle = ConnectionHandle {
            commands: commands_tx,
        };
        tokio::spawn(write_loop(writer, commands));
        tokio::spawn(read_loop(reader, events_tx, handle.clone()));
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

    /// Send DISCONNECTION and close the socket once queued frames are out.
    pub async fn disconnect(&self) {
        let (closed, done) = oneshot::channel();
        if self.commands.send(Command::Close { closed }).await.is_ok() {
            let _ = done.await;
        }
    }
}

async fn write_loop(mut writer: FrameWriter, mut commands: mpsc::Receiver<Command>) {
    let mut keep_alive = interval(KEEP_ALIVE_INTERVAL);
    keep_alive.set_missed_tick_behavior(MissedTickBehavior::Delay);
    keep_alive.tick().await; // the first tick is immediate
    let mut seq: u32 = 0;
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Frame { frame, written }) => {
                    let result = writer.write_frame(&frame).await;
                    let failed = result.is_err();
                    match written {
                        Some(written) => { let _ = written.send(result); }
                        None => if let Err(err) = result {
                            tracing::debug!("writing a control frame: {err}");
                        },
                    }
                    if failed {
                        break;
                    }
                }
                Some(Command::Close { closed }) => {
                    if let Err(err) = writer.write_frame(&frames::disconnection(false)).await {
                        tracing::debug!("writing DISCONNECTION: {err}");
                    }
                    writer.shutdown().await;
                    let _ = closed.send(());
                    return;
                }
                None => break,
            },
            _ = keep_alive.tick() => {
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

async fn read_loop(
    mut reader: FrameReader,
    events: mpsc::Sender<ConnectionEvent>,
    handle: ConnectionHandle,
) {
    let mut payloads = IncomingPayloads::default();
    let reason = loop {
        let read = tokio::select! {
            read = timeout(KEEP_ALIVE_TIMEOUT, reader.read_frame()) => read,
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
            Some(FrameType::Disconnection) => {
                let disconnection = v1.disconnection.unwrap_or_default();
                if disconnection.request_safe_to_disconnect.unwrap_or_default() {
                    handle.queue_frame(frames::disconnection(true));
                }
                break DisconnectReason::Peer;
            }
            Some(FrameType::BandwidthUpgradeNegotiation) => {
                // We only speak Wi-Fi LAN; Nearby stays on the current medium
                // when the upgrade gets no answer.
                tracing::debug!("ignoring a bandwidth upgrade offer");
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
