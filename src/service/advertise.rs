//! Being found: the mDNS record, the BLE endpoint announcement, the TCP
//! listener and, while hidden, the "someone nearby is sharing" watch.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sendling_ble::{
    BleAdvertiser, BleScanner, BluetoothAddress, FastInitType, Heard, NearbyAdvertisement, Rfcomm,
};
use sendling_connections::mdns::Advertiser;
use sendling_connections::{
    EndpointId, LanListener, LocalEndpoint, Mediums, ServiceId, Transport, WifiLanServiceInfo,
    accept,
};
use sendling_share::{Advertisement, DeviceType};

use super::{Controls, Event, Events, Radio, TransferId, Visibility, transfer};

/// A beacon repeats many times a second; report a sender once per window.
const NEARBY_REPEAT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub(super) struct Config {
    pub(super) endpoint: EndpointId,
    pub(super) name: String,
    pub(super) visibility: Visibility,
    pub(super) port: u16,
    pub(super) notify_nearby: bool,
}

/// Aborts its task when dropped.
#[derive(Debug)]
pub(super) struct Background(pub(super) tokio::task::JoinHandle<()>);

impl Drop for Background {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Everything that keeps this computer visible; dropping it stops all of
/// it (the mDNS goodbye included).
pub(super) struct Advertising {
    _listener: Option<Background>,
    _bluetooth: Option<Background>,
    _mdns: Option<Advertiser>,
    _ble: Option<BleAdvertiser>,
    _nearby: Option<Background>,
}

impl Advertising {
    pub(super) async fn start(
        config: Config,
        events: &Events,
        controls: &Controls,
        rfcomm: Option<Arc<Rfcomm>>,
    ) -> Self {
        if !config.visibility.is_visible() {
            let nearby = if config.notify_nearby {
                watch_nearby(events).await
            } else {
                None
            };
            events.emit(Event::Network(Ok(0)));
            return Self {
                _listener: None,
                _bluetooth: None,
                _mdns: None,
                _ble: None,
                _nearby: nearby,
            };
        }

        let local = match local_endpoint(config.endpoint, &config.name) {
            Ok(local) => local,
            Err(err) => {
                events.emit(Event::Network(Err(err)));
                return Self::stopped();
            }
        };
        let listener = match LanListener::bind(config.port) {
            Ok(listener) => listener,
            Err(err) => {
                events.emit(Event::Network(Err(format!(
                    "Cannot listen on port {}: {err}",
                    config.port
                ))));
                return Self::stopped();
            }
        };
        let port = listener.port();
        let mdns = WifiLanServiceInfo::new(ServiceId::NEARBY_SHARING, local.id, local.info.clone())
            .map_err(|err| err.to_string())
            .and_then(|info| {
                Advertiser::start(ServiceId::NEARBY_SHARING, &info, port)
                    .map_err(|err| err.to_string())
            });
        let mdns = match mdns {
            Ok(mdns) => {
                events.emit(Event::Network(Ok(port)));
                Some(mdns)
            }
            Err(err) => {
                events.emit(Event::Network(Err(err)));
                None
            }
        };
        let ble = announce_endpoint(
            local.id,
            &local.info,
            rfcomm.as_ref().map(|rfcomm| rfcomm.address()),
            events,
        )
        .await;
        let listener = Background(tokio::spawn(accept_loop(
            listener,
            events.clone(),
            controls.clone(),
        )));
        let bluetooth = rfcomm.map(|rfcomm| {
            Background(tokio::spawn(bluetooth_accept_loop(
                rfcomm,
                local.id,
                events.clone(),
                controls.clone(),
            )))
        });
        Self {
            _listener: Some(listener),
            _bluetooth: bluetooth,
            _mdns: mdns,
            _ble: ble,
            _nearby: None,
        }
    }

