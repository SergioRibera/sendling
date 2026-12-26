//! The one place that changes the app: UI handlers, the tray and the
//! engine's events all go through [`Controller`], which updates the radio
//! station, talks to the engine and persists settings.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use freya::prelude::*;
use freya::radio::{ChannelSelection, DataReducer, RadioStation};

use istmo_autostart::{AutostartClient, AutostartError, AutostartOptions, AutostartState};
use istmo_file_picker::{FilePickerClient, FolderPickConfig, PickConfig};
use istmo_opener::{OpenerClient, SchemePolicy};

use crate::memory::{Memory, WindowSize};
use crate::notify::Notifier;
use crate::service::{
    Answer, Command, Device, Event, Outcome, Service, TransferId, TransferUpdate, Visibility,
};
use crate::settings::{Settings, SettingsStore};
use crate::state::{Action, AppState, Channel, Incoming, Page, Phase};
#[cfg(target_os = "linux")]
use crate::{
    service::{ItemKind, PreparedItem},
    state::Draft,
};
use sendling_share::{Decline, WifiNetwork};

pub(crate) type Station = RadioStation<AppState, Channel>;

/// Links the opener may hand to the system: the defaults plus `file:` to
/// show received files in the file manager.
fn open_policy() -> SchemePolicy {
    SchemePolicy::default().allow("file")
}

#[derive(Clone)]
pub(crate) struct Controller {
    station: Station,
    service: Service,
    store: SettingsStore,
    memory: Memory,
    picker: Arc<FilePickerClient>,
    opener: Arc<OpenerClient>,
    launcher: State<Option<LaunchHandle>>,
    /// Wakes the tray when the visibility changed.
    visibility: Arc<tokio::sync::Notify>,
    notifier: Notifier,
    /// Who else hears the engine's events, once they are in the state.
    #[cfg(target_os = "linux")]
    watchers: Arc<std::sync::Mutex<Vec<tokio::sync::mpsc::UnboundedSender<Event>>>>,
}

impl PartialEq for Controller {
    fn eq(&self, other: &Self) -> bool {
        self.service == other.service
    }
}

impl std::fmt::Debug for Controller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Controller").finish_non_exhaustive()
    }
}

impl Controller {
    #[must_use]
    pub(crate) fn new(
        station: Station,
        service: Service,
        store: SettingsStore,
        memory: Memory,
        picker: FilePickerClient,
        opener: OpenerClient,
    ) -> Self {
        Self {
            station,
            service,
            store,
            memory,
            picker: Arc::new(picker),
            opener: Arc::new(opener),
            launcher: State::create_global(None),
            visibility: Arc::new(tokio::sync::Notify::new()),
            notifier: Notifier::default(),
            #[cfg(target_os = "linux")]
            watchers: Arc::default(),
        }
    }

    #[must_use]
    pub(crate) const fn station(&self) -> Station {
        self.station
    }

    /// Run `action`, notify the channel the reducer picked, and save what
    /// is remembered when it changed.
    pub(crate) fn dispatch(&self, action: Action) {
        let mut station = self.station;
        let revisions = |state: &AppState| {
            (
                state.recent_rev,
                state.devices_rev,
                state.settings.visibility,
            )
        };
        let before = revisions(&station.peek());
        let selection = station.write_channel(Channel::Quiet).reduce(action);
        if let ChannelSelection::Select(channel) = selection {
            drop(station.write_channel(channel));
        }
        let after = revisions(&station.peek());
        if after.0 != before.0 {
            let recent = station.peek().recent.clone();
            let memory = self.memory.clone();
            tokio::spawn(async move { memory.save_recent(&recent).await });
        }
        if after.1 != before.1 {
            let devices = station.peek().known_devices.clone();
            let memory = self.memory.clone();
            tokio::spawn(async move { memory.save_devices(devices).await });
        }
        if after.2 != before.2 {
            self.visibility.notify_one();
        }
    }

