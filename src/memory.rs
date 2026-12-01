//! What Sendling remembers between runs that is not a setting: Recent,
//! the window size, the folder the file dialogs last opened in, the
//! devices you sent to.
//!
//! Each record is encoded on its own under one key of the `memory`
//! data-store namespace, so a record whose layout changed, or that no
//! longer decodes, reads as its `Default` without touching the others.
//! Fields only ever go at the end of a record.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use istmo::Runtime;
use istmo::codec::{Decode, Encode};
use istmo_data_store::{DataStoreClient, DataStoreConfig};

use crate::state::{RecentEntry, RecentKind};

const NAMESPACE: &str = "memory";

/// Recent keeps this many entries.
pub(crate) const RECENT_LIMIT: usize = 30;
/// Devices remembered for ordering the device list.
pub(crate) const DEVICES_LIMIT: usize = 8;

/// One record of [`Memory`].
trait Record: Encode + Decode + Default + Sync {
    const KEY: &'static str;
}

#[istmo::message]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct StoredRecent {
    entries: Vec<StoredEntry>,
}

#[istmo::message]
#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredEntry {
    title: String,
    peer: String,
    size: u64,
    /// Milliseconds since the Unix epoch.
    at: u64,
    kind: StoredKind,
}

#[istmo::message]
#[derive(Debug, Clone, PartialEq, Eq)]
enum StoredKind {
    Received { files: Vec<String> },
    Sent,
    Text(String),
    Wifi { ssid: String },
    WifiSent { ssid: String },
}

impl Record for StoredRecent {
    const KEY: &'static str = "recent";
}

/// The window's last size, in logical pixels.
#[istmo::message]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WindowSize {
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl Record for WindowSize {
    const KEY: &'static str = "window";
}

#[istmo::message]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Places {
    /// Where the last files to send were picked.
    pick_dir: Option<String>,
}

impl Record for Places {
    const KEY: &'static str = "places";
}

/// Endpoint ids sent to, most recent first.
#[istmo::message]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Devices {
    ids: Vec<String>,
}

impl Record for Devices {
    const KEY: &'static str = "devices";
}

/// The newest crash report the user already answered.
#[istmo::message]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CrashesSeen {
    /// When it was written, in nanoseconds since the Unix epoch.
    newest_ns: u64,
}

impl Record for CrashesSeen {
    const KEY: &'static str = "crashes";
}

/// Everything remembered, as the app uses it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Remembered {
    pub(crate) recent: Vec<RecentEntry>,
    pub(crate) window: Option<WindowSize>,
    pub(crate) pick_dir: Option<PathBuf>,
    pub(crate) devices: Vec<String>,
    /// Crash reports up to this time (Unix nanoseconds) were answered.
    pub(crate) crashes_seen: u64,
}

/// The data-store namespace the records live in.
#[derive(Debug, Clone)]
pub(crate) struct Memory {
    client: Arc<DataStoreClient>,
}

impl PartialEq for Memory {
    fn eq(&self, _other: &Self) -> bool {
        // One store per app.
        true
    }
}

impl Memory {
    /// # Errors
    /// The data-store plugin is not available.
    pub(crate) async fn open(runtime: &Arc<Runtime>) -> Result<Self, istmo::IstmoError> {
        let client =
            DataStoreClient::from_runtime_with(runtime, DataStoreConfig::new(NAMESPACE)).await?;
        Ok(Self {
            client: Arc::new(client),
        })
    }

    async fn load<R: Record>(&self) -> R {
        match self.client.get_bytes(R::KEY.to_owned()).await {
            Ok(Some(bytes)) => istmo::codec::decode_exact(&bytes).unwrap_or_else(|err| {
                log::warn!("forgetting {}: it no longer decodes ({err})", R::KEY);
                R::default()
            }),
            Ok(None) => R::default(),
            Err(err) => {
                log::warn!("cannot read {}: {err}", R::KEY);
                R::default()
            }
        }
    }

    async fn save<R: Record>(&self, record: &R) {
        let bytes = match istmo::codec::encode(record) {
            Ok(bytes) => bytes,
            Err(err) => {
                log::warn!("cannot encode {}: {err}", R::KEY);
                return;
            }
        };
        if let Err(err) = self.client.set_bytes(R::KEY.to_owned(), bytes).await {
            log::warn!("cannot save {}: {err}", R::KEY);
        }
    }

