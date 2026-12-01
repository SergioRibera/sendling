//! Bandwidth upgrade: moving a live connection to a faster medium.
//!
//! A connection over Bluetooth is too slow for files. The side that hosts
//! a faster medium (the *initiator*: a phone's Wi-Fi hotspot, or its LAN
//! address) offers it with `UPGRADE_PATH_AVAILABLE`; the other side (the
//! *responder*, this crate) gets onto that network through an
//! [`Upgrader`], dials the offered address and introduces itself there.
//! Then both sides drain the old channel:
//!
//! ```text
//! responder                                 initiator
//!   new: CLIENT_INTRODUCTION (clear) ───────►
//!   new: ◄──────────────── CLIENT_INTRODUCTION_ACK (clear)
//!   old: LAST_WRITE_TO_PRIOR_CHANNEL ◄──────► LAST_WRITE_TO_PRIOR_CHANNEL
//!   old: SAFE_TO_CLOSE_PRIOR_CHANNEL ◄──────► SAFE_TO_CLOSE_PRIOR_CHANNEL
//!   old: DISCONNECTION (clear), closed
//!   new: everything else, encrypted as before
//! ```
//!
//! The D2D keys and both sequence counters carry over unchanged: the new
//! socket continues the same encrypted stream.

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use sendling_proto::connections::bandwidth_upgrade_negotiation_frame::{
    EventType, UpgradePathInfo, upgrade_path_info::Medium,
};
use sendling_proto::connections::v1_frame::FrameType;
use tokio::net::TcpStream;

use crate::frame_io::{FrameReader, FrameWriter, frame_type, v1};
use crate::transport::{self, BoxedReader, BoxedWriter};
use crate::{EndpointId, frames};

/// Dial rounds over the offered addresses, as Nearby does.
const DIAL_ROUNDS: u32 = 3;
const DIAL_PAUSE: Duration = Duration::from_secs(2);
const DIAL_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the initiator has to acknowledge the introduction.
const INTRODUCTION_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the peer has to join an offered medium and dial it.
const HOST_TIMEOUT: Duration = Duration::from_secs(30);

/// Mediums this side can move a connection to, announced in
/// `ConnectionRequest`. The initiator picks the first it can host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per medium, as the wire lists them"
)]
pub struct Mediums {
    /// Same LAN as the peer: it outranks every other medium, so list it
    /// only when this side is on a LAN.
    pub wifi_lan: bool,
    /// Can join a Wi-Fi hotspot the peer hosts.
    pub wifi_hotspot_client: bool,
    /// The connection may run over Bluetooth Classic.
    pub bluetooth: bool,
    pub supports_5_ghz: bool,
}

impl Mediums {
    /// A connection over Wi-Fi LAN, as before upgrades existed.
    pub const WIFI_LAN: Self = Self {
        wifi_lan: true,
        wifi_hotspot_client: false,
        bluetooth: false,
        supports_5_ghz: false,
    };
}

/// A faster medium the peer offers.
#[derive(Clone, PartialEq, Eq)]
pub enum UpgradeOffer {
    /// Join the peer's soft AP, then dial one of `candidates`.
    WifiHotspot {
        ssid: String,
        password: String,
        /// MHz, when the peer knows it.
        frequency: Option<i32>,
        candidates: Vec<SocketAddr>,
    },
    /// Already on the peer's LAN: dial one of `candidates`.
    WifiLan { candidates: Vec<SocketAddr> },
}

/// The hotspot password stays out of logs.
impl std::fmt::Debug for UpgradeOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WifiHotspot {
                ssid,
                frequency,
                candidates,
                ..
            } => f
                .debug_struct("WifiHotspot")
                .field("ssid", ssid)
                .field("frequency", frequency)
                .field("candidates", candidates)
                .finish_non_exhaustive(),
            Self::WifiLan { candidates } => f
                .debug_struct("WifiLan")
                .field("candidates", candidates)
                .finish(),
        }
    }
}