    /// Returns once the visibility changed since the last call.
    #[expect(clippy::future_not_send, reason = "awaited in the startup task")]
    pub(crate) async fn visibility_changed(&self) {
        self.visibility.notified().await;
    }

    /// The window size to open with next time.
    pub(crate) fn remember_window(&self, size: WindowSize) {
        if self.station.peek().window == Some(size) {
            return;
        }
        self.dispatch(Action::RememberWindow(size));
        let memory = self.memory.clone();
        tokio::spawn(async move { memory.save_window(size).await });
    }

    fn remember_pick_dir(&self, paths: &[PathBuf]) {
        let Some(dir) = paths.first().and_then(|path| path.parent()) else {
            return;
        };
        let dir = dir.to_path_buf();
        if self.station.peek().pick_dir.as_ref() == Some(&dir) {
            return;
        }
        self.dispatch(Action::RememberPickDir(dir.clone()));
        let memory = self.memory.clone();
        tokio::spawn(async move { memory.save_pick_dir(&dir).await });
    }

    fn settings(&self) -> Settings {
        self.station.peek().settings.clone()
    }

    /// Advertise with the current settings; also called once at start.
    pub(crate) fn advertise(&self) {
        let settings = self.settings();
        self.service.send(Command::Advertise {
            name: settings.device_name,
            visibility: settings.visibility,
            port: settings.port,
            notify_nearby: settings.notify_nearby,
        });
    }

    /// Change settings, persist them, and re-advertise when something the
    /// peers see changed.
    pub(crate) fn update_settings(&self, change: impl FnOnce(&mut Settings)) {
        let before = self.settings();
        let mut after = before.clone();
        change(&mut after);
        if after == before {
            return;
        }
        let readvertise = after.device_name != before.device_name
            || after.visibility != before.visibility
            || after.port != before.port
            || after.notify_nearby != before.notify_nearby;
        let open_at_login =
            (after.open_at_login != before.open_at_login).then_some(after.open_at_login);
        if after.crash_reports != before.crash_reports {
            crate::crashes::set_enabled(after.crash_reports);
            if !after.crash_reports {
                // Its report was just deleted.
                self.dispatch(Action::Crash(None));
            }
        }
        self.save_settings(after);
        if readvertise {
            self.advertise();
        }
        if let Some(on) = open_at_login {
            self.set_open_at_login(on);
        }
    }

    fn save_settings(&self, settings: Settings) {
        self.dispatch(Action::SetSettings(settings.clone()));
        let store = self.store.clone();
        tokio::spawn(async move { store.save(settings).await });
    }

    /// Register with the OS or unregister, then show what the OS answers:
    /// a login item the user turned off in the system settings stays off
    /// (the OS opens its settings page instead).
    fn set_open_at_login(&self, on: bool) {
        let this = self.clone();
        spawn(async move {
            let asked = if on { Login::Enable } else { Login::Disable };
            match asked.call().await {
                Ok(state) => this.reflect_open_at_login(state.is_enabled()),
                Err(err) => {
                    log::warn!("open at login: {err}");
                    this.reflect_open_at_login(!on);
                }
            }
        });
    }

    /// The switch follows the OS, which the user can change on their own.
    #[expect(clippy::future_not_send, reason = "joined into the startup task")]
    pub(crate) async fn sync_open_at_login(&self) {
        match Login::Status.call().await {
            Ok(AutostartState::Unsupported) => {}
            Ok(state) => self.reflect_open_at_login(state.is_enabled()),
            Err(err) => log::warn!("open at login: {err}"),
        }
    }

    fn reflect_open_at_login(&self, on: bool) {
        let mut settings = self.settings();
        if settings.open_at_login != on {
            settings.open_at_login = on;
            self.save_settings(settings);
        }
    }

    pub(crate) fn set_visibility(&self, visibility: Visibility) {
        self.dispatch(Action::SetVisibility(visibility));
        if visibility.is_visible() {
            self.notifier.visible();
        }
        let store = self.store.clone();
        let settings = self.settings();
        tokio::spawn(async move { store.save(settings).await });
        self.advertise();
    }

