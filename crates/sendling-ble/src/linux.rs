//! BlueZ backend, over D-Bus with bluer.

use std::collections::BTreeMap;

use bluer::adv::{Advertisement as BluezAdvertisement, AdvertisementHandle, Type};
use bluer::{Adapter, AdapterEvent, Address, DiscoveryFilter, DiscoveryTransport, Session};
use futures_util::StreamExt;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::{BleError, SERVICE_UUID, Sighting, deliver};

/// The discovery task; aborting it drops the session and stops discovery.
#[derive(Debug)]
pub(crate) struct Scan(JoinHandle<()>);

impl Drop for Scan {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// BlueZ withdraws the advertisement when the handle drops; the session
/// must outlive it.
#[derive(Debug)]
pub(crate) struct Advertisement {
    _handle: AdvertisementHandle,
    _session: Session,
}

async fn powered_adapter() -> Result<(Session, Adapter), BleError> {
    let session = Session::new()
        .await
        .map_err(BleError::platform("connecting to BlueZ"))?;
    let adapter = session
        .default_adapter()
        .await
        .map_err(|_| BleError::NoAdapter)?;
    let powered = adapter
        .is_powered()
        .await
        .map_err(BleError::platform("reading the adapter state"))?;
    if !powered {
        return Err(BleError::PoweredOff);
    }
    Ok((session, adapter))
}

pub(crate) async fn scan(tx: mpsc::Sender<Sighting>) -> Result<Scan, BleError> {
    let (session, adapter) = powered_adapter().await?;
    adapter
        // No UUID filter: BlueZ matches it against the advertised service
        // UUID list, and Android sends 0xFE2C only inside service data.
        .set_discovery_filter(DiscoveryFilter {
            transport: DiscoveryTransport::Le,
            // Each beacon matters, not only the first one per device.
            duplicate_data: true,
            ..DiscoveryFilter::default()
        })
        .await
        .map_err(BleError::platform("setting the discovery filter"))?;
    let events = adapter
        .discover_devices_with_changes()
        .await
        .map_err(BleError::platform("starting discovery"))?;

    let task = tokio::spawn(async move {
        let _session = session;
        let mut events = std::pin::pin!(events);
        // `DeviceAdded` fires for new devices and again on every property
        // change, so a fresh beacon from a known sender is seen too.
        while let Some(event) = events.next().await {
            if let AdapterEvent::DeviceAdded(address) = event {
                report(&adapter, address, &tx).await;
            }
        }
    });
    Ok(Scan(task))
}

async fn report(adapter: &Adapter, address: Address, tx: &mpsc::Sender<Sighting>) {
    let Ok(device) = adapter.device(address) else {
        return;
    };
    let rssi = device.rssi().await;
    let service_data = device.service_data().await;
    tracing::trace!(%address, ?rssi, ?service_data, "device event");
    // BlueZ also lists cached devices out of range; those have no RSSI.
    let Ok(Some(rssi)) = rssi else {
        return;
    };
    let Ok(Some(service_data)) = service_data else {
        return;
    };
    if let Some(data) = service_data.get(&SERVICE_UUID) {
        deliver(tx, address.to_string(), Some(rssi), data);
    }
}

pub(crate) async fn advertise(service_data: Vec<u8>) -> Result<Advertisement, BleError> {
    let (session, adapter) = powered_adapter().await?;
    let handle = adapter
        .advertise(BluezAdvertisement {
            // Non-connectable: the beacon only wakes receivers up.
            advertisement_type: Type::Broadcast,
            service_data: BTreeMap::from([(SERVICE_UUID, service_data)]),
            ..BluezAdvertisement::default()
        })
        .await
        .map_err(BleError::platform("registering the advertisement"))?;
    Ok(Advertisement {
        _handle: handle,
        _session: session,
    })
}