impl UpgradeOffer {
    /// The offer in `path`, if it is one this crate can take.
    #[must_use]
    pub(crate) fn from_path(path: &UpgradePathInfo) -> Option<Self> {
        match path.medium.and_then(|m| Medium::try_from(m).ok())? {
            Medium::WifiHotspot => {
                let credentials = path.wifi_hotspot_credentials.as_ref()?;
                let port = port(credentials.port)?;
                let mut candidates = addresses(&credentials.address_candidates);
                // The gateway is the fallback when no candidate is given.
                if let Some(gateway) = credentials
                    .gateway
                    .as_deref()
                    .and_then(|gateway| gateway.parse::<Ipv4Addr>().ok())
                    .filter(|gateway| !gateway.is_unspecified())
                {
                    candidates.push(SocketAddr::new(gateway.into(), port));
                }
                Some(Self::WifiHotspot {
                    ssid: credentials.ssid.clone()?,
                    password: credentials.password.clone()?,
                    frequency: credentials.frequency.filter(|f| *f > 0),
                    candidates: dedup(candidates),
                })
            }
            Medium::WifiLan => {
                let socket = path.wifi_lan_socket.as_ref()?;
                let mut candidates = addresses(&socket.address_candidates);
                if let (Some(ip), Some(port)) = (
                    socket.ip_address.as_deref().and_then(ip),
                    port(socket.wifi_port),
                ) {
                    candidates.push(SocketAddr::new(ip, port));
                }
                Some(Self::WifiLan {
                    candidates: dedup(candidates),
                })
            }
            _ => None,
        }
    }

    const fn candidates(&self) -> &Vec<SocketAddr> {
        match self {
            Self::WifiHotspot { candidates, .. } | Self::WifiLan { candidates } => candidates,
        }
    }
}

/// Why an upgrade did not happen; the connection stays where it was.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct UpgradeError(pub String);

/// Whatever keeps this device on an upgraded medium (a temporary Wi-Fi
/// join): the connection holds it until it closes, then drops it.
pub type Membership = Box<dyn std::any::Any + Send>;

/// A new channel, introduced and ready to take over.
pub(crate) struct NewChannel {
    pub(crate) reader: BoxedReader,
    pub(crate) writer: BoxedWriter,
    pub(crate) membership: Option<Membership>,
    /// The new channel keeps the D2D encryption; `false` when the offer
    /// disables it (Android always does on its hotspot: the link is
    /// already WPA2).
    pub(crate) encrypted: bool,
}

/// Gets this device onto the network an [`UpgradeOffer`] names (joins the
/// hotspot); the connection dials the peer itself.
pub trait Upgrader: Send + Sync + 'static {
    /// # Errors
    /// The network cannot be joined; the peer is told and keeps the
    /// current medium.
    fn join<'a>(
        &'a self,
        offer: &'a UpgradeOffer,
    ) -> Pin<Box<dyn Future<Output = Result<Membership, UpgradeError>> + Send + 'a>>;
}

/// What the responder needs: who it is and how to get onto a network.
#[derive(Clone)]
pub(crate) struct Responder {
    pub(crate) local: EndpointId,
    pub(crate) upgrader: Arc<dyn Upgrader>,
}

impl std::fmt::Debug for Responder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Responder")
            .field("local", &self.local)
            .finish_non_exhaustive()
    }
}