    const fn stopped() -> Self {
        Self {
            _listener: None,
            _bluetooth: None,
            _mdns: None,
            _ble: None,
            _nearby: None,
        }
    }
}

pub(super) fn local_endpoint(id: EndpointId, name: &str) -> Result<LocalEndpoint, String> {
    let info = Advertisement::visible(name, DeviceType::Laptop)
        .map_err(|err| format!("Invalid device name: {err}"))?
        .to_endpoint_info();
    Ok(LocalEndpoint {
        id,
        name: name.to_owned(),
        info,
        mediums: Mediums::WIFI_LAN,
    })
}

async fn accept_loop(listener: LanListener, events: Events, controls: Controls) {
    loop {
        match listener.accept().await {
            Ok((socket, peer)) => {
                // Addresses, names and SSIDs only at debug: info and up can end
                // up in a crash report.
                tracing::info!("incoming connection");
                tracing::debug!(%peer, "incoming connection from");
                tokio::spawn(incoming(socket, None, events.clone(), controls.clone()));
            }
            Err(err) => {
                tracing::warn!("accepting a connection failed: {err}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

/// Phones that reach this computer over Bluetooth Classic, with no shared
/// network.
async fn bluetooth_accept_loop(
    rfcomm: Arc<Rfcomm>,
    local: EndpointId,
    events: Events,
    controls: Controls,
) {
    while let Some((stream, peer)) = rfcomm.accept().await {
        tracing::info!("incoming Bluetooth connection");
        tracing::debug!(?peer, "incoming Bluetooth connection from");
        tokio::spawn(incoming(
            stream,
            Some(local),
            events.clone(),
            controls.clone(),
        ));
    }
}

/// A connection to answer. `bluetooth` is this side's endpoint id when it
/// came over Bluetooth: large shares then move to the sender's hotspot.
async fn incoming(
    transport: impl Transport,
    bluetooth: Option<EndpointId>,
    events: Events,
    controls: Controls,
) {
    let id = TransferId::next();
    let pending = match accept(transport).await {
        Ok(pending) => pending,
        Err(err @ sendling_connections::ConnectionError::ClosedWithoutRequest) => {
            tracing::debug!("{err}");
            return;
        }
        Err(err) => {
            tracing::warn!("connection handshake failed: {err}");
            return;
        }
    };
    let pending = match bluetooth {
        Some(local) => pending.upgrade_with(local, Arc::new(sendling_wifi::JoinOffers)),
        None => pending,
    };
    let control = controls.register(id);
    transfer::Incoming {
        id,
        pending,
        prefer_hotspot: bluetooth.is_some(),
    }
    .run(&events, control)
    .await;
    controls.remove(id);
}

/// The full advertisement with the name when the adapter has extended
/// advertising, else the short form without it.
async fn announce_endpoint(
    id: EndpointId,
    info: &[u8],
    bluetooth: Option<BluetoothAddress>,
    events: &Events,
) -> Option<BleAdvertiser> {
    let hash = ServiceId::NEARBY_SHARING.hash();
    if let Ok(mut regular) = NearbyAdvertisement::regular(hash, *id.as_bytes(), info.to_vec()) {
        // With the address, phones can connect over Bluetooth Classic.
        if let Some(mac) = bluetooth {
            regular = regular.with_bluetooth_mac(mac);
        }
        match BleAdvertiser::endpoint(&regular).await {
            Ok(advertiser) => {
                events.emit(Event::Bluetooth(Radio::On));
                return Some(advertiser);
            }
            Err(err) => tracing::debug!("no extended advertising ({err}); using the short form"),
        }
    }
    let hidden = Advertisement::parse(info).map_or_else(
        |_| info.to_vec(),
        |ad| Advertisement { name: None, ..ad }.to_endpoint_info(),
    );
    match BleAdvertiser::endpoint(&NearbyAdvertisement::fast(*id.as_bytes(), &hidden)).await {
        Ok(advertiser) => {
            events.emit(Event::Bluetooth(Radio::On));
            Some(advertiser)
        }
        Err(err) => {
            tracing::warn!("not announcing this endpoint over Bluetooth: {err}");
            events.emit(Event::Bluetooth(radio_from(&err)));
            None
        }
    }
}

pub(super) fn radio_from(err: &sendling_ble::BleError) -> Radio {
    match err {
        sendling_ble::BleError::PoweredOff => Radio::Off,
        other => Radio::Unavailable(other.to_string()),
    }
}

async fn watch_nearby(events: &Events) -> Option<Background> {
    let mut scanner = match BleScanner::start().await {
        Ok(scanner) => scanner,
        Err(err) => {
            tracing::warn!("not listening for nearby senders over Bluetooth: {err}");
            events.emit(Event::Bluetooth(radio_from(&err)));
            return None;
        }
    };
    events.emit(Event::Bluetooth(Radio::On));
    let events = events.clone();
    Some(Background(tokio::spawn(async move {
        let mut seen: HashMap<Vec<u8>, Instant> = HashMap::new();
        while let Some(sighting) = scanner.next().await {
            let Heard::FastInit(beacon) = &sighting.heard else {
                continue;
            };
            if beacon.kind != FastInitType::Notify {
                continue;
            }
            let key = [&[beacon.salt][..], &beacon.secret_id_hash].concat();
            let now = Instant::now();
            seen.retain(|_, at| now.duration_since(*at) < NEARBY_REPEAT);
            if seen.insert(key, now).is_none() {
                events.emit(Event::NearbySharing);
            }
        }
    })))
}
