//! Desktop runtime. There is no Kotlin / Swift side on desktop, so the
//! plugins either run as Rust hosts in-process or are answered by the
//! small emulator below.

use std::sync::Arc;

use istmo::plugins::{
    DocumentsPublisher, NetworkStatePublisher, Startup, ThemePreferencePublisher,
};
use istmo::{Envelope, Frame, Runtime, RuntimeConfig, RuntimeInit};
use istmo_autostart::{
    AutostartHost, AutostartPublisher, DesktopAutostart, LaunchReason, LaunchReasonClient,
};
use istmo_data_store::{DataStoreHost, DesktopDataStoreFactory};
use istmo_file_picker::{DesktopFilePicker, FilePickerHost};
use istmo_notifications::{DesktopNotifications, NotificationsHost};
use istmo_opener::{DesktopOpener, OpenerHost, SchemePolicy};

/// `[app] id` in istmo.toml: the Wayland app id and the desktop entry the
/// notification server shows Sendling's notifications under.
pub(crate) const APP_ID: &str = "rs.sergioribera.sendling";

/// How often the theme and network samplers run. The theme sampler runs
/// `gsettings` / `defaults` and caps itself at once every two seconds.
const SAMPLE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

/// The running desktop runtime and what keeps it the only instance.
#[derive(Debug)]
pub struct Desktop {
    pub runtime: Arc<Runtime>,
    /// Started by "Open at login": open to the tray.
    pub at_login: bool,
    /// Hands later launches (and the files they name) to this process
    /// while it lives.
    _instance: DocumentsPublisher,
    /// Takes drops on Wayland for the window registered with istmo-window;
    /// dropping it closes that connection.
    _drops: Arc<istmo_dnd::DndPublisher>,
}

/// Start the desktop runtime: register the Rust hosts and answer every
/// other outbound call on a background thread.
///
/// The runtime is installed process-wide, as on mobile, so
/// `Runtime::global()` and the clients' `acquire()` constructors work the
/// same in every shell.
///
/// `None` when Sendling already runs: the files of this launch (if any)
/// went to that instance, which also raises its window. Exit then.
///
/// # Errors
/// The runtime cannot start or a built-in plugin is not declared.
pub fn start() -> Result<Option<Desktop>, Box<dyn std::error::Error>> {
    let RuntimeInit { runtime, outbound } = Runtime::init(RuntimeConfig::inline())?;

    // First, so the login marker never reaches the files of this launch.
    let autostart = istmo_autostart::autostart_config!();
    let args = AutostartPublisher::install(&runtime, &autostart, std::env::args_os().skip(1))?;
    let at_login = LaunchReasonClient::from_runtime(&runtime)?
        .current()?
        .is_some_and(LaunchReason::is_login);

    // A second launch hands its files to the first and quits
    // (`[app] single_instance` in istmo.toml).
    let instance =
        match DocumentsPublisher::start(&runtime, args, istmo::single_instance!().as_ref())? {
            Startup::Primary(publisher) => publisher,
            Startup::Forwarded => return Ok(None),
        };

    // Local hosts answer in-process; their calls never reach `outbound`.
    runtime.register_host(DataStoreHost::new(DesktopDataStoreFactory));
    runtime.register_host(AutostartHost::new(DesktopAutostart::new(autostart)));
    let notifications = notifications();
    runtime.register_host(NotificationsHost::new(notifications.clone()));
    // Now, not on the first call: a click that started the app is
    // delivered before the UI subscribes.
    notifications.attach(&runtime);
    let file_picker = DesktopFilePicker::new();
    // Forgets a picked file's path once the client drops its handle.
    file_picker.install_release_hook(&runtime);
    runtime.register_host(FilePickerHost::new(file_picker));
    // `file:` too: "Show in folder" opens the folder in the file manager.
    runtime.register_host(OpenerHost::new(DesktopOpener::with_policy(
        SchemePolicy::default().allow("file"),
    )));
    start_samplers(&runtime);
    // winit delivers no drops on Wayland: istmo-dnd takes them from the
    // compositor for the window `shell` registers. Elsewhere it stays idle
    // and Freya's drop events do it.
    let drops = istmo_dnd::register_desktop(&runtime);
    if let Err(err) = drops.follow_registry(istmo_window::WindowRegistry::global()) {
        log::warn!("system drops unavailable: {err}");
    }

    let emulator = Arc::clone(&runtime);
    let spawned = std::thread::Builder::new()
        .name("desktop-emulator".into())
        .spawn(move || {
            while let Ok(envelope) = outbound.recv() {
                emulate(&emulator, envelope);
            }
        });
    if let Err(err) = spawned {
        log::error!("cannot start the desktop emulator: {err}");
    }
    Ok(Some(Desktop {
        runtime,
        at_login,
        _instance: instance,
        _drops: drops,
    }))
}

/// The desktop has no native observers: sample the light/dark preference
/// and the network link on a thread and publish them on change.
fn start_samplers(runtime: &Arc<Runtime>) {
    let theme = ThemePreferencePublisher::install(runtime)
        .inspect_err(|err| log::warn!("theme preference unavailable: {err}"))
        .ok();
    let network = NetworkStatePublisher::install(runtime)
        .inspect_err(|err| log::warn!("network state unavailable: {err}"))
        .ok();
    let (Some(mut theme), Some(mut network)) = (theme, network) else {
        return;
    };
    // First samples before the window opens, so it starts in the right
    // theme and with the right link.
    theme.tick();
    network.tick();
    let spawned = std::thread::Builder::new()
        .name("desktop-samplers".into())
        .spawn(move || {
            loop {
                std::thread::sleep(SAMPLE_INTERVAL);
                theme.tick();
                network.tick();
            }
        });
    if let Err(err) = spawned {
        log::error!("cannot start the desktop samplers: {err}");
    }
}

/// Answer a frame meant for a native backend that does not exist on
/// desktop. Match on `plugin_id` / `method` to emulate one, encoding the
/// return value with `istmo::codec::encode`.
fn emulate(runtime: &Arc<Runtime>, envelope: Envelope) {
    let (call_id, what) = match envelope.frame {
        Frame::Call {
            call_id,
            plugin_id,
            method,
            ..
        } => (call_id, format!("{plugin_id}::{method}")),
        Frame::CreateInstance {
            call_id, plugin_id, ..
        } => (call_id, format!("{plugin_id} instance")),
        other => {
            log::debug!("desktop emulator ignores {other:?}");
            return;
        }
    };
    log::warn!("{what} has no desktop backend; failing the call");
    // An empty error payload reaches the caller as
    // `IstmoError::PluginError` instead of leaving it waiting forever.
    let reply = Envelope::new(Frame::Respond {
        call_id,
        result: Err(Vec::new()),
    });
    if let Err(err) = runtime.dispatch_inbound(reply) {
        log::debug!("desktop emulator reply for {what} dropped: {err}");
    }
}

/// The notification host, under Sendling's app id: the default is the
/// executable name, which matches no desktop entry.
#[cfg(target_os = "linux")]
fn notifications() -> DesktopNotifications {
    let options = istmo_notifications::desktop::linux::LinuxOptions::new().with_app_id(APP_ID);
    let options = match crate::actions::offer() {
        Some(connection) => options.with_connection(connection),
        None => options,
    };
    DesktopNotifications::builder(options.start()).build()
}

/// The notification host. Windows takes the registration `main` made.
#[cfg(not(target_os = "linux"))]
fn notifications() -> DesktopNotifications {
    DesktopNotifications::default()
}