impl Responder {
    /// Take the offer in `path` up to the point where the new channel is
    /// introduced: join, dial, `CLIENT_INTRODUCTION`, its ack.
    pub(crate) async fn join(&self, path: &UpgradePathInfo) -> Result<NewChannel, UpgradeError> {
        let offer = UpgradeOffer::from_path(path)
            .ok_or_else(|| UpgradeError("an upgrade to a medium this side cannot use".into()))?;
        tracing::info!(?offer, "upgrading the connection");
        let membership = self.upgrader.join(&offer).await?;
        // Android turns encryption off whenever its offer allows it, whatever
        // the introduction says ("possible 3rd-party connection"): follow
        // the offer.
        let encrypted = !path.supports_disabling_encryption.unwrap_or_default();
        let socket = dial(offer.candidates()).await?;
        let (reader, writer) = transport::split(socket);
        let (mut reader, mut writer) = (FrameReader::new(reader), FrameWriter::new(writer));
        writer
            .write_frame(&frames::client_introduction(self.local, !encrypted))
            .await
            .map_err(|err| UpgradeError(format!("introducing on the new channel: {err}")))?;
        if path.supports_client_introduction_ack.unwrap_or_default() {
            let ack = tokio::time::timeout(INTRODUCTION_TIMEOUT, reader.read_frame())
                .await
                .map_err(|_| UpgradeError("no CLIENT_INTRODUCTION_ACK".into()))?
                .map_err(|err| UpgradeError(format!("reading CLIENT_INTRODUCTION_ACK: {err}")))?
                .0;
            tracing::debug!(event = ?event(&ack), "upgrade: answer to the introduction");
            if event(&ack) != Some(EventType::ClientIntroductionAck) {
                return Err(UpgradeError("expected CLIENT_INTRODUCTION_ACK".into()));
            }
        }
        Ok(NewChannel {
            reader: reader.into_inner(),
            writer: writer.into_inner(),
            membership: Some(membership),
            encrypted,
        })
    }
}

/// The bandwidth-upgrade event of `frame`, if it is one.
pub(crate) fn event(frame: &sendling_proto::connections::OfflineFrame) -> Option<EventType> {
    if frame_type(frame) != Some(FrameType::BandwidthUpgradeNegotiation) {
        return None;
    }
    v1(frame.clone())
        .bandwidth_upgrade_negotiation
        .and_then(|negotiation| negotiation.event_type)
        .and_then(|event| EventType::try_from(event).ok())
}

/// The initiator's half once the offer is out: wait for the peer on
/// `listener`, read its `CLIENT_INTRODUCTION`, acknowledge it.
pub(crate) async fn host(listener: tokio::net::TcpListener) -> Result<NewChannel, UpgradeError> {
    let (socket, peer) = tokio::time::timeout(HOST_TIMEOUT, listener.accept())
        .await
        .map_err(|_| UpgradeError("the peer never dialed the new medium".into()))?
        .map_err(|err| UpgradeError(format!("accepting on the new medium: {err}")))?;
    tracing::debug!(%peer, "peer joined the new medium");
    let (reader, writer) = transport::split(socket);
    let (mut reader, mut writer) = (FrameReader::new(reader), FrameWriter::new(writer));
    let introduction = tokio::time::timeout(INTRODUCTION_TIMEOUT, reader.read_frame())
        .await
        .map_err(|_| UpgradeError("no CLIENT_INTRODUCTION".into()))?
        .map_err(|err| UpgradeError(format!("reading CLIENT_INTRODUCTION: {err}")))?
        .0;
    if event(&introduction) != Some(EventType::ClientIntroduction) {
        return Err(UpgradeError("expected CLIENT_INTRODUCTION".into()));
    }
    writer
        .write_frame(&frames::client_introduction_ack())
        .await
        .map_err(|err| UpgradeError(format!("acknowledging the introduction: {err}")))?;
    Ok(NewChannel {
        reader: reader.into_inner(),
        writer: writer.into_inner(),
        membership: None,
        // This side offered, without `supports_disabling_encryption`.
        encrypted: true,
    })
}

