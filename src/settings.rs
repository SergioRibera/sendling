//! User settings, persisted with the istmo data-store plugin (one key per
//! setting in the `settings` namespace).

use std::path::PathBuf;

use istmo::Runtime;
use istmo_data_store::{DataStoreClient, DataStoreConfig};

use crate::service::Visibility;

const NAMESPACE: &str = "settings";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent on/off settings, one per switch in Settings"
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    pub(crate) device_name: String,
    /// What the user picked; [`Visibility::Temporary`] is stored as
    /// [`Visibility::Hidden`], its state once the app restarts.
    pub(crate) visibility: Visibility,
    pub(crate) save_dir: PathBuf,
    pub(crate) open_at_login: bool,
    pub(crate) start_minimized: bool,
    pub(crate) keep_running: bool,
    pub(crate) theme: ThemeMode,
    pub(crate) wake_over_bluetooth: bool,
    pub(crate) notify_nearby: bool,
    /// Keep a crash report (sismo) to offer at the next start.
    pub(crate) crash_reports: bool,
    /// 0 picks any free port.
    pub(crate) port: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            device_name: default_device_name(),
            visibility: Visibility::Everyone,
            save_dir: default_save_dir(),
            open_at_login: false,
            start_minimized: false,
            keep_running: true,
            theme: ThemeMode::System,
            wake_over_bluetooth: true,
            notify_nearby: true,
            crash_reports: false,
            port: 0,
        }
    }
}

/// The name the OS shows for this computer: the "pretty" name the user
/// typed when it has one (macOS `ComputerName`, systemd `PRETTY_HOSTNAME`),
/// else the host name without its `.local` suffix. istmo has no device
/// name plugin yet.
fn default_device_name() -> String {
    pretty_name()
        .or_else(|| {
            let host = gethostname::gethostname().to_string_lossy().into_owned();
            let host = host.trim().trim_end_matches(".local").to_owned();
            (!host.is_empty()).then_some(host)
        })
        .unwrap_or_else(|| "Sendling".to_owned())
}

#[cfg(target_os = "linux")]
fn pretty_name() -> Option<String> {
    let info = std::fs::read_to_string("/etc/machine-info").ok()?;
    info.lines()
        .find_map(|line| line.strip_prefix("PRETTY_HOSTNAME="))
        .map(|value| value.trim().trim_matches('"').to_owned())
        .filter(|name| !name.is_empty())
}

#[cfg(target_os = "macos")]
fn pretty_name() -> Option<String> {
    let output = std::process::Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()?;
    let name = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (output.status.success() && !name.is_empty()).then_some(name)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const fn pretty_name() -> Option<String> {
    None
}

fn default_save_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    let downloads = home.join("Downloads");
    if downloads.is_dir() { downloads } else { home }
}

impl Visibility {
    const fn key(self) -> &'static str {
        match self {
            Self::Everyone => "everyone",
            Self::Temporary | Self::Hidden => "hidden",
        }
    }

    fn from_key(key: &str) -> Self {
        if key == "hidden" {
            Self::Hidden
        } else {
            Self::Everyone
        }
    }
}

impl ThemeMode {
    const fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn from_key(key: &str) -> Self {
        match key {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }
}

/// The data-store client the settings live in.
#[derive(Debug, Clone)]
pub(crate) struct SettingsStore {
    client: std::sync::Arc<DataStoreClient>,
}

impl PartialEq for SettingsStore {
    fn eq(&self, _other: &Self) -> bool {
        // One store per app.
        true
    }
}

impl SettingsStore {
    /// # Errors
    /// The data-store plugin is not available.
    pub(crate) async fn open(runtime: &std::sync::Arc<Runtime>) -> Result<Self, istmo::IstmoError> {
        let client =
            DataStoreClient::from_runtime_with(runtime, DataStoreConfig::new(NAMESPACE)).await?;
        Ok(Self {
            client: std::sync::Arc::new(client),
        })
    }

    /// The stored settings; anything missing or unreadable keeps its
    /// default.
    pub(crate) async fn load(&self) -> Settings {
        let defaults = Settings::default();
        let string = |key: &'static str| async move {
            self.client
                .get_string(key.to_owned())
                .await
                .inspect_err(|err| log::warn!("cannot read setting {key}: {err}"))
                .ok()
                .flatten()
        };
        let flag = |key: &'static str, default: bool| async move {
            self.client
                .get_bool(key.to_owned())
                .await
                .ok()
                .flatten()
                .unwrap_or(default)
        };
        Settings {
            device_name: string("device_name")
                .await
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(defaults.device_name),
            visibility: string("visibility")
                .await
                .map_or(defaults.visibility, |key| Visibility::from_key(&key)),
            save_dir: string("save_dir")
                .await
                .map_or(defaults.save_dir, PathBuf::from),
            open_at_login: flag("open_at_login", defaults.open_at_login).await,
            start_minimized: flag("start_minimized", defaults.start_minimized).await,
            keep_running: flag("keep_running", defaults.keep_running).await,
            theme: string("theme")
                .await
                .map_or(defaults.theme, |key| ThemeMode::from_key(&key)),
            wake_over_bluetooth: flag("wake_over_bluetooth", defaults.wake_over_bluetooth).await,
            notify_nearby: flag("notify_nearby", defaults.notify_nearby).await,
            crash_reports: flag("crash_reports", defaults.crash_reports).await,
            port: self
                .client
                .get_i64("port".to_owned())
                .await
                .ok()
                .flatten()
                .and_then(|port| u16::try_from(port).ok())
                .unwrap_or(defaults.port),
        }
    }

    /// Write every setting; failures are logged, the UI keeps its state.
    pub(crate) async fn save(&self, settings: Settings) {
        let strings = [
            ("device_name", settings.device_name),
            ("visibility", settings.visibility.key().to_owned()),
            ("save_dir", settings.save_dir.to_string_lossy().into_owned()),
            ("theme", settings.theme.key().to_owned()),
        ];
        for (key, value) in strings {
            if let Err(err) = self.client.set_string(key.to_owned(), value).await {
                log::warn!("cannot save setting {key}: {err}");
            }
        }
        let flags = [
            ("open_at_login", settings.open_at_login),
            ("start_minimized", settings.start_minimized),
            ("keep_running", settings.keep_running),
            ("wake_over_bluetooth", settings.wake_over_bluetooth),
            ("notify_nearby", settings.notify_nearby),
            ("crash_reports", settings.crash_reports),
        ];
        for (key, value) in flags {
            if let Err(err) = self.client.set_bool(key.to_owned(), value).await {
                log::warn!("cannot save setting {key}: {err}");
            }
        }
        if let Err(err) = self
            .client
            .set_i64("port".to_owned(), i64::from(settings.port))
            .await
        {
            log::warn!("cannot save setting port: {err}");
        }
    }
}
