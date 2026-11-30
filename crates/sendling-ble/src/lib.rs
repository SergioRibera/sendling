//! Quick Share over Bluetooth LE: discovery and wake-up, never data.
//!
//! - [`FastInit`] (`0xFE2C`): what a device about to share broadcasts so
//!   receivers wake up (Android shows "a device nearby is sharing") and
//!   start advertising.
//! - [`NearbyAdvertisement`] (`0xFEF3`): how a Quick Share device announces
//!   its endpoint over BLE. The connection itself then goes over Wi-Fi LAN
//!   with the same endpoint id.
//!
//! [`BleScanner`] hears both on Linux (`BlueZ`), Windows (`WinRT`) and macOS
//! (`CoreBluetooth`). [`BleAdvertiser`] broadcasts either on Linux and
//! Windows; macOS lets apps advertise only a name and service UUIDs, never
//! service data, so it reports [`BleError::Unsupported`].
//!
//! Everything needs a tokio runtime and stops when dropped.

mod classic;
mod fast_init;
mod header;
mod nearby;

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

pub use classic::{
    BluetoothAddress, NEARBY_SHARING_RFCOMM_UUID, NEARBY_SHARING_SERVICE_NAME, Rfcomm, RfcommStream,
};
pub use fast_init::{
    FastInit, FastInitError, FastInitType, MODEL_ID, SERVICE_UUID, SERVICE_UUID16,
};
pub use header::AdvertisementHeader;
pub use nearby::{
    Form, NEARBY_SERVICE_UUID, NEARBY_SERVICE_UUID16, NearbyAdvertisement, NearbyAdvertisementError,
};

use tokio::sync::mpsc;
use uuid::Uuid;

/// Sightings queued before the consumer reads them; newer ones are dropped
/// while it is behind.
const SIGHTINGS_QUEUE: usize = 64;

/// Service data UUIDs the scanner reports.
const WATCHED: [Uuid; 2] = [uuid16(SERVICE_UUID16), uuid16(NEARBY_SERVICE_UUID16)];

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

/// What was heard.
#[derive(Debug, Clone)]
pub enum Heard {
    FastInit(FastInit),
    Endpoint(NearbyAdvertisement),
    /// A device that serves its advertisement over GATT: no endpoint
    /// here, only the services it offers.
    Header(AdvertisementHeader),
}

/// One advertisement heard nearby.
#[derive(Debug, Clone)]
pub struct Sighting {
    /// Platform identifier of the sender: a (rotating) MAC address, or an
    /// opaque id on macOS.
    pub address: String,
    pub rssi: Option<i16>,
    pub heard: Heard,
}

/// Listens for Quick Share BLE advertisements until dropped.
#[derive(Debug)]
pub struct BleScanner {
    sightings: mpsc::Receiver<Sighting>,
    _scan: platform::Scan,
}

impl BleScanner {
    /// Start scanning on the default adapter.
    ///
    /// # Errors
    /// No adapter, the adapter is off, or the platform refuses to scan.
    pub async fn start() -> Result<Self, BleError> {
        let (tx, sightings) = mpsc::channel(SIGHTINGS_QUEUE);
        let scan = platform::scan(Reporter(tx)).await?;
        Ok(Self {
            sightings,
            _scan: scan,
        })
    }

    /// The next advertisement heard; `None` once the platform stopped.
    pub async fn next(&mut self) -> Option<Sighting> {
        self.sightings.recv().await
    }
}

/// Broadcasts one advertisement until dropped.
#[derive(Debug)]
pub struct BleAdvertiser {
    _advertisement: platform::Advertisement,
}

impl BleAdvertiser {
    /// Broadcast a Fast Initiation beacon.
    ///
    /// # Errors
    /// No adapter, the adapter is off, the platform refuses, or it cannot
    /// advertise service data at all (macOS).
    pub async fn fast_init(beacon: &FastInit) -> Result<Self, BleError> {
        Self::start(SERVICE_UUID16, beacon.to_service_data()).await
    }

    /// Announce an endpoint. The regular form needs extended advertising
    /// (Bluetooth 5); the platform reports an error when it cannot.
    ///
    /// # Errors
    /// As [`BleAdvertiser::fast_init`], or the adapter has no extended
    /// advertising for the regular form.
    pub async fn endpoint(advertisement: &NearbyAdvertisement) -> Result<Self, BleError> {
        Self::start(NEARBY_SERVICE_UUID16, advertisement.to_service_data()).await
    }

    async fn start(uuid16: u16, service_data: Vec<u8>) -> Result<Self, BleError> {
        let advertisement = platform::advertise(uuid16, service_data).await?;
        Ok(Self {
            _advertisement: advertisement,
        })
    }
}

/// Turns raw service data from a backend into sightings, without blocking
/// the platform callback; drops them when the consumer is behind.
#[derive(Debug, Clone)]
pub(crate) struct Reporter(mpsc::Sender<Sighting>);

#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", windows)),
    expect(dead_code, reason = "no backend on this OS")
)]
impl Reporter {
    pub(crate) fn service_data(&self, address: String, rssi: Option<i16>, uuid: Uuid, data: &[u8]) {
        let heard = if uuid == SERVICE_UUID {
            FastInit::parse(data)
                .map(Heard::FastInit)
                .map_err(|e| e.to_string())
        } else if uuid == NEARBY_SERVICE_UUID {
            match NearbyAdvertisement::parse(data) {
                Ok(endpoint) => Ok(Heard::Endpoint(endpoint)),
                // Same medium version, another layout: the GATT header.
                Err(err @ NearbyAdvertisementError::UnsupportedMedium { medium: 2, .. }) => {
                    AdvertisementHeader::parse(data)
                        .map(Heard::Header)
                        .map_err(|_| err.to_string())
                }
                Err(err) => Err(err.to_string()),
            }
        } else {
            return;
        };
        match heard {
            Ok(heard) => {
                let _ = self.0.try_send(Sighting {
                    address,
                    rssi,
                    heard,
                });
            }
            Err(err) => {
                let bytes = data.iter().fold(String::new(), |mut out, byte| {
                    use std::fmt::Write as _;
                    let _ = write!(out, "{byte:02x}");
                    out
                });
                tracing::debug!(%address, %uuid, %bytes, "ignoring service data: {err}");
            }
        }
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.0.is_closed()
    }
}

/// The full 128-bit form of a 16-bit Bluetooth SIG UUID.
#[must_use]
pub(crate) const fn uuid16(short: u16) -> Uuid {
    Uuid::from_u128(0x0000_0000_0000_1000_8000_0080_5f9b_34fb | ((short as u128) << 96))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_uuids_expand() {
        assert_eq!(uuid16(SERVICE_UUID16), SERVICE_UUID);
        assert_eq!(uuid16(NEARBY_SERVICE_UUID16), NEARBY_SERVICE_UUID);
    }
}
