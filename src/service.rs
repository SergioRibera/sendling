//! The protocol engine behind the UI.
//!
//! [`Service::start`] spawns the engine on the ambient tokio runtime. The UI
//! talks to it with [`Command`]s and gets [`Event`]s back; nothing here
//! knows about Freya. One task per concern: advertising and accepting
//! (`advertise`), discovery (`discover`), one task per transfer
//! (`transfer`).

mod advertise;
mod discover;
mod transfer;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use sendling_ble::{BluetoothAddress, Rfcomm};
use sendling_connections::EndpointId;
use sendling_share::{Decline, DeviceType, FileToSend, Progress, WifiNetwork};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

pub use transfer::{ItemKind, PreparedItem};

/// Identifies one transfer, in either direction, for the life of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TransferId(u64);

impl TransferId {
    fn next() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// The number, as notification ids carry it.
impl std::fmt::Display for TransferId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::str::FromStr for TransferId {
    type Err = std::num::ParseIntError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        s.parse().map(Self)
    }
}

/// A Quick Share device, keyed by its endpoint id (the same over mDNS and
/// BLE).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: DeviceType,
    /// Empty while the device was only heard over Bluetooth.
    pub addresses: Vec<SocketAddr>,
    /// Its Bluetooth Classic address, from its BLE announcement: it can be
    /// reached over RFCOMM without a shared network.
    pub bluetooth: Option<BluetoothAddress>,
}

impl Device {
    /// It can be dialled: on the LAN, or over Bluetooth Classic.
    #[must_use]
    pub const fn is_reachable(&self) -> bool {
        !self.addresses.is_empty() || self.bluetooth.is_some()
    }

    /// Only over Bluetooth: no shared network.
    #[must_use]
    pub const fn over_bluetooth_only(&self) -> bool {
        self.addresses.is_empty() && self.bluetooth.is_some()
    }
}

/// Who can find this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Visibility {
    #[default]
    Everyone,
    /// Everyone, until the deadline; then [`Visibility::Hidden`].
    Temporary,
    Hidden,
}

impl Visibility {
    #[must_use]
    pub const fn is_visible(self) -> bool {
        match self {
            Self::Everyone | Self::Temporary => true,
            Self::Hidden => false,
        }
    }
}

/// State of a radio, as far as the engine can tell.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Radio {
    #[default]
    Unknown,
    On,
    Off,
    /// No adapter, no permission, or an OS without the feature.
    Unavailable(String),
}

/// What the receiving side offers, in a form the UI can keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingRequest {
    pub sender: String,
    pub device: DeviceType,
    pub pin: String,
    pub files: Vec<IncomingFile>,
    pub texts: Vec<String>,
    /// SSIDs of the Wi-Fi networks offered.
    pub networks: Vec<String>,
    pub unsupported: usize,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingFile {
    pub name: String,
    pub size: u64,
    pub mime_type: String,
}

/// How a transfer ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Delivered,
    Received {
        files: Vec<PathBuf>,
        texts: Vec<String>,
        wifi: Vec<WifiNetwork>,
    },
    Declined(Decline),
    /// Canceled on this side.
    Canceled,
    /// Canceled by the other device.
    CanceledByPeer,
    NotEnoughSpace {
        needed: u64,
        available: u64,
    },
    Unreachable,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferUpdate {
    /// Sending: the PIN is known, the receiver is deciding.
    Waiting {
        pin: String,
    },
    Progress(Progress),
    Done(Outcome),
}

/// What the engine reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Advertising and listening on the LAN, or why not.
    Network(Result<u16, String>),
    Bluetooth(Radio),
    DeviceFound(Device),
    DeviceLost(String),
    /// The paths of a [`Command::Prepare`], measured.
    Prepared(Vec<PreparedItem>),
    Incoming {
        id: TransferId,
        request: IncomingRequest,
    },
    Transfer {
        id: TransferId,
        update: TransferUpdate,
    },
    /// Someone nearby opened their share sheet while this computer is
    /// hidden.
    NearbySharing,
}

/// The answer to an incoming request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Accept(PathBuf),
    Decline(Decline),
}

/// What the UI asks for.
#[derive(Debug, Clone)]
pub enum Command {
    /// Advertise under this name and visibility; also (re)starts listening.
    Advertise {
        name: String,
        visibility: Visibility,
        port: u16,
        notify_nearby: bool,
    },
    /// Look for devices; `wake` also broadcasts the Bluetooth wake-up.
    StartDiscovery {
        wake: bool,
    },
    StopDiscovery,
    /// Measure files and folders before offering them.
    Prepare(Vec<PathBuf>),
    Send {
        id: TransferId,
        name: String,
        device: Device,
        paths: Vec<PathBuf>,
        /// Files already described, sent after those of `paths`.
        files: Vec<FileToSend>,
        texts: Vec<String>,
        wifi: Vec<WifiNetwork>,
    },
    Answer {
        id: TransferId,
        answer: Answer,
    },
    Cancel(TransferId),
}

/// Messages to a running transfer.
#[derive(Debug)]
enum Control {
    Answer(Answer),
    Cancel,
}