    /// Ends "Everyone for 10 minutes" once its time is up; the root calls
    /// it on a timer.
    pub(crate) fn tick_visibility(&self) {
        let Some(until) = self.station.peek().visible_until else {
            return;
        };
        if until <= Instant::now() {
            self.set_visibility(Visibility::Hidden);
        } else {
            self.dispatch(Action::Tick);
        }
    }

    pub(crate) fn apply_event(&self, event: Event) {
        match &event {
            Event::Incoming { id, request } => self.notifier.incoming(*id, request),
            Event::NearbySharing if !self.station.peek().nearby_sharing => {
                self.notifier.nearby_sharing();
            }
            Event::Transfer {
                id,
                update: TransferUpdate::Done(outcome),
            } => self.notify_done(*id, outcome),
            _ => {}
        }
        let incoming = matches!(event, Event::Incoming { .. });
        #[cfg(target_os = "linux")]
        let told = event.clone();
        self.dispatch(Action::Engine(event));
        #[cfg(target_os = "linux")]
        self.tell_watchers(&told);
        if incoming {
            self.measure_requests();
        }
    }

    /// A request that ended takes its notification along; what arrived
    /// gets one of its own.
    fn notify_done(&self, id: TransferId, outcome: &Outcome) {
        let station = self.station.peek();
        let Some(incoming) = station.incoming.iter().find(|incoming| incoming.id == id) else {
            return;
        };
        self.notifier.answered(id);
        if let Outcome::Received { files, texts, wifi } = outcome {
            let networks: Vec<String> = wifi.iter().map(|network| network.ssid.clone()).collect();
            self.notifier
                .received(id, &incoming.request.sender, files, texts, &networks);
        }
    }

    /// Open a GitHub issue about the last crash, filled in, and the
    /// report's folder to attach it from.
    pub(crate) fn report_crash(&self) {
        let Some(crash) = self.station.peek().crash.clone() else {
            return;
        };
        self.open(&crash.issue_url());
        self.open(&crash.folder().to_string_lossy());
        self.crash_answered();
    }

    pub(crate) fn show_crash_folder(&self) {
        if let Some(crash) = &self.station.peek().crash {
            self.open(&crash.folder().to_string_lossy());
        }
    }

    /// The crash notice is closed; it does not come back for this report.
    pub(crate) fn crash_answered(&self) {
        let Some(crash) = self.station.peek().crash.clone() else {
            return;
        };
        self.dispatch(Action::Crash(None));
        self.notifier.crash_answered();
        let memory = self.memory.clone();
        tokio::spawn(async move { memory.save_crashes_seen(crash.written_ns).await });
    }

    #[must_use]
    pub(crate) const fn notifier(&self) -> &Notifier {
        &self.notifier
    }

    /// Free space of the save folder for every request still asking, so the
    /// sheet can say what fits before the user accepts.
    pub(crate) fn measure_requests(&self) {
        let dir = self.settings().save_dir;
        let pending: Vec<TransferId> = self
            .station
            .peek()
            .incoming
            .iter()
            .filter(|incoming| incoming.phase == Phase::Asking)
            .map(|incoming| incoming.id)
            .collect();
        if pending.is_empty() {
            return;
        }
        // The folder may not exist yet; it is created on accept.
        let probe = dir.ancestors().find(|path| path.exists()).unwrap_or(&dir);
        match fs4::available_space(probe) {
            Ok(available) => {
                for id in pending {
                    self.dispatch(Action::Space { id, available });
                }
            }
            Err(err) => log::warn!("cannot read the free space of the save folder: {err}"),
        }
    }

    pub(crate) fn navigate(&self, page: Page) {
        let previous = self.station.peek().page;
        self.dispatch(Action::Navigate(page));
        self.sync_discovery(previous, page);
    }

    /// Open Settings, or close it back to the page under it.
    pub(crate) fn toggle_settings(&self) {
        let page = {
            let state = self.station.peek();
            if state.page == Page::Settings {
                state.page_under_settings()
            } else {
                Page::Settings
            }
        };
        self.navigate(page);
    }

