//! CoreBluetooth backend, through btleplug.
//!
//! `CBPeripheralManager` advertises only a local name and service UUIDs;
//! service data, which Fast Initiation is, cannot be broadcast by an app on
//! macOS. Scanning works.

use btleplug::api::{Central, CentralEvent, Manager as _, Peripheral as _, ScanFilter};
use btleplug::platform::{Adapter, Manager};
use futures_util::StreamExt;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::{BleError, SERVICE_UUID, Sighting, deliver};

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

pub(crate) async fn scan(tx: mpsc::Sender<Sighting>) -> Result<Scan, BleError> {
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
        .start_scan(ScanFilter {
            services: vec![SERVICE_UUID],
        })
        .await
        .map_err(BleError::platform("starting the scan"))?;

    let central = adapter.clone();
    let task = tokio::spawn(async move {
        let mut events = events;
        while let Some(event) = events.next().await {
            let CentralEvent::ServiceDataAdvertisement { id, service_data } = event else {
                continue;
            };
            let Some(data) = service_data.get(&SERVICE_UUID) else {
                continue;
            };
            let rssi = match central.peripheral(&id).await {
                Ok(peripheral) => peripheral
                    .properties()
                    .await
                    .ok()
                    .flatten()
                    .and_then(|p| p.rssi),
                Err(_) => None,
            };
            deliver(&tx, id.to_string(), rssi, data);
        }
    });
    Ok(Scan { task, adapter })
}

#[expect(clippy::unused_async, reason = "same signature as the other platforms")]
pub(crate) async fn advertise(_service_data: Vec<u8>) -> Result<Advertisement, BleError> {
    Err(BleError::Unsupported(
        "macOS does not let apps advertise BLE service data; Fast Initiation cannot be sent",
    ))
}
