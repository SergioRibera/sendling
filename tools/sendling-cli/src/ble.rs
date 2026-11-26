//! Fast Initiation in the CLI: scanning, the "someone nearby is sharing"
//! notice while receiving, and the beacon while sending. Bluetooth is
//! optional everywhere: without it only the notice and the wake-up are lost.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use sendling_ble::{FastInit, FastInitAdvertiser, FastInitScanner, FastInitType, Sighting};
use tokio::task::JoinHandle;

use crate::CliError;

/// A sender repeats its beacon many times a second; report each one once in
/// this window.
const REPEAT_WINDOW: Duration = Duration::from_secs(30);

/// Print every beacon heard for `duration`.
pub(crate) async fn scan_for(duration: Duration) -> Result<(), CliError> {
    let mut scanner = FastInitScanner::start().await?;
    println!("Listening for Fast Initiation beacons for {duration:?}…");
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

/// Report senders nearby while receiving. Aborted on drop.
pub(crate) struct NearbyWatch(JoinHandle<()>);

impl Drop for NearbyWatch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) async fn watch_nearby() -> Option<NearbyWatch> {
    let mut scanner = match FastInitScanner::start().await {
        Ok(scanner) => scanner,
        Err(err) => {
            tracing::warn!("not listening for nearby senders over Bluetooth: {err}");
            return None;
        }
    };
    Some(NearbyWatch(tokio::spawn(async move {
        let mut seen = Seen::default();
        while let Some(sighting) = scanner.next().await {
            if sighting.beacon.kind == FastInitType::Notify && seen.is_new(&sighting) {
                println!(
                    "A device nearby wants to share (signal {} dBm)",
                    sighting
                        .rssi
                        .map_or_else(|| "?".to_owned(), |r| r.to_string())
                );
            }
        }
    })))
}

/// Broadcast a Notify beacon until the returned value is dropped.
pub(crate) async fn announce() -> Option<FastInitAdvertiser> {
    match FastInitAdvertiser::start(&FastInit::new(FastInitType::Notify)).await {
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
    let beacon = &sighting.beacon;
    println!(
        "{:<20} {:>5} dBm  {:?}  salt {:02x}  hash {}",
        sighting.address,
        sighting
            .rssi
            .map_or_else(|| "?".to_owned(), |r| r.to_string()),
        beacon.kind,
        beacon.salt,
        hex(&beacon.secret_id_hash),
    );
}

/// Beacons already reported, by sender identity (its salt and hash; the
/// address rotates).
#[derive(Default)]
struct Seen(HashMap<(u8, [u8; 8]), Instant>);

impl Seen {
    fn is_new(&mut self, sighting: &Sighting) -> bool {
        let key = (sighting.beacon.salt, sighting.beacon.secret_id_hash);
        let now = Instant::now();
        self.0
            .retain(|_, at| now.duration_since(*at) < REPEAT_WINDOW);
        self.0.insert(key, now).is_none()
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}
