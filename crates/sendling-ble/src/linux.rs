//! `BlueZ` backend, over D-Bus with bluer.

use std::collections::BTreeMap;

use bluer::adv::{
    Advertisement as BluezAdvertisement, AdvertisementHandle, SecondaryChannel, Type,
};
use bluer::{Adapter, AdapterEvent, Address, DiscoveryFilter, DiscoveryTransport, Session};
use futures_util::StreamExt;
use tokio::task::JoinHandle;

use crate::{BleError, Reporter, WATCHED, uuid16};

/// Service data larger than this needs extended advertising.
const LEGACY_SERVICE_DATA: usize = 31 - 4;

/// The discovery task; aborting it drops the session and stops discovery.
#[derive(Debug)]
pub(crate) struct Scan(JoinHandle<()>);

impl Drop for Scan {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// `BlueZ` withdraws the advertisement when the handle drops; the session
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

pub(crate) async fn scan(reporter: Reporter) -> Result<Scan, BleError> {
    let (session, adapter) = powered_adapter().await?;
    adapter
        // No UUID filter: BlueZ matches it against the advertised service
        // UUID list, and Android sends its UUIDs only inside service data.
        .set_discovery_filter(DiscoveryFilter {
            transport: DiscoveryTransport::Le,
            // Each advertisement matters, not only the first per device.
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
        // change, so fresh service data from a known sender is seen too.
        while let Some(event) = events.next().await {
            if reporter.is_closed() {
                break;
            }
            if let AdapterEvent::DeviceAdded(address) = event {
                report(&adapter, address, &reporter).await;
            }
        }
    });
    Ok(Scan(task))
}

async fn report(adapter: &Adapter, address: Address, reporter: &Reporter) {
    let Ok(device) = adapter.device(address) else {
        return;
    };
    // BlueZ also lists cached devices out of range; those have no RSSI.
    let Ok(Some(rssi)) = device.rssi().await else {
        return;
    };
    let Ok(Some(service_data)) = device.service_data().await else {
        return;
    };
    for uuid in WATCHED {
        if let Some(data) = service_data.get(&uuid) {
            reporter.service_data(address.to_string(), Some(rssi), uuid, data);
        }
    }
}

pub(crate) async fn advertise(uuid: u16, service_data: Vec<u8>) -> Result<Advertisement, BleError> {
    let (session, adapter) = powered_adapter().await?;
    let extended = service_data.len() > LEGACY_SERVICE_DATA;
    let handle = adapter
        .advertise(BluezAdvertisement {
            // Non-connectable: discovery and wake-up only.
            advertisement_type: Type::Broadcast,
            service_data: BTreeMap::from([(uuid16(uuid), service_data)]),
            // A secondary channel makes BlueZ use extended advertising.
            secondary_channel: extended.then_some(SecondaryChannel::OneM),
            ..BluezAdvertisement::default()
        })
        .await
        .map_err(BleError::platform("registering the advertisement"))?;
    Ok(Advertisement {
        _handle: handle,
        _session: session,
    })
}
