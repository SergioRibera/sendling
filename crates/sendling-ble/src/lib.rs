//! Quick Share Fast Initiation over Bluetooth LE.
//!
//! A device about to share broadcasts a [`FastInit`] beacon; receivers that
//! hear it wake up (Android shows "a device nearby is sharing") and start
//! advertising on Wi-Fi LAN, where the sender finds them.
//!
//! - [`FastInitScanner`]: hear beacons. Linux (BlueZ), Windows (WinRT) and
//!   macOS (CoreBluetooth).
//! - [`FastInitAdvertiser`]: broadcast one. Linux and Windows; macOS lets
//!   apps advertise only a name and service UUIDs, never service data, so
//!   it reports [`BleError::Unsupported`].
//!
//! Both need a tokio runtime and stop when dropped.

mod fast_init;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
#[path = "unsupported.rs"]
mod platform;

pub use fast_init::{
    FastInit, FastInitError, FastInitType, MODEL_ID, SERVICE_UUID, SERVICE_UUID16,
};

use tokio::sync::mpsc;

/// Beacons queued before the consumer reads them; older ones are dropped.
const SIGHTINGS_QUEUE: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum BleError {
    #[error("{0}")]
    Unsupported(&'static str),
    #[error("no Bluetooth adapter")]
    NoAdapter,
    #[error("the Bluetooth adapter is off")]
    PoweredOff,
    #[error("Bluetooth failed while {context}")]
    Platform {
        context: &'static str,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
}

impl BleError {
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "macos", windows)),
        expect(dead_code, reason = "no backend on this OS")
    )]
    pub(crate) fn platform<E: std::error::Error + Send + Sync + 'static>(
        context: &'static str,
    ) -> impl FnOnce(E) -> Self {
        move |source| Self::Platform {
            context,
            source: Box::new(source),
        }
    }
}

/// A Fast Initiation beacon heard nearby.
#[derive(Debug, Clone)]
pub struct Sighting {
    /// Platform identifier of the sender: a (rotating) MAC address, or an
    /// opaque id on macOS.
    pub address: String,
    pub rssi: Option<i16>,
    pub beacon: FastInit,
}

/// Listens for Fast Initiation beacons until dropped.
#[derive(Debug)]
pub struct FastInitScanner {
    sightings: mpsc::Receiver<Sighting>,
    _scan: platform::Scan,
}

impl FastInitScanner {
    /// Start scanning on the default adapter.
    ///
    /// # Errors
    /// No adapter, the adapter is off, or the platform refuses to scan.
    pub async fn start() -> Result<Self, BleError> {
        let (tx, sightings) = mpsc::channel(SIGHTINGS_QUEUE);
        let scan = platform::scan(tx).await?;
        Ok(Self {
            sightings,
            _scan: scan,
        })
    }

    /// The next beacon heard; `None` once the platform stopped scanning.
    pub async fn next(&mut self) -> Option<Sighting> {
        self.sightings.recv().await
    }
}

/// Broadcasts a Fast Initiation beacon until dropped.
#[derive(Debug)]
pub struct FastInitAdvertiser {
    _advertisement: platform::Advertisement,
}

impl FastInitAdvertiser {
    /// Broadcast `beacon` on the default adapter.
    ///
    /// # Errors
    /// No adapter, the adapter is off, the platform refuses, or it cannot
    /// advertise service data at all (macOS).
    pub async fn start(beacon: &FastInit) -> Result<Self, BleError> {
        let advertisement = platform::advertise(beacon.to_service_data()).await?;
        Ok(Self {
            _advertisement: advertisement,
        })
    }
}

/// Queue a sighting without blocking the platform callback; drops it when
/// the consumer is behind.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", windows)),
    expect(dead_code, reason = "no backend on this OS")
)]
fn deliver(tx: &mpsc::Sender<Sighting>, address: String, rssi: Option<i16>, data: &[u8]) {
    match FastInit::parse(data) {
        Ok(beacon) => {
            let _ = tx.try_send(Sighting {
                address,
                rssi,
                beacon,
            });
        }
        Err(err) => tracing::debug!(%address, "ignoring 0xFE2C service data: {err}"),
    }
}
