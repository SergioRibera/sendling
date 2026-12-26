//! UI state: one Freya Radio station, written by the protocol events and
//! by the user, read per channel so a progress tick only re-renders the
//! transfer views.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use freya::radio::{ChannelSelection, DataReducer, RadioChannel};
use istmo::plugins::NetworkState;
use sendling_share::{DeviceType, Progress, WifiNetwork};

use crate::memory::{DEVICES_LIMIT, RECENT_LIMIT, Remembered, WindowSize};
use crate::service::{
    Device, Event, IncomingRequest, Outcome, PreparedItem, Radio, TransferId, TransferUpdate,
    Visibility,
};
use crate::settings::Settings;

/// How long "Everyone for 10 minutes" lasts.
pub(crate) const TEMPORARY_VISIBILITY: Duration = Duration::from_secs(10 * 60);
/// How often "Everyone for 10 minutes" is checked and its countdown
/// refreshed.
pub(crate) const VISIBILITY_TICK: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Channel {
    Settings,
    Status,
    Devices,
    Page,
    Draft,
    Outgoing,
    Incoming,
    Recent,
    /// The send flow moved: draft, outgoing transfer and page together.
    Flow,
    /// A transfer ended and landed in Recent.
    OutgoingDone,
    IncomingDone,
    /// The message at the bottom.
    Toast,
    /// Recent changed and a toast offers Undo.
    RecentToast,
    /// Notifies nobody: the state changes under it, then the channel the
    /// reducer picked is notified.
    Quiet,
}