    pub(crate) async fn load_all(&self) -> Remembered {
        let recent: StoredRecent = self.load().await;
        let window: WindowSize = self.load().await;
        let places: Places = self.load().await;
        let devices: Devices = self.load().await;
        let crashes: CrashesSeen = self.load().await;
        Remembered {
            recent: recent.entries.into_iter().map(RecentEntry::from).collect(),
            window: (window.width > 0 && window.height > 0).then_some(window),
            pick_dir: places.pick_dir.map(PathBuf::from),
            devices: devices.ids,
            crashes_seen: crashes.newest_ns,
        }
    }

    pub(crate) async fn save_recent(&self, recent: &[RecentEntry]) {
        let record = StoredRecent {
            entries: recent.iter().map(StoredEntry::from).collect(),
        };
        self.save(&record).await;
    }

    pub(crate) async fn save_window(&self, size: WindowSize) {
        self.save(&size).await;
    }

    pub(crate) async fn save_pick_dir(&self, dir: &std::path::Path) {
        let record = Places {
            pick_dir: Some(dir.to_string_lossy().into_owned()),
        };
        self.save(&record).await;
    }

    pub(crate) async fn save_devices(&self, ids: Vec<String>) {
        self.save(&Devices { ids }).await;
    }

    pub(crate) async fn save_crashes_seen(&self, newest_ns: u64) {
        self.save(&CrashesSeen { newest_ns }).await;
    }
}

fn to_millis(at: SystemTime) -> u64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

fn from_millis(millis: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH
        .checked_add(Duration::from_millis(millis))
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

impl From<&RecentEntry> for StoredEntry {
    fn from(entry: &RecentEntry) -> Self {
        let kind = match &entry.kind {
            RecentKind::Received { files } => StoredKind::Received {
                files: files
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect(),
            },
            RecentKind::Sent => StoredKind::Sent,
            RecentKind::Text(text) => StoredKind::Text(text.clone()),
            RecentKind::Wifi { ssid } => StoredKind::Wifi { ssid: ssid.clone() },
            RecentKind::WifiSent { ssid } => StoredKind::WifiSent { ssid: ssid.clone() },
        };
        Self {
            title: entry.title.clone(),
            peer: entry.peer.clone(),
            size: entry.size,
            at: to_millis(entry.at),
            kind,
        }
    }
}

impl From<StoredEntry> for RecentEntry {
    fn from(stored: StoredEntry) -> Self {
        let kind = match stored.kind {
            StoredKind::Received { files } => RecentKind::Received {
                files: files.into_iter().map(PathBuf::from).collect(),
            },
            StoredKind::Sent => RecentKind::Sent,
            StoredKind::Text(text) => RecentKind::Text(text),
            StoredKind::Wifi { ssid } => RecentKind::Wifi { ssid },
            StoredKind::WifiSent { ssid } => RecentKind::WifiSent { ssid },
        };
        Self {
            id: crate::service::Service::new_transfer_id(),
            title: stored.title,
            peer: stored.peer,
            size: stored.size,
            kind,
            at: from_millis(stored.at),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_round_trips() {
        let entry = RecentEntry {
            id: crate::service::Service::new_transfer_id(),
            title: "IMG_2041.jpg and 4 more".to_owned(),
            peer: "Tablet".to_owned(),
            size: 24_300_000,
            kind: RecentKind::Received {
                files: vec![PathBuf::from("/tmp/IMG_2041.jpg")],
            },
            at: from_millis(1_790_000_000_000),
        };
        let record = StoredRecent {
            entries: vec![StoredEntry::from(&entry)],
        };
        let bytes = istmo::codec::encode(&record).expect("encode");
        let back: StoredRecent = istmo::codec::decode_exact(&bytes).expect("decode");
        let restored = RecentEntry::from(back.entries[0].clone());
        assert_eq!(restored.title, entry.title);
        assert_eq!(restored.kind, entry.kind);
        assert_eq!(restored.at, entry.at);
    }

    #[test]
    fn wifi_entries_round_trip_by_name() {
        let entry = RecentEntry {
            id: crate::service::Service::new_transfer_id(),
            title: "Casa 5G".to_owned(),
            peer: "Tablet".to_owned(),
            size: 0,
            kind: RecentKind::Wifi {
                ssid: "Casa 5G".to_owned(),
            },
            at: from_millis(1_790_000_000_000),
        };
        let bytes = istmo::codec::encode(&StoredEntry::from(&entry)).expect("encode");
        let back: StoredEntry = istmo::codec::decode_exact(&bytes).expect("decode");
        assert_eq!(RecentEntry::from(back).kind, entry.kind);
    }
}
