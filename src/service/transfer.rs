//! One task per transfer, in both directions.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sendling_ble::Rfcomm;
use sendling_connections::{EndpointId, LocalEndpoint, Mediums, PendingConnection, connect};
use sendling_share::{
    Decline, FileToSend, IncomingShare, Progress, SendOutcome, Share, ShareError, WifiNetwork,
};
use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedReceiver;

use super::{
    Answer, Control, Controls, Device, Event, Events, IncomingFile, IncomingRequest, Outcome,
    TransferId, TransferUpdate, advertise,
};

/// Progress events are capped to this rate; the last one always goes out.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(80);
/// How long a request waits for an answer before it is declined.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(120);
/// Per address; Quick Share devices answer at once when they are up.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    File,
    Folder { files: usize },
}

/// A path chosen to send, measured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedItem {
    pub path: PathBuf,
    pub name: String,
    pub kind: ItemKind,
    pub size: u64,
    pub mime_type: String,
    /// The path could not be read; it is not sent.
    pub error: Option<String>,
}

pub(super) async fn prepare(paths: &[PathBuf]) -> Vec<PreparedItem> {
    let mut items = Vec::with_capacity(paths.len());
    for path in paths {
        let mut share = Share::default();
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let is_dir = tokio::fs::metadata(path)
            .await
            .is_ok_and(|metadata| metadata.is_dir());
        let result = share.add_path(path).await;
        let size = share.files.iter().map(|file| file.size).sum();
        let mime_type = share
            .files
            .first()
            .filter(|_| !is_dir)
            .map(|file| file.mime_type.clone())
            .unwrap_or_default();
        items.push(PreparedItem {
            path: path.clone(),
            name,
            kind: if is_dir {
                ItemKind::Folder {
                    files: share.files.len(),
                }
            } else {
                ItemKind::File
            },
            size,
            mime_type,
            error: result.err().map(|err| err.to_string()),
        });
    }
    items
}

/// Emits progress at most every [`PROGRESS_INTERVAL`].
struct Throttle<'a> {
    events: &'a Events,
    id: TransferId,
    last: Option<Instant>,
}

impl<'a> Throttle<'a> {
    const fn new(events: &'a Events, id: TransferId) -> Self {
        Self {
            events,
            id,
            last: None,
        }
    }

    fn update(&mut self, progress: Progress) {
        let now = Instant::now();
        let due = self
            .last
            .is_none_or(|last| now.duration_since(last) >= PROGRESS_INTERVAL);
        if due || progress.transferred >= progress.total {
            self.last = Some(now);
            self.events
                .transfer(self.id, TransferUpdate::Progress(progress));
        }
    }
}

/// Resolves when the UI cancels the transfer; never when it forgets it.
async fn canceled(control: &mut UnboundedReceiver<Control>) {
    loop {
        match control.recv().await {
            Some(Control::Cancel) => return,
            Some(Control::Answer(_)) => {}
            None => std::future::pending::<()>().await,
        }
    }
}

fn outcome_of(err: ShareError) -> Outcome {
    match err {
        ShareError::Canceled => Outcome::CanceledByPeer,
        ShareError::CanceledLocally => Outcome::Canceled,
        ShareError::NotEnoughSpace { needed, available } => {
            Outcome::NotEnoughSpace { needed, available }
        }
        ShareError::Disconnected | ShareError::Timeout(_) | ShareError::Connection(_) => {
            Outcome::Failed(format!("The connection was lost ({err})."))
        }
        other => Outcome::Failed(error_chain(&other)),
    }
}

fn error_chain(err: &dyn std::error::Error) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

pub(super) struct Outgoing {
    pub(super) id: TransferId,
    pub(super) endpoint: EndpointId,
    pub(super) name: String,
    pub(super) device: Device,
    pub(super) paths: Vec<PathBuf>,
    pub(super) files: Vec<FileToSend>,
    pub(super) texts: Vec<String>,
    pub(super) wifi: Vec<WifiNetwork>,
    /// For devices heard only over Bluetooth.
    pub(super) rfcomm: Option<Arc<Rfcomm>>,
}

impl Outgoing {
    pub(super) async fn run(
        self,
        events: Events,
        controls: Controls,
        mut control: UnboundedReceiver<Control>,
    ) {
        let id = self.id;
        let outcome = self.send(&events, &mut control).await;
        events.transfer(id, TransferUpdate::Done(outcome));
        controls.remove(id);
    }

    async fn send(&self, events: &Events, control: &mut UnboundedReceiver<Control>) -> Outcome {
        let mut share = Share {
            texts: self.texts.clone(),
            wifi: self.wifi.clone(),
            ..Share::default()
        };
        for path in &self.paths {
            if let Err(err) = share.add_path(path).await {
                return Outcome::Failed(error_chain(&err));
            }
        }
        share.files.extend(self.files.iter().cloned());
        let local = match advertise::local_endpoint(self.endpoint, &self.name) {
            Ok(local) => local,
            Err(err) => return Outcome::Failed(err),
        };
        let connected = tokio::select! {
            connected = self.connect(local) => connected,
            () = canceled(control) => return Outcome::Canceled,
        };
        let pending = match connected {
            Ok(Some(pending)) => pending,
            Ok(None) => return Outcome::Unreachable,
            Err(err) => return Outcome::Failed(err),
        };
        let mut throttle = Throttle::new(events, self.id);
        let sent = sendling_share::send(
            pending,
            &share,
            |pin| {
                events.transfer(
                    self.id,
                    TransferUpdate::Waiting {
                        pin: pin.to_owned(),
                    },
                );
            },
            |progress| throttle.update(progress),
            canceled(control),
        )
        .await;
        match sent {
            Ok(SendOutcome::Delivered) => Outcome::Delivered,
            Ok(SendOutcome::Declined(why)) => Outcome::Declined(why),
            Ok(SendOutcome::Canceled) => Outcome::Canceled,
            Err(err) => outcome_of(err),
        }
    }
}