impl RadioChannel<AppState> for Channel {
    fn derive_channel(self, _state: &AppState) -> Vec<Self> {
        match self {
            Self::Flow => vec![self, Self::Outgoing, Self::Draft, Self::Page],
            Self::OutgoingDone => vec![self, Self::Outgoing, Self::Recent],
            Self::IncomingDone => vec![self, Self::Incoming, Self::Recent],
            Self::RecentToast => vec![self, Self::Recent, Self::Toast],
            Self::Quiet => Vec::new(),
            Self::Settings
            | Self::Status
            | Self::Devices
            | Self::Page
            | Self::Draft
            | Self::Outgoing
            | Self::Incoming
            | Self::Recent
            | Self::Toast => vec![self],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Page {
    #[default]
    Home,
    /// Choosing a device for the draft, or following the outgoing transfer.
    Send,
    Settings,
}

/// What is about to be sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Draft {
    pub(crate) items: Vec<PreparedItem>,
    pub(crate) texts: Vec<String>,
    /// This computer's Wi-Fi network, with its password.
    pub(crate) wifi: Option<WifiNetwork>,
    /// Paths handed to the engine, not measured yet.
    pub(crate) preparing: usize,
}

impl Draft {
    #[must_use]
    pub(crate) fn count(&self) -> usize {
        self.sendable().count() + self.texts.len() + usize::from(self.wifi.is_some())
    }

    #[must_use]
    pub(crate) fn total(&self) -> u64 {
        self.sendable().map(|item| item.size).sum::<u64>()
            + self.texts.iter().map(|text| text.len() as u64).sum::<u64>()
    }

    pub(crate) fn sendable(&self) -> impl Iterator<Item = &PreparedItem> {
        self.items.iter().filter(|item| item.error.is_none())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Sending: connecting. Receiving: the user is deciding.
    Asking,
    /// Sending: the PIN is shown, the receiver is deciding.
    Waiting {
        pin: String,
    },
    Moving {
        progress: Progress,
        started: Instant,
    },
    Done {
        outcome: Outcome,
        elapsed: Duration,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Outgoing {
    pub(crate) id: TransferId,
    pub(crate) device: Device,
    pub(crate) draft: Draft,
    pub(crate) phase: Phase,
    pub(crate) started: Instant,
    /// The last fraction seen, for "stopped at 64%".
    pub(crate) last_fraction: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Incoming {
    pub(crate) id: TransferId,
    pub(crate) request: IncomingRequest,
    pub(crate) phase: Phase,
    pub(crate) save_dir: PathBuf,
    /// Free space where the files would go; `None` until measured.
    pub(crate) available: Option<u64>,
    /// The result screen was closed; the transfer stays in Recent only.
    pub(crate) dismissed: bool,
}

impl Incoming {
    /// Whether the files fit in the free space measured for them; `true`
    /// until it is measured.
    #[must_use]
    pub(crate) fn fits(&self) -> bool {
        self.available
            .is_none_or(|available| self.request.total <= available)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecentKind {
    Received {
        files: Vec<PathBuf>,
    },
    Sent,
    Text(String),
    /// A Wi-Fi network received; its password is never kept.
    Wifi {
        ssid: String,
    },
    /// A Wi-Fi network sent.
    WifiSent {
        ssid: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecentEntry {
    pub(crate) id: TransferId,
    pub(crate) title: String,
    pub(crate) peer: String,
    pub(crate) size: u64,
    pub(crate) kind: RecentKind,
    pub(crate) at: SystemTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NetworkStatus {
    Starting,
    Listening(u16),
    Hidden,
    Error(String),
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent UI flags: a banner, a dialog, a hover, a dismissal"
)]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AppState {
    pub(crate) settings: Settings,
    /// Set while visibility is [`Visibility::Temporary`].
    pub(crate) visible_until: Option<Instant>,
    pub(crate) network: NetworkStatus,
    pub(crate) bluetooth: Radio,
    pub(crate) devices: Vec<Device>,
    pub(crate) page: Page,
    pub(crate) draft: Draft,
    pub(crate) outgoing: Option<Outgoing>,
    /// Sends another program asked for: not on screen, gone when they end.
    pub(crate) background: Vec<Outgoing>,
    pub(crate) incoming: Vec<Incoming>,
    pub(crate) recent: Vec<RecentEntry>,
    /// Someone nearby is sharing while this computer is hidden.
    pub(crate) nearby_sharing: bool,
    /// Quit was asked for while transferring; the window confirms.
    pub(crate) asking_quit: bool,
    /// The last run crashed and left a report the user has not answered.
    pub(crate) crash: Option<crate::crashes::Crash>,
    /// The light/dark preference the OS reports; `None` while unknown or
    /// when the OS follows the time of day.
    pub(crate) system_dark: Option<bool>,
    /// The link the OS reports for the default route.
    pub(crate) link: Option<NetworkState>,
    /// The Wi-Fi network the computer is on, whatever the default route.
    pub(crate) wifi_ssid: Option<String>,
    /// Endpoint ids sent to, most recent first: the device list puts
    /// them first.
    pub(crate) known_devices: Vec<String>,
    pub(crate) window: Option<WindowSize>,
    pub(crate) pick_dir: Option<PathBuf>,
    /// Bumped when Recent changes, so it is saved once per change.
    pub(crate) recent_rev: u64,
    /// Bumped when `known_devices` changes.
    pub(crate) devices_rev: u64,
    /// Files hover over the window (from Freya or istmo-dnd).
    pub(crate) dragging: bool,
    /// The message at the bottom of the window, with what Undo restores.
    pub(crate) toast: Option<Toast>,
    /// The Bluetooth warning was closed for this run.
    pub(crate) bluetooth_dismissed: bool,
}

/// A short message with an optional Undo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Toast {
    pub(crate) id: u64,
    pub(crate) message: String,
    /// Recent as it was before the change Undo reverts.
    pub(crate) undo: Option<Vec<RecentEntry>>,
}

impl AppState {
    #[must_use]
    pub(crate) fn new(settings: Settings, remembered: Remembered) -> Self {
        Self {
            settings,
            visible_until: None,
            network: NetworkStatus::Starting,
            bluetooth: Radio::Unknown,
            devices: Vec::new(),
            page: Page::Home,
            draft: Draft {
                items: Vec::new(),
                texts: Vec::new(),
                wifi: None,
                preparing: 0,
            },
            outgoing: None,
            background: Vec::new(),
            incoming: Vec::new(),
            recent: remembered.recent,
            nearby_sharing: false,
            asking_quit: false,
            crash: None,
            system_dark: None,
            link: None,
            wifi_ssid: None,
            known_devices: remembered.devices,
            window: remembered.window,
            pick_dir: remembered.pick_dir,
            recent_rev: 0,
            devices_rev: 0,
            dragging: false,
            toast: None,
            bluetooth_dismissed: false,
        }
    }

    /// The first request still waiting for an answer.
    #[must_use]
    pub(crate) fn pending_request(&self) -> Option<&Incoming> {
        self.incoming
            .iter()
            .find(|incoming| incoming.phase == Phase::Asking)
    }

    /// Receiving transfers and results still on screen.
    pub(crate) fn receiving(&self) -> impl Iterator<Item = &Incoming> {
        self.incoming.iter().filter(|incoming| {
            !incoming.dismissed
                && matches!(incoming.phase, Phase::Moving { .. } | Phase::Done { .. })
        })
    }

    /// The page Settings closes to: the send flow while there is one.
    #[must_use]
    pub(crate) fn page_under_settings(&self) -> Page {
        if self.outgoing.is_some() || self.draft.count() > 0 || self.draft.preparing > 0 {
            Page::Send
        } else {
            Page::Home
        }
    }

    #[must_use]
    pub(crate) fn is_transferring(&self) -> bool {
        let moving = |phase: &Phase| matches!(phase, Phase::Moving { .. } | Phase::Waiting { .. });
        self.outgoing
            .iter()
            .chain(&self.background)
            .any(|out| moving(&out.phase))
            || self.incoming.iter().any(|incoming| moving(&incoming.phase))
    }
}

/// Everything that changes the state.
#[derive(Debug, Clone)]
pub(crate) enum Action {
    Engine(Event),
    Navigate(Page),
    SetSettings(Settings),
    SetVisibility(Visibility),
    /// Paths handed to the engine for measuring.
    Preparing(usize),
    RemoveItem(usize),
    AddText(String),
    RemoveText(usize),
    ClearDraft,
    /// Send this computer's Wi-Fi network.
    AddWifi(WifiNetwork),
    RemoveWifi,
    /// The Wi-Fi network the computer is on changed.
    WifiSsid(Option<String>),
    /// A short message at the bottom, without Undo.
    Notice(String),
    StartSend {
        id: TransferId,
        device: Device,
    },
    /// A send another program asked for, beside the one on screen.
    #[cfg(target_os = "linux")]
    StartBackgroundSend {
        id: TransferId,
        device: Device,
        draft: Draft,
    },
    /// Close the result of the outgoing transfer.
    FinishSend {
        keep_draft: bool,
    },
    Answer {
        id: TransferId,
        accepted: bool,
    },
    Dismiss(TransferId),
    RemoveRecent(TransferId),
    ClearRecent,
    DismissNearby,
    AskQuit(bool),
    /// The last run's crash report, found at start; `None` once answered.
    Crash(Option<crate::crashes::Crash>),
    SystemTheme(Option<bool>),
    Link(NetworkState),
    RememberWindow(WindowSize),
    RememberPickDir(PathBuf),
    Dragging(bool),
    /// Free space measured for a request.
    Space {
        id: TransferId,
        available: u64,
    },
    /// Put Recent back as it was before the last Clear or Remove.
    Undo,
    DismissToast(u64),
    DismissBluetooth,
    /// Re-render the visibility countdown.
    Tick,
}

impl DataReducer for AppState {
    type Channel = Channel;
    type Action = Action;

    fn reduce(&mut self, action: Action) -> ChannelSelection<Channel> {
        let channel = match action {
            Action::Engine(event) => return self.apply(event),
            Action::Navigate(page) => {
                self.page = page;
                Channel::Page
            }
            Action::SetSettings(settings) => {
                self.settings = settings;
                Channel::Settings
            }
            Action::SetVisibility(visibility) => {
                self.settings.visibility = visibility;
                self.visible_until = (visibility == Visibility::Temporary)
                    .then(|| Instant::now() + TEMPORARY_VISIBILITY);
                if visibility.is_visible() {
                    self.nearby_sharing = false;
                }
                Channel::Settings
            }
            Action::Preparing(count) => {
                self.draft.preparing += count;
                Channel::Draft
            }
            Action::RemoveItem(index) => {
                if index < self.draft.items.len() {
                    self.draft.items.remove(index);
                }
                Channel::Draft
            }
            Action::AddText(text) => {
                self.draft.texts.push(text);
                Channel::Draft
            }
            Action::RemoveText(index) => {
                if index < self.draft.texts.len() {
                    self.draft.texts.remove(index);
                }
                Channel::Draft
            }
            Action::ClearDraft => {
                self.draft = Draft::default();
                Channel::Draft
            }
            Action::AddWifi(network) => {
                self.draft.wifi = Some(network);
                Channel::Draft
            }
            Action::RemoveWifi => {
                self.draft.wifi = None;
                Channel::Draft
            }
            Action::WifiSsid(ssid) => {
                self.wifi_ssid = ssid;
                Channel::Status
            }
            Action::Notice(message) => {
                self.show_toast(message, None);
                Channel::Toast
            }
            Action::StartSend { id, device } => {
                self.outgoing = Some(self.outgoing_to(id, device, self.draft.clone()));
                self.page = Page::Send;
                return ChannelSelection::Select(Channel::Flow);
            }
            #[cfg(target_os = "linux")]
            Action::StartBackgroundSend { id, device, draft } => {
                let outgoing = self.outgoing_to(id, device, draft);
                self.background.push(outgoing);
                Channel::Quiet
            }
            Action::FinishSend { keep_draft } => {
                self.outgoing = None;
                if !keep_draft {
                    self.draft = Draft::default();
                    self.page = Page::Home;
                }
                return ChannelSelection::Select(Channel::Flow);
            }
            Action::Answer { id, accepted } => {
                if accepted {
                    if let Some(incoming) = self.incoming.iter_mut().find(|i| i.id == id) {
                        incoming.save_dir.clone_from(&self.settings.save_dir);
                        incoming.phase = Phase::Moving {
                            progress: Progress {
                                transferred: 0,
                                total: incoming.request.total,
                            },
                            started: Instant::now(),
                        };
                    }
                } else {
                    self.incoming.retain(|incoming| incoming.id != id);
                }
                Channel::Incoming
            }
            Action::Dismiss(id) => {
                if let Some(incoming) = self.incoming.iter_mut().find(|i| i.id == id) {
                    incoming.dismissed = true;
                }
                self.incoming
                    .retain(|i| !(i.dismissed && matches!(i.phase, Phase::Done { .. })));
                Channel::Incoming
            }
            Action::RemoveRecent(id) => {
                let before = self.recent.clone();
                self.recent.retain(|entry| entry.id != id);
                self.recent_rev += 1;
                self.show_toast("Removed from Recent".to_owned(), Some(before));
                Channel::RecentToast
            }
            Action::ClearRecent => {
                let before = std::mem::take(&mut self.recent);
                self.recent_rev += 1;
                self.show_toast("Recent cleared".to_owned(), Some(before));
                Channel::RecentToast
            }
            Action::Undo => {
                if let Some(recent) = self.toast.take().and_then(|toast| toast.undo) {
                    self.recent = recent;
                    self.recent_rev += 1;
                }
                Channel::RecentToast
            }
            Action::DismissToast(id) => {
                if self.toast.as_ref().is_some_and(|toast| toast.id == id) {
                    self.toast = None;
                }
                Channel::Toast
            }
            Action::DismissBluetooth => {
                self.bluetooth_dismissed = true;
                Channel::Status
            }
            Action::Dragging(dragging) => {
                if self.dragging == dragging {
                    return ChannelSelection::Silence;
                }
                self.dragging = dragging;
                Channel::Page
            }
            Action::Space { id, available } => {
                if let Some(incoming) = self.incoming.iter_mut().find(|i| i.id == id) {
                    incoming.available = Some(available);
                }
                Channel::Incoming
            }
            Action::DismissNearby => {
                self.nearby_sharing = false;
                Channel::Status
            }
            Action::AskQuit(asking) => {
                self.asking_quit = asking;
                Channel::Page
            }
            Action::Crash(crash) => {
                self.crash = crash;
                Channel::Page
            }
            Action::Tick => Channel::Settings,
            Action::SystemTheme(dark) => {
                self.system_dark = dark;
                Channel::Settings
            }
            Action::Link(link) => {
                self.link = Some(link);
                Channel::Status
            }
            Action::RememberWindow(size) => {
                self.window = Some(size);
                Channel::Quiet
            }
            Action::RememberPickDir(dir) => {
                self.pick_dir = Some(dir);
                Channel::Quiet
            }
        };
        ChannelSelection::Select(channel)
    }
}

impl AppState {
    fn apply(&mut self, event: Event) -> ChannelSelection<Channel> {
        let channel = match event {
            Event::Network(Ok(0)) => {
                self.network = NetworkStatus::Hidden;
                Channel::Status
            }
            Event::Network(Ok(port)) => {
                self.network = NetworkStatus::Listening(port);
                Channel::Status
            }
            Event::Network(Err(err)) => {
                self.network = NetworkStatus::Error(err);
                Channel::Status
            }
            Event::Bluetooth(radio) => {
                self.bluetooth = radio;
                Channel::Status
            }
            Event::NearbySharing => {
                self.nearby_sharing = true;
                Channel::Status
            }
            Event::DeviceFound(device) => {
                match self.devices.iter_mut().find(|known| known.id == device.id) {
                    // A Bluetooth sighting never hides the LAN addresses, and a
                    // LAN record keeps the Bluetooth address heard before.
                    Some(known) if device.addresses.is_empty() => {
                        known.name = device.name;
                        known.bluetooth = device.bluetooth.or(known.bluetooth);
                    }
                    Some(known) => {
                        let bluetooth = known.bluetooth;
                        *known = device;
                        known.bluetooth = known.bluetooth.or(bluetooth);
                    }
                    None => self.devices.push(device),
                }
                Channel::Devices
            }
            Event::DeviceLost(id) => {
                self.devices.retain(|device| device.id != id);
                Channel::Devices
            }
            Event::Prepared(items) => {
                self.draft.preparing = self.draft.preparing.saturating_sub(items.len());
                for item in items {
                    if !self.draft.items.iter().any(|known| known.path == item.path) {
                        self.draft.items.push(item);
                    }
                }
                Channel::Draft
            }
            Event::Incoming { id, request } => {
                self.incoming.push(Incoming {
                    id,
                    request,
                    phase: Phase::Asking,
                    save_dir: self.settings.save_dir.clone(),
                    available: None,
                    dismissed: false,
                });
                Channel::Incoming
            }
            Event::Transfer { id, update } => return self.update_transfer(id, update),
        };
        ChannelSelection::Select(channel)
    }

    /// A send to `device` that starts now, which the device list puts first
    /// next time.
    fn outgoing_to(&mut self, id: TransferId, device: Device, draft: Draft) -> Outgoing {
        self.known_devices.retain(|known| *known != device.id);
        self.known_devices.insert(0, device.id.clone());
        self.known_devices.truncate(DEVICES_LIMIT);
        self.devices_rev += 1;
        Outgoing {
            id,
            device,
            draft,
            phase: Phase::Asking,
            started: Instant::now(),
            last_fraction: 0.0,
        }
    }

    fn update_transfer(
        &mut self,
        id: TransferId,
        update: TransferUpdate,
    ) -> ChannelSelection<Channel> {
        if let Some(outgoing) = self.outgoing.as_mut().filter(|out| out.id == id) {
            let done = advance(&mut outgoing.phase, outgoing.started, update);
            if let Phase::Moving { progress, .. } = &outgoing.phase {
                outgoing.last_fraction = progress.fraction();
            }
            if done == Some(Outcome::Delivered) {
                for entry in sent_entries(outgoing) {
                    self.push_recent(entry);
                }
                return ChannelSelection::Select(Channel::OutgoingDone);
            }
            return ChannelSelection::Select(Channel::Outgoing);
        }
        if let Some(index) = self.background.iter().position(|out| out.id == id) {
            let outgoing = &mut self.background[index];
            let Some(outcome) = advance(&mut outgoing.phase, outgoing.started, update) else {
                return ChannelSelection::Silence;
            };
            let outgoing = self.background.remove(index);
            if outcome != Outcome::Delivered {
                return ChannelSelection::Silence;
            }
            for entry in sent_entries(&outgoing) {
                self.push_recent(entry);
            }
            return ChannelSelection::Select(Channel::Recent);
        }
        let Some(incoming) = self.incoming.iter_mut().find(|i| i.id == id) else {
            return ChannelSelection::Silence;
        };
        let started = match incoming.phase {
            Phase::Moving { started, .. } => started,
            _ => Instant::now(),
        };
        match advance(&mut incoming.phase, started, update) {
            Some(Outcome::Received { files, texts, wifi }) => {
                let entries = received_entries(incoming, files, texts, &wifi);
                for entry in entries {
                    self.push_recent(entry);
                }
                ChannelSelection::Select(Channel::IncomingDone)
            }
            Some(Outcome::Declined(_)) => {
                // The request vanished (timed out or canceled before an
                // answer): nothing to show.
                self.incoming.retain(|i| i.id != id);
                ChannelSelection::Select(Channel::Incoming)
            }
            _ => ChannelSelection::Select(Channel::Incoming),
        }
    }

    fn show_toast(&mut self, message: String, undo: Option<Vec<RecentEntry>>) {
        let id = self.toast.as_ref().map_or(0, |toast| toast.id + 1);
        self.toast = Some(Toast { id, message, undo });
    }

    fn push_recent(&mut self, entry: RecentEntry) {
        self.recent.insert(0, entry);
        self.recent.truncate(RECENT_LIMIT);
        self.recent_rev += 1;
    }
}

/// Move `phase` forward; returns the outcome when the transfer ended.
fn advance(phase: &mut Phase, started: Instant, update: TransferUpdate) -> Option<Outcome> {
    match update {
        TransferUpdate::Waiting { pin } => {
            *phase = Phase::Waiting { pin };
            None
        }
        TransferUpdate::Progress(progress) => {
            let started = match phase {
                Phase::Moving { started, .. } => *started,
                _ => Instant::now(),
            };
            *phase = Phase::Moving { progress, started };
            None
        }
        TransferUpdate::Done(outcome) => {
            let elapsed = match phase {
                Phase::Moving { started, .. } => started.elapsed(),
                _ => started.elapsed(),
            };
            *phase = Phase::Done {
                outcome: outcome.clone(),
                elapsed,
            };
            Some(outcome)
        }
    }
}

/// What Recent keeps of a delivered share: one entry for the files and
/// texts, one per Wi-Fi network (by name; the password is never kept).
fn sent_entries(outgoing: &Outgoing) -> Vec<RecentEntry> {
    let draft = &outgoing.draft;
    let peer = outgoing.device.name.clone();
    let mut names = draft
        .sendable()
        .map(|item| item.name.clone())
        .chain(draft.texts.iter().cloned());
    let mut entries = Vec::new();
    if let Some(first) = names.next() {
        entries.push(RecentEntry {
            id: outgoing.id,
            title: and_more(&first, names.count()),
            peer: peer.clone(),
            size: draft.total(),
            kind: RecentKind::Sent,
            at: SystemTime::now(),
        });
    }
    entries.extend(draft.wifi.iter().map(|network| RecentEntry {
        id: outgoing.id,
        title: network.ssid.clone(),
        peer: peer.clone(),
        size: 0,
        kind: RecentKind::WifiSent {
            ssid: network.ssid.clone(),
        },
        at: SystemTime::now(),
    }));
    entries
}

fn received_entries(
    incoming: &Incoming,
    files: Vec<PathBuf>,
    texts: Vec<String>,
    wifi: &[WifiNetwork],
) -> Vec<RecentEntry> {
    let peer = incoming.request.sender.clone();
    let mut entries = Vec::new();
    if !files.is_empty() {
        let first = files
            .first()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        entries.push(RecentEntry {
            id: incoming.id,
            title: and_more(&first, files.len() - 1),
            peer: peer.clone(),
            size: incoming.request.files.iter().map(|file| file.size).sum(),
            kind: RecentKind::Received { files },
            at: SystemTime::now(),
        });
    }
    for text in texts {
        entries.push(RecentEntry {
            id: incoming.id,
            title: text.clone(),
            peer: peer.clone(),
            size: text.len() as u64,
            kind: RecentKind::Text(text),
            at: SystemTime::now(),
        });
    }
    for network in wifi {
        entries.push(RecentEntry {
            id: incoming.id,
            title: network.ssid.clone(),
            peer: peer.clone(),
            size: 0,
            kind: RecentKind::Wifi {
                ssid: network.ssid.clone(),
            },
            at: SystemTime::now(),
        });
    }
    entries
}

#[must_use]
pub(crate) fn and_more(first: &str, more: usize) -> String {
    match more {
        0 => first.to_owned(),
        more => format!("{first} and {more} more"),
    }
}

/// A short label for a device type.
#[must_use]
pub(crate) const fn device_label(kind: DeviceType) -> &'static str {
    match kind {
        DeviceType::Phone => "Phone",
        DeviceType::Tablet => "Tablet",
        DeviceType::Laptop => "Computer",
        DeviceType::Car => "Car",
        DeviceType::Foldable => "Foldable",
        DeviceType::Xr => "Headset",
        DeviceType::Unknown => "Device",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::Device;
    use sendling_share::WifiSecurity;

    fn phone() -> Device {
        Device {
            id: "ABCD".to_owned(),
            name: "Phone".to_owned(),
            kind: DeviceType::Phone,
            addresses: Vec::new(),
            bluetooth: None,
        }
    }

    #[test]
    fn settings_close_back_to_a_send_in_progress() {
        let mut state = AppState::new(Settings::default(), Remembered::default());
        assert_eq!(state.page_under_settings(), Page::Home);

        state.reduce(Action::AddText("https://example.com".to_owned()));
        state.reduce(Action::StartSend {
            id: crate::service::Service::new_transfer_id(),
            device: phone(),
        });
        state.reduce(Action::Navigate(Page::Settings));
        assert_eq!(state.page_under_settings(), Page::Send);

        state.reduce(Action::FinishSend { keep_draft: false });
        assert_eq!(state.page_under_settings(), Page::Home);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_background_send_leaves_the_window_alone() {
        let mut state = AppState::new(Settings::default(), Remembered::default());
        state.reduce(Action::AddText("mine".to_owned()));
        let before = (state.draft.clone(), state.page);
        let mut run = |outcome: Outcome| {
            let id = crate::service::Service::new_transfer_id();
            state.reduce(Action::StartBackgroundSend {
                id,
                device: phone(),
                draft: Draft {
                    texts: vec!["theirs".to_owned()],
                    ..Draft::default()
                },
            });
            let update = |update| Action::Engine(Event::Transfer { id, update });
            state.reduce(update(TransferUpdate::Waiting {
                pin: "1234".to_owned(),
            }));
            assert!(state.is_transferring());
            state.reduce(update(TransferUpdate::Done(outcome)));
            assert!(!state.is_transferring() && state.background.is_empty());
            state.recent.len()
        };
        assert_eq!(run(Outcome::Canceled), 0);
        assert_eq!(run(Outcome::Delivered), 1);
        assert_eq!(state.recent[0].title, "theirs");
        assert_eq!((state.draft.clone(), state.page), before);
        assert!(state.outgoing.is_none());
    }

    #[test]
    fn a_sent_wifi_network_is_named_in_recent() {
        let outgoing = Outgoing {
            id: crate::service::Service::new_transfer_id(),
            device: phone(),
            draft: Draft {
                wifi: Some(WifiNetwork {
                    ssid: "Casa 5G".to_owned(),
                    security: WifiSecurity::WpaPsk,
                    password: "secret".to_owned(),
                    hidden: false,
                }),
                ..Draft::default()
            },
            phase: Phase::Asking,
            started: Instant::now(),
            last_fraction: 0.0,
        };
        let [entry] = sent_entries(&outgoing).try_into().expect("one entry");
        assert_eq!(entry.title, "Casa 5G");
        assert_eq!(
            entry.kind,
            RecentKind::WifiSent {
                ssid: "Casa 5G".to_owned()
            }
        );
    }
}