    /// Discovery runs while the device list is on screen.
    fn sync_discovery(&self, previous: Page, page: Page) {
        let picking = |page: Page| page == Page::Send;
        if picking(page) && !picking(previous) {
            self.service.send(Command::StartDiscovery {
                wake: self.settings().wake_over_bluetooth,
            });
        } else if !picking(page) && picking(previous) {
            self.service.send(Command::StopDiscovery);
        }
    }

    /// Add files or folders to the draft and go pick a device.
    pub(crate) fn add_paths(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.dispatch(Action::Preparing(paths.len()));
        self.service.send(Command::Prepare(paths));
        if self.station.peek().outgoing.is_none() {
            self.navigate(Page::Send);
        }
    }

    pub(crate) fn add_text(&self, text: &str) {
        let text = text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        self.dispatch(Action::AddText(text));
        self.navigate(Page::Send);
    }

    pub(crate) fn discard_draft(&self) {
        self.dispatch(Action::ClearDraft);
        self.navigate(Page::Home);
    }

    /// Put this computer's Wi-Fi network, password included, in the draft.
    /// The system may ask the user first (keychain, polkit).
    pub(crate) fn share_wifi(&self) {
        let this = self.clone();
        spawn(async move {
            match sendling_wifi::current().await {
                Ok(network) => {
                    this.dispatch(Action::AddWifi(network));
                    // Through `navigate`, which starts discovery.
                    this.navigate(Page::Send);
                }
                Err(err) => this.dispatch(Action::Notice(err.to_string())),
            }
        });
    }

    /// Re-read which Wi-Fi network the computer is on.
    #[expect(clippy::future_not_send, reason = "awaited on Freya's executor")]
    pub(crate) async fn refresh_wifi(&self) {
        let ssid = sendling_wifi::current_ssid().await;
        if self.station.peek().wifi_ssid != ssid {
            self.dispatch(Action::WifiSsid(ssid));
        }
    }

    /// Join a network someone shared.
    ///
    /// # Errors
    /// The system refused or could not reach the network.
    #[expect(clippy::future_not_send, reason = "awaited on Freya's executor")]
    pub(crate) async fn connect_wifi(
        &self,
        network: WifiNetwork,
    ) -> Result<(), sendling_wifi::WifiError> {
        sendling_wifi::connect(network).await?;
        self.refresh_wifi().await;
        Ok(())
    }

    pub(crate) fn pick_files(&self) {
        let this = self.clone();
        spawn(async move {
            let picker = this.picker.clone();
            let start = this
                .station
                .peek()
                .pick_dir
                .as_ref()
                .map(|dir| dir.to_string_lossy().into_owned());
            let paths = tokio::spawn(async move {
                let config = PickConfig {
                    dialog_title: Some("Choose files to send".to_owned()),
                    allow_multiple: true,
                    start_directory_hint: start,
                    ..PickConfig::default()
                };
                let files = picker.pick_files(config).await.unwrap_or_else(|err| {
                    log::warn!("file picker failed: {err}");
                    Vec::new()
                });
                let mut paths = Vec::with_capacity(files.len());
                for file in files {
                    if let Ok(Some(path)) = picker.path(file.handle).await {
                        paths.push(PathBuf::from(path));
                    }
                }
                paths
            })
            .await
            .unwrap_or_default();
            this.remember_pick_dir(&paths);
            this.add_paths(paths);
        });
    }

    pub(crate) fn pick_folder_to_send(&self) {
        let this = self.clone();
        let start = self.station.peek().pick_dir.clone();
        spawn(async move {
            if let Some(folder) = this
                .pick_folder("Choose a folder to send", start.as_deref())
                .await
            {
                let folders = vec![folder];
                this.remember_pick_dir(&folders);
                this.add_paths(folders);
            }
        });
    }

