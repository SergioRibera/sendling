//! Bluetooth in the CLI: scanning, the "someone nearby is sharing" notice
//! and the endpoint announcement while receiving, the Fast Initiation
//! wake-up while sending. Bluetooth is optional everywhere: without it only
//! these extras are lost.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use sendling_ble::{
    BleAdvertiser, BleScanner, BluetoothAddress, FastInit, FastInitType, Heard,
    NearbyAdvertisement, Sighting,
};
use sendling_connections::{EndpointId, ServiceId};
use sendling_share::Advertisement;
use tokio::task::JoinHandle;

use crate::CliError;

/// A device repeats its advertisement many times a second; report each one
/// once in this window.
const REPEAT_WINDOW: Duration = Duration::from_secs(30);

/// Print every Quick Share advertisement heard for `duration`.
pub(crate) async fn scan_for(duration: Duration) -> Result<(), CliError> {
    let mut scanner = BleScanner::start().await?;
    println!("Listening over Bluetooth for {duration:?}…");
    let mut seen = Seen::default();
    let listen = async {
        while let Some(sighting) = scanner.next().await {
            if seen.is_new(&sighting) {
                print_sighting(&sighting);
            }
        }
    };
    let _ = tokio::time::timeout(duration, listen).await;
    Ok(())
}

/// Aborts its task on drop.
pub(crate) struct Background(JoinHandle<()>);

impl Drop for Background {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Report senders opening their share sheet nearby, while receiving.
pub(crate) async fn watch_nearby() -> Option<Background> {
    let mut scanner = match BleScanner::start().await {
        Ok(scanner) => scanner,
        Err(err) => {
            tracing::warn!("not listening for nearby senders over Bluetooth: {err}");
            return None;
        }
    };
    Some(Background(tokio::spawn(async move {
        let mut seen = Seen::default();
        while let Some(sighting) = scanner.next().await {
            if let Heard::FastInit(beacon) = &sighting.heard
                && beacon.kind == FastInitType::Notify
                && seen.is_new(&sighting)
            {
                println!(
                    "A device nearby wants to share (signal {} dBm)",
                    rssi(&sighting)
                );
            }
        }
    })))
}

/// Announce this endpoint over BLE next to its mDNS record:
/// the full advertisement with the name when the adapter
/// has extended advertising, else the short form without it.
pub(crate) async fn announce_endpoint(
    id: EndpointId,
    info: &[u8],
    bluetooth: Option<BluetoothAddress>,
) -> Option<BleAdvertiser> {
    let hash = ServiceId::NEARBY_SHARING.hash();
    if let Ok(mut regular) = NearbyAdvertisement::regular(hash, *id.as_bytes(), info.to_vec()) {
        // With the address, phones can connect over Bluetooth Classic.
        if let Some(mac) = bluetooth {
            regular = regular.with_bluetooth_mac(mac);
        }
        match BleAdvertiser::endpoint(&regular).await {
            Ok(advertiser) => {
                tracing::info!("announcing this endpoint over Bluetooth");
                return Some(advertiser);
            }
            Err(err) => tracing::debug!("no extended advertising ({err}); using the short form"),
        }
    }
    // The short form has no room for the name: send the hidden variant.
    let hidden = Advertisement::parse(info).map_or_else(
        |_| info.to_vec(),
        |ad| Advertisement { name: None, ..ad }.to_endpoint_info(),
    );
    match BleAdvertiser::endpoint(&NearbyAdvertisement::fast(*id.as_bytes(), &hidden)).await {
        Ok(advertiser) => {
            tracing::info!("announcing this endpoint over Bluetooth (short form)");
            Some(advertiser)
        }
        Err(err) => {
            tracing::warn!("not announcing this endpoint over Bluetooth: {err}");
            None
        }
    }
}

/// Broadcast a Notify beacon until the returned value is dropped.
pub(crate) async fn announce_sharing() -> Option<BleAdvertiser> {
    match BleAdvertiser::fast_init(&FastInit::new(FastInitType::Notify)).await {
        Ok(advertiser) => {
            tracing::info!("waking nearby receivers over Bluetooth");
            Some(advertiser)
        }
        Err(err) => {
            tracing::warn!("not waking nearby receivers over Bluetooth: {err}");
            None
        }
    }
}

fn print_sighting(sighting: &Sighting) {
    match &sighting.heard {
        Heard::FastInit(beacon) => println!(
            "{:<20} {:>5} dBm  sharing ({:?})  salt {:02x}  hash {}",
            sighting.address,
            rssi(sighting),
            beacon.kind,
            beacon.salt,
            hex(&beacon.secret_id_hash),
        ),
        Heard::Endpoint(endpoint) => {
            let ad = Advertisement::parse(&endpoint.endpoint_info).ok();
            println!(
                "{:<20} {:>5} dBm  endpoint {}  {:?} form  {:<24} {:?}{}",
                sighting.address,
                rssi(sighting),
                String::from_utf8_lossy(&endpoint.endpoint_id),
                endpoint.form,
                ad.as_ref()
                    .and_then(|a| a.name.clone())
                    .unwrap_or_else(|| "(hidden)".into()),
                ad.map(|a| a.device_type),
                endpoint.bluetooth_mac.map_or_else(String::new, |mac| {
                    format!("  Bluetooth {}", mac.map(|b| format!("{b:02X}")).join(":"))
                }),
            );
        }
        Heard::Header(header) => println!(
            "{:<20} {:>5} dBm  GATT advertisement  hash {}  {}",
            sighting.address,
            rssi(sighting),
            hex(&header.advertisement_hash),
            if header.may_offer(ServiceId::NEARBY_SHARING.as_str()) {
                "Quick Share"
            } else {
                "other services"
            },
        ),
    }
}

fn rssi(sighting: &Sighting) -> String {
    sighting
        .rssi
        .map_or_else(|| "?".to_owned(), |r| r.to_string())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// Advertisements already reported, by what identifies the sender (the
/// address rotates).
#[derive(Default)]
struct Seen(HashMap<Vec<u8>, Instant>);

impl Seen {
    fn is_new(&mut self, sighting: &Sighting) -> bool {
        let key = match &sighting.heard {
            Heard::FastInit(beacon) => [&[beacon.salt][..], &beacon.secret_id_hash].concat(),
            Heard::Endpoint(endpoint) => endpoint.endpoint_id.to_vec(),
            Heard::Header(header) => header.advertisement_hash.to_vec(),
        };
        let now = Instant::now();
        self.0
            .retain(|_, at| now.duration_since(*at) < REPEAT_WINDOW);
        self.0.insert(key, now).is_none()
    }
}