/// The first address that answers, IPv4 first.
impl Outgoing {
    /// Reach the device: over the LAN when it has an address, else over
    /// Bluetooth Classic, moving to its hotspot once it accepts. `None`
    /// when no medium reached it.
    async fn connect(&self, mut local: LocalEndpoint) -> Result<Option<PendingConnection>, String> {
        if let Some(socket) = dial(&self.device).await {
            return connect(socket, &local)
                .await
                .map(Some)
                .map_err(|err| error_chain(&err));
        }
        let (Some(peer), Some(rfcomm)) = (self.device.bluetooth, &self.rfcomm) else {
            return Ok(None);
        };
        let stream = match rfcomm.connect(peer).await {
            Ok(stream) => stream,
            Err(err) => {
                tracing::warn!("cannot reach the device over Bluetooth: {err}");
                return Ok(None);
            }
        };
        local.mediums = Mediums {
            bluetooth: true,
            wifi_hotspot_client: true,
            supports_5_ghz: true,
            ..Mediums::WIFI_LAN
        };
        connect(stream, &local)
            .await
            .map(|pending| {
                Some(pending.upgrade_with(self.endpoint, Arc::new(sendling_wifi::JoinOffers)))
            })
            .map_err(|err| error_chain(&err))
    }
}

async fn dial(device: &Device) -> Option<TcpStream> {
    for address in &device.addresses {
        match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(address)).await {
            Ok(Ok(socket)) => return Some(socket),
            Ok(Err(err)) => tracing::debug!(%address, "cannot connect: {err}"),
            Err(_) => tracing::debug!(%address, "connect timed out"),
        }
    }
    None
}

pub(super) struct Incoming {
    pub(super) id: TransferId,
    pub(super) pending: PendingConnection,
    /// It came over Bluetooth: ask the sender for its hotspot.
    pub(super) prefer_hotspot: bool,
}

impl Incoming {
    pub(super) async fn run(self, events: &Events, mut control: UnboundedReceiver<Control>) {
        let id = self.id;
        let mut share = match sendling_share::receive(self.pending).await {
            Ok(share) => share,
            Err(err) => {
                tracing::warn!("incoming share failed before the request: {err}");
                return;
            }
        };
        if self.prefer_hotspot {
            share.prefer_hotspot();
        }
        let request = request_of(&share);
        if share.offer().is_unsupported() {
            if let Err(err) = share.decline(Decline::UnsupportedAttachmentType).await {
                tracing::debug!("declining an unsupported share failed: {err}");
            }
            return;
        }
        events.emit(Event::Incoming { id, request });

        let answer = tokio::time::timeout(ANSWER_TIMEOUT, async {
            tokio::select! {
                control = control.recv() => Some(match control {
                    Some(Control::Answer(answer)) => answer,
                    Some(Control::Cancel) | None => Answer::Decline(Decline::Rejected),
                }),
                // Canceled or gone before the answer: nobody is left to ask for.
                _ = share.sender_left() => None,
            }
        })
        .await;
        let outcome = match answer {
            Err(_) => decline(share, Decline::TimedOut).await,
            Ok(None) => Outcome::CanceledByPeer,
            Ok(Some(Answer::Decline(why))) => decline(share, why).await,
            Ok(Some(Answer::Accept(directory))) => {
                accept(share, &directory, events, id, &mut control).await
            }
        };
        events.transfer(id, TransferUpdate::Done(outcome));
    }
}

async fn decline(share: IncomingShare, why: Decline) -> Outcome {
    if let Err(err) = share.decline(why).await {
        tracing::debug!("declining failed: {err}");
    }
    Outcome::Declined(why)
}

async fn accept(
    share: IncomingShare,
    directory: &Path,
    events: &Events,
    id: TransferId,
    control: &mut UnboundedReceiver<Control>,
) -> Outcome {
    let mut throttle = Throttle::new(events, id);
    match share
        .accept(
            directory,
            |progress| throttle.update(progress),
            canceled(control),
        )
        .await
    {
        Ok(received) => Outcome::Received {
            files: received.files,
            texts: received.texts,
            wifi: received.wifi,
        },
        Err(err) => outcome_of(err),
    }
}

fn request_of(share: &IncomingShare) -> IncomingRequest {
    let offer = share.offer();
    let files: Vec<IncomingFile> = offer
        .files
        .iter()
        .map(|file| IncomingFile {
            name: file.name.clone(),
            size: u64::try_from(file.size).unwrap_or_default(),
            mime_type: file.mime_type.clone(),
        })
        .collect();
    let texts: Vec<String> = offer.texts.iter().map(|text| text.title.clone()).collect();
    let total = files.iter().map(|file| file.size).sum::<u64>()
        + offer
            .texts
            .iter()
            .map(|text| u64::try_from(text.size).unwrap_or_default())
            .sum::<u64>();
    IncomingRequest {
        sender: offer
            .sender_name
            .clone()
            .unwrap_or_else(|| "A device nearby".to_owned()),
        device: offer.sender_device,
        pin: share.pin().to_owned(),
        files,
        texts,
        networks: offer
            .wifi
            .iter()
            .map(|network| network.ssid.clone())
            .collect(),
        unsupported: offer.unsupported,
        total,
    }
}