    /// A folder from istmo's picker, as a path.
    fn pick_folder(
        &self,
        title: &str,
        start: Option<&Path>,
    ) -> impl Future<Output = Option<PathBuf>> + Send + use<> {
        let picker = Arc::clone(&self.picker);
        let config = FolderPickConfig {
            dialog_title: Some(title.to_owned()),
            start_directory_hint: start.map(|dir| dir.to_string_lossy().into_owned()),
            ..FolderPickConfig::default()
        };
        let task = tokio::spawn(async move {
            let folder = match picker.pick_folder(config).await {
                Ok(folder) => folder?,
                Err(err) => {
                    log::warn!("folder picker failed: {err}");
                    return None;
                }
            };
            picker
                .path(folder.handle)
                .await
                .ok()
                .flatten()
                .map(PathBuf::from)
        });
        async move { task.await.ok().flatten() }
    }

    pub(crate) fn pick_save_dir(&self) {
        let this = self.clone();
        let current = self.settings().save_dir;
        spawn(async move {
            if let Some(folder) = this
                .pick_folder("Save received files to", Some(&current))
                .await
            {
                this.update_settings(|settings| settings.save_dir = folder);
                this.measure_requests();
            }
        });
    }

    pub(crate) fn send_to(&self, device: Device) {
        let draft = self.station.peek().draft.clone();
        if draft.count() == 0 || !device.is_reachable() {
            return;
        }
        let id = Service::new_transfer_id();
        self.dispatch(Action::StartSend {
            id,
            device: device.clone(),
        });
        self.service.send(Command::StopDiscovery);
        self.service.send(Command::Send {
            id,
            name: self.settings().device_name,
            device,
            paths: draft.sendable().map(|item| item.path.clone()).collect(),
            files: Vec::new(),
            texts: draft.texts,
            wifi: draft.wifi.into_iter().collect(),
        });
    }

    /// Close the outgoing result; `again` returns to the device list with
    /// the same items.
    pub(crate) fn finish_send(&self, again: bool) {
        self.dispatch(Action::FinishSend { keep_draft: again });
        if again {
            self.service.send(Command::StartDiscovery {
                wake: self.settings().wake_over_bluetooth,
            });
        }
    }

    pub(crate) fn cancel(&self, id: TransferId) {
        self.service.send(Command::Cancel(id));
    }

    pub(crate) fn answer(&self, id: TransferId, accepted: bool) {
        let fits = self
            .station
            .peek()
            .incoming
            .iter()
            .find(|incoming| incoming.id == id)
            .is_none_or(Incoming::fits);
        let answer = match (accepted, fits) {
            (true, _) => Answer::Accept(self.settings().save_dir),
            // Quick Share shows the sender why: there is no room here.
            (false, false) => Answer::Decline(Decline::NotEnoughSpace),
            (false, true) => Answer::Decline(Decline::Rejected),
        };
        self.notifier.answered(id);
        self.dispatch(Action::Answer { id, accepted });
        self.service.send(Command::Answer { id, answer });
    }

    /// Open a link, or a local path with the system's handler.
    pub(crate) fn open(&self, target: &str) {
        let url = if Path::new(target).is_absolute() {
            file_url(Path::new(target))
        } else {
            target.to_owned()
        };
        let opener = self.opener.clone();
        tokio::spawn(async move {
            if let Err(err) = opener.open_checked(url, &open_policy()).await {
                log::warn!("cannot open: {err}");
            }
        });
    }

    /// Show the folder holding `path` (or `path` itself when it is one).
    pub(crate) fn show_in_folder(&self, path: &Path) {
        let folder = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        self.open(&folder.to_string_lossy());
    }

    pub(crate) fn copy(text: String) {
        spawn(async move {
            if let Err(err) = Clipboard::set(TransferData::text(text)).await {
                log::warn!("cannot copy: {err:?}");
            }
        });
    }

    /// The renderer handle, from the startup task; needed to open the
    /// window from outside it.
    pub(crate) fn set_launcher(&self, launcher: LaunchHandle) {
        let mut slot = self.launcher;
        slot.set(Some(launcher));
    }