async fn dial(candidates: &[SocketAddr]) -> Result<TcpStream, UpgradeError> {
    if candidates.is_empty() {
        return Err(UpgradeError("the offer has no address".into()));
    }
    let mut last = String::new();
    for round in 0..DIAL_ROUNDS {
        if round > 0 {
            tokio::time::sleep(DIAL_PAUSE).await;
        }
        for candidate in candidates {
            tracing::debug!(%candidate, round, "dialing the new medium");
            match tokio::time::timeout(DIAL_TIMEOUT, TcpStream::connect(candidate)).await {
                Ok(Ok(socket)) => {
                    tracing::info!(%candidate, "reached the new medium");
                    return Ok(socket);
                }
                Ok(Err(err)) => last = format!("{candidate}: {err}"),
                Err(_) => last = format!("{candidate}: timed out"),
            }
        }
    }
    Err(UpgradeError(format!(
        "cannot reach the new medium ({last})"
    )))
}

fn addresses(candidates: &[sendling_proto::connections::ServiceAddress]) -> Vec<SocketAddr> {
    candidates
        .iter()
        .filter_map(|candidate| {
            Some(SocketAddr::new(
                ip(candidate.ip_address.as_deref()?)?,
                port(candidate.port)?,
            ))
        })
        .collect()
}

fn ip(bytes: &[u8]) -> Option<IpAddr> {
    match bytes.len() {
        4 => <[u8; 4]>::try_from(bytes)
            .ok()
            .map(|b| Ipv4Addr::from(b).into()),
        16 => <[u8; 16]>::try_from(bytes)
            .ok()
            .map(|b| Ipv6Addr::from(b).into()),
        _ => None,
    }
}

fn port(port: Option<i32>) -> Option<u16> {
    port.and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port != 0)
}

fn dedup(mut candidates: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let mut seen = std::collections::HashSet::new();
    candidates.retain(|candidate| seen.insert(*candidate));
    candidates
}

#[cfg(test)]
mod tests {
    use sendling_proto::connections::ServiceAddress;
    use sendling_proto::connections::bandwidth_upgrade_negotiation_frame::upgrade_path_info::{
        WifiHotspotCredentials, WifiLanSocket,
    };

    use super::*;

    #[test]
    fn reads_a_hotspot_offer_with_the_gateway_as_fallback() {
        let path = UpgradePathInfo {
            medium: Some(Medium::WifiHotspot.into()),
            wifi_hotspot_credentials: Some(WifiHotspotCredentials {
                ssid: Some("DIRECT-ab-Phone".into()),
                password: Some("12345678".into()),
                port: Some(41_000),
                gateway: Some("192.168.49.1".into()),
                frequency: Some(5_180),
                address_candidates: vec![ServiceAddress {
                    ip_address: Some(vec![192, 168, 49, 1]),
                    port: Some(41_000),
                }],
            }),
            ..UpgradePathInfo::default()
        };
        let Some(UpgradeOffer::WifiHotspot {
            ssid,
            frequency,
            candidates,
            ..
        }) = UpgradeOffer::from_path(&path)
        else {
            panic!("a hotspot offer");
        };
        assert_eq!(ssid, "DIRECT-ab-Phone");
        assert_eq!(frequency, Some(5_180));
        // The candidate and the gateway are the same address: kept once.
        assert_eq!(candidates, ["192.168.49.1:41000".parse().unwrap()]);
        assert!(!format!("{:?}", UpgradeOffer::from_path(&path)).contains("12345678"));
    }

    #[test]
    fn reads_a_lan_offer_and_ignores_other_mediums() {
        let path = UpgradePathInfo {
            medium: Some(Medium::WifiLan.into()),
            wifi_lan_socket: Some(WifiLanSocket {
                ip_address: Some(vec![192, 168, 0, 12]),
                wifi_port: Some(5_000),
                address_candidates: Vec::new(),
            }),
            ..UpgradePathInfo::default()
        };
        assert_eq!(
            UpgradeOffer::from_path(&path),
            Some(UpgradeOffer::WifiLan {
                candidates: vec!["192.168.0.12:5000".parse().unwrap()]
            })
        );
        let web_rtc = UpgradePathInfo {
            medium: Some(Medium::WebRtc.into()),
            ..UpgradePathInfo::default()
        };
        assert_eq!(UpgradeOffer::from_path(&web_rtc), None);
    }
}
