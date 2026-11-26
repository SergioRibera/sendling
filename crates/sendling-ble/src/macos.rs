//! `CoreBluetooth` backend, through btleplug.
//!
//! `CBPeripheralManager` advertises only a local name and service UUIDs;
//! service data, which Fast Initiation is, cannot be broadcast by an app on
//! macOS. Scanning works.

use btleplug::api::{Central, CentralEvent, Manager as _, Peripheral as _, ScanFilter};
use btleplug::platform::{Adapter, Manager};
use futures_util::StreamExt;
use tokio::task::JoinHandle;

use crate::{BleError, Reporter, WATCHED};

/// The scanning task; aborting it stops the scan with the adapter.
#[derive(Debug)]
pub(crate) struct Scan {
    task: JoinHandle<()>,
    adapter: Adapter,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.task.abort();
        let adapter = self.adapter.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = adapter.stop_scan().await;
            });
        }
    }
}

#[derive(Debug)]
pub(crate) struct Advertisement;

pub(crate) async fn scan(reporter: Reporter) -> Result<Scan, BleError> {
    let manager = Manager::new()
        .await
        .map_err(BleError::platform("opening CoreBluetooth"))?;
    let adapter = manager
        .adapters()
        .await
        .map_err(BleError::platform("listing adapters"))?
        .into_iter()
        .next()
        .ok_or(BleError::NoAdapter)?;
    let events = adapter
        .events()
        .await
        .map_err(BleError::platform("subscribing to advertisements"))?;
    adapter
        // Unfiltered: CoreBluetooth filters on advertised service UUIDs,
        // and Android sends its UUIDs only inside service data.
        .start_scan(ScanFilter::default())
        .await
        .map_err(BleError::platform("starting the scan"))?;

    let central = adapter.clone();
    let task = tokio::spawn(async move {
        let mut events = events;
        while let Some(event) = events.next().await {
            if reporter.is_closed() {
                break;
            }
            let CentralEvent::ServiceDataAdvertisement { id, service_data } = event else {
                continue;
            };
            if !WATCHED.iter().any(|uuid| service_data.contains_key(uuid)) {
                continue;
            }
            let rssi = match central.peripheral(&id).await {
                Ok(peripheral) => peripheral
                    .properties()
                    .await
                    .ok()
                    .flatten()
                    .and_then(|p| p.rssi),
                Err(_) => None,
            };
            for uuid in WATCHED {
                if let Some(data) = service_data.get(&uuid) {
                    reporter.service_data(id.to_string(), rssi, uuid, data);
                }
            }
        }
    });
    Ok(Scan { task, adapter })
}

#[expect(clippy::unused_async, reason = "same signature as the other platforms")]
pub(crate) async fn advertise(
    _uuid: u16,
    _service_data: Vec<u8>,
) -> Result<Advertisement, BleError> {
    Err(BleError::Unsupported(
        "macOS does not let apps advertise BLE service data",
    ))
}