    /// Raise the window, or open it again when it was closed to the tray.
    pub(crate) fn show_window(&self) {
        let Some(launcher) = self.launcher.peek().clone() else {
            return;
        };
        let this = self.clone();
        drop(launcher.post_callback(move |renderer| this.show_window_in(renderer)));
    }

    /// [`Self::show_window`] from inside a renderer callback (the tray).
    pub(crate) fn show_window_in(&self, renderer: &mut RendererContext) {
        if renderer.windows().is_empty() {
            renderer.launch_window(crate::shell::window(self.clone()));
            return;
        }
        for window in renderer.windows_mut().values_mut() {
            let window = window.window_mut();
            window.set_visible(true);
            window.set_minimized(false);
            window.focus_window();
        }
    }

    pub(crate) fn quit(&self) {
        if let Some(launcher) = self.launcher.peek().clone() {
            drop(launcher.post_callback(crate::shell::exit));
        }
    }
}

/// What to ask the OS about "Open at login".
#[derive(Debug, Clone, Copy)]
enum Login {
    Status,
    Enable,
    Disable,
}

impl Login {
    /// The plugin call, on tokio like every other one.
    async fn call(self) -> Result<AutostartState, AutostartError> {
        let answer = tokio::spawn(async move {
            let client = AutostartClient::acquire()?;
            match self {
                Self::Status => client.status().await,
                Self::Enable => client.enable(AutostartOptions::default()).await,
                Self::Disable => client.disable().await,
            }
        })
        .await
        .map_err(|err| AutostartError::Backend(err.to_string()))?;
        answer.map_err(AutostartError::from)
    }
}

/// `file://` URL with everything outside the unreserved set and `/`
/// percent-encoded.
fn file_url(path: &Path) -> String {
    use std::fmt::Write as _;
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut url = String::from("file://");
    if !raw.starts_with('/') {
        url.push('/');
    }
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            url.push(char::from(byte));
        } else {
            let _ = write!(url, "%{byte:02X}");
        }
    }
    url
}

/// For the actions of `crate::actions`, which work beside the window and
/// leave its draft and its send alone.
#[cfg(target_os = "linux")]
impl Controller {
    /// The engine's events from now on, each one after the state has it.
    pub(crate) fn watch(&self) -> tokio::sync::mpsc::UnboundedReceiver<Event> {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        self.watchers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(sender);
        receiver
    }

    fn tell_watchers(&self, event: &Event) {
        self.watchers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|watcher| watcher.send(event.clone()).is_ok());
    }

    /// Look for devices from scratch: the ones in reach are found again.
    pub(crate) fn start_looking(&self) {
        self.service.send(Command::StartDiscovery {
            wake: self.settings().wake_over_bluetooth,
        });
    }

    /// Stop looking, unless the device list is on screen.
    pub(crate) fn stop_looking(&self) {
        if self.station.peek().page != Page::Send {
            self.service.send(Command::StopDiscovery);
        }
    }

    /// Send without the window: Recent keeps it, and its events tell the
    /// rest.
    pub(crate) fn send_in_background(
        &self,
        device: Device,
        files: Vec<sendling_share::FileToSend>,
        texts: Vec<String>,
    ) -> TransferId {
        let id = Service::new_transfer_id();
        let items = files
            .iter()
            .map(|file| PreparedItem {
                path: file.path.clone(),
                name: file.name.clone(),
                kind: ItemKind::File,
                size: file.size,
                mime_type: file.mime_type.clone(),
                error: None,
            })
            .collect();
        self.dispatch(Action::StartBackgroundSend {
            id,
            device: device.clone(),
            draft: Draft {
                items,
                texts: texts.clone(),
                ..Draft::default()
            },
        });
        self.service.send(Command::Send {
            id,
            name: self.settings().device_name,
            device,
            paths: Vec::new(),
            files,
            texts,
            wifi: Vec::new(),
        });
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls_are_encoded() {
        assert_eq!(
            file_url(Path::new("/home/me/My Files/ñ.txt")),
            "file:///home/me/My%20Files/%C3%B1.txt"
        );
    }
}
