//! Looking for devices: mDNS on the LAN, plus Bluetooth to list phones that
//! are waking up and to wake them (Fast Initiation).

use std::collections::HashMap;

use sendling_ble::{BleAdvertiser, BleScanner, FastInit, FastInitType, Heard};
use sendling_connections::mdns::{Discovery, DiscoveryEvent};
use sendling_connections::{EndpointId, ServiceId};
use sendling_share::{Advertisement, DeviceType};

use super::advertise::{Background, radio_from};
use super::{Device, Event, Events, Radio};

/// Runs until dropped.
pub(super) struct Discovering {
    _mdns: Option<Background>,
    _ble: Option<Background>,
    _wake: Option<BleAdvertiser>,
}

impl Discovering {
    /// `own` is this computer's endpoint: it advertises on the same LAN
    /// and over the same radio, and is never listed.
    pub(super) async fn start(wake: bool, own: EndpointId, events: &Events) -> Self {
        let mdns = match Discovery::start(ServiceId::NEARBY_SHARING) {
            Ok(discovery) => Some(Background(tokio::spawn(browse(
                discovery,
                own,
                events.clone(),
            )))),
            Err(err) => {
                events.emit(Event::Network(Err(format!(
                    "Cannot look for devices: {err}"
                ))));
                None
            }
        };
        let ble = match BleScanner::start().await {
            Ok(scanner) => {
                events.emit(Event::Bluetooth(Radio::On));
                Some(Background(tokio::spawn(listen(
                    scanner,
                    own,
                    events.clone(),
                ))))
            }
            Err(err) => {
                events.emit(Event::Bluetooth(radio_from(&err)));
                None
            }
        };
        let wake = if wake && ble.is_some() {
            BleAdvertiser::fast_init(&FastInit::new(FastInitType::Notify))
                .await
                .inspect_err(|err| tracing::warn!("not waking nearby receivers: {err}"))
                .ok()
        } else {
            None
        };
        Self {
            _mdns: mdns,
            _ble: ble,
            _wake: wake,
        }
    }
}

async fn browse(mut discovery: Discovery, own: EndpointId, events: Events) {
    // A record resolves again per interface and address family: merge the
    // addresses and report the device again with all of them.
    let mut known: HashMap<String, Device> = HashMap::new();
    let mut by_fullname: HashMap<String, String> = HashMap::new();
    while let Some(event) = discovery.next().await {
        match event {
            DiscoveryEvent::Found(found) => {
                if found.info.endpoint_id == own {
                    continue;
                }
                let ad = Advertisement::parse(&found.info.endpoint_info).ok();
                let Some(name) = ad.as_ref().and_then(|ad| ad.name.clone()) else {
                    // Hidden devices carry no name and only accept contacts.
                    continue;
                };
                let id = found.info.endpoint_id.to_string();
                by_fullname.insert(found.fullname.clone(), id.clone());
                let device = known.entry(id.clone()).or_insert_with(|| Device {
                    id,
                    name,
                    kind: ad.map_or(DeviceType::Unknown, |ad| ad.device_type),
                    addresses: Vec::new(),
                    bluetooth: None,
                });
                let before = device.addresses.len();
                for address in found.addresses {
                    if !device.addresses.contains(&address) {
                        device.addresses.push(address);
                    }
                }
                // Quick Share dials IPv4; keep it first.
                device.addresses.sort_by_key(std::net::SocketAddr::is_ipv6);
                if before == 0 || device.addresses.len() != before {
                    events.emit(Event::DeviceFound(device.clone()));
                }
            }
            DiscoveryEvent::Lost { fullname } => {
                if let Some(id) = by_fullname.remove(&fullname) {
                    known.remove(&id);
                    events.emit(Event::DeviceLost(id));
                }
            }
        }
    }
}

/// Endpoints heard over Bluetooth before they show up on the LAN.
async fn listen(mut scanner: BleScanner, own: EndpointId, events: Events) {
    let mut reported = std::collections::HashSet::new();
    while let Some(sighting) = scanner.next().await {
        let Heard::Endpoint(endpoint) = sighting.heard else {
            continue;
        };
        if endpoint.endpoint_id == *own.as_bytes() {
            continue;
        }
        let id = String::from_utf8_lossy(&endpoint.endpoint_id).into_owned();
        if !reported.insert(id.clone()) {
            continue;
        }
        let ad = Advertisement::parse(&endpoint.endpoint_info).ok();
        let Some(name) = ad.as_ref().and_then(|ad| ad.name.clone()) else {
            continue;
        };
        events.emit(Event::DeviceFound(Device {
            id,
            name,
            kind: ad.map_or(DeviceType::Unknown, |ad| ad.device_type),
            addresses: Vec::new(),
            bluetooth: endpoint.bluetooth_mac,
        }));
    }
}