/// Sends events to the UI; a closed UI only drops them.
#[derive(Debug, Clone)]
struct Events(UnboundedSender<Event>);

impl Events {
    fn emit(&self, event: Event) {
        if self.0.send(event).is_err() {
            tracing::debug!("the UI is gone; event dropped");
        }
    }

    fn transfer(&self, id: TransferId, update: TransferUpdate) {
        self.emit(Event::Transfer { id, update });
    }
}

/// Control channels of the running transfers.
#[derive(Debug, Clone, Default)]
struct Controls(Arc<Mutex<HashMap<TransferId, UnboundedSender<Control>>>>);

impl Controls {
    fn register(&self, id: TransferId) -> UnboundedReceiver<Control> {
        let (sender, receiver) = mpsc::unbounded_channel();
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, sender);
        receiver
    }

    fn remove(&self, id: TransferId) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
    }

    fn send(&self, id: TransferId, control: Control) {
        let sent = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id)
            .is_some_and(|sender| sender.send(control).is_ok());
        if !sent {
            tracing::debug!(?id, "no running transfer for this control");
        }
    }
}

/// Handle the UI keeps: cheap to clone, never blocks.
#[derive(Debug, Clone)]
pub struct Service {
    commands: UnboundedSender<Command>,
}

impl PartialEq for Service {
    fn eq(&self, other: &Self) -> bool {
        self.commands.same_channel(&other.commands)
    }
}

impl Service {
    /// Spawn the engine on the current tokio runtime.
    ///
    /// # Panics
    /// Outside a tokio runtime context.
    #[must_use]
    pub fn start() -> (Self, UnboundedReceiver<Event>) {
        let (commands, receiver) = mpsc::unbounded_channel();
        let (events, event_receiver) = mpsc::unbounded_channel();
        tokio::spawn(Engine::new(Events(events)).run(receiver));
        (Self { commands }, event_receiver)
    }

    pub fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            tracing::error!("the protocol engine stopped");
        }
    }

    /// A new id for a transfer the UI starts.
    #[must_use]
    pub fn new_transfer_id() -> TransferId {
        TransferId::next()
    }
}

struct Engine {
    /// This computer's endpoint id, the same for the life of the process:
    /// a new one per advertisement made phones list it twice (the old id
    /// lingers in their mDNS and BLE caches).
    endpoint: EndpointId,
    events: Events,
    controls: Controls,
    advertising: Option<advertise::Advertising>,
    discovery: Option<discover::Discovering>,
    /// Bluetooth Classic, for transfers without a shared network; started
    /// on first use, again while it fails (no adapter, adapter off).
    rfcomm: Option<Arc<Rfcomm>>,
}

impl Engine {
    fn new(events: Events) -> Self {
        Self {
            endpoint: EndpointId::random(),
            events,
            controls: Controls::default(),
            advertising: None,
            discovery: None,
            rfcomm: None,
        }
    }

    async fn rfcomm(&mut self) -> Option<Arc<Rfcomm>> {
        if self.rfcomm.is_none() {
            self.rfcomm = Rfcomm::start()
                .await
                .inspect_err(|err| tracing::info!("no Bluetooth Classic: {err}"))
                .ok()
                .map(Arc::new);
        }
        self.rfcomm.clone()
    }

    async fn run(mut self, mut commands: UnboundedReceiver<Command>) {
        while let Some(command) = commands.recv().await {
            self.handle(command).await;
        }
    }

    async fn handle(&mut self, command: Command) {
        match command {
            Command::Advertise {
                name,
                visibility,
                port,
                notify_nearby,
            } => {
                // Dropped first: the old advertisement says goodbye and
                // frees the port before the new one binds it.
                self.advertising = None;
                let config = advertise::Config {
                    endpoint: self.endpoint,
                    name,
                    visibility,
                    port,
                    notify_nearby,
                };
                let rfcomm = self.rfcomm().await;
                self.advertising = Some(
                    advertise::Advertising::start(config, &self.events, &self.controls, rfcomm)
                        .await,
                );
            }
            Command::StartDiscovery { wake } => {
                self.discovery = None;
                self.discovery =
                    Some(discover::Discovering::start(wake, self.endpoint, &self.events).await);
            }
            Command::StopDiscovery => self.discovery = None,
            Command::Prepare(paths) => {
                let events = self.events.clone();
                tokio::spawn(async move {
                    events.emit(Event::Prepared(transfer::prepare(&paths).await));
                });
            }
            Command::Send {
                id,
                name,
                device,
                paths,
                files,
                texts,
                wifi,
            } => {
                let control = self.controls.register(id);
                let outgoing = transfer::Outgoing {
                    id,
                    endpoint: self.endpoint,
                    name,
                    device,
                    paths,
                    files,
                    texts,
                    wifi,
                    rfcomm: self.rfcomm().await,
                };
                tokio::spawn(outgoing.run(self.events.clone(), self.controls.clone(), control));
            }
            Command::Answer { id, answer } => self.controls.send(id, Control::Answer(answer)),
            Command::Cancel(id) => self.controls.send(id, Control::Cancel),
        }
    }
}
