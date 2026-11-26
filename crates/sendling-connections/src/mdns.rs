//! Wi-Fi LAN advertising and discovery over mDNS / DNS-SD.

use std::net::{SocketAddr, SocketAddrV6};

use mdns_sd::{IfKind, IfPredicate, ScopedIp, ServiceDaemon, ServiceEvent, ServiceInfo};

use crate::service_info::TXT_ENDPOINT_INFO;
use crate::{ServiceId, WifiLanServiceInfo};

#[derive(Debug, thiserror::Error)]
pub enum MdnsError {
    #[error("cannot start the mDNS daemon")]
    Daemon(#[source] mdns_sd::Error),
    #[error("cannot register the service")]
    Register(#[source] mdns_sd::Error),
    #[error("cannot browse for the service")]
    Browse(#[source] mdns_sd::Error),
}

/// An advertisement on the LAN. Dropping it withdraws it.
pub struct Advertiser {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Advertiser {
    /// Advertise `info` for `service`, reachable on TCP `port` at every
    /// local address.
    ///
    /// # Errors
    /// The mDNS daemon cannot start or the record is rejected.
    pub fn start(
        service: ServiceId,
        info: &WifiLanServiceInfo,
        port: u16,
    ) -> Result<Self, MdnsError> {
        let daemon = lan_daemon()?;
        // Android pings an address before dialing and gives up when the one it
        // holds is an IPv6 link-local that does not answer yet; Quick Share for
        // Windows publishes IPv4 only, and so do we.
        daemon
            .disable_interface(IfKind::IPv6)
            .map_err(MdnsError::Daemon)?;
        let host = format!("sendling-{}.local.", info.endpoint_id);
        let record = ServiceInfo::new(
            &service.mdns_service_type(),
            &info.instance_name(),
            &host,
            "",
            port,
            &[(TXT_ENDPOINT_INFO, info.txt_endpoint_info().as_str())][..],
        )
        .map_err(MdnsError::Register)?
        .enable_addr_auto();
        let fullname = record.get_fullname().to_owned();
        daemon.register(record).map_err(MdnsError::Register)?;
        tracing::info!(%fullname, port, "advertising");
        Ok(Self { daemon, fullname })
    }
}

impl Drop for Advertiser {
    fn drop(&mut self) {
        if let Err(err) = self.daemon.unregister(&self.fullname) {
            tracing::debug!("withdrawing the advertisement: {err}");
        }
        if let Err(err) = self.daemon.shutdown() {
            tracing::debug!("stopping the mDNS daemon: {err}");
        }
    }
}

/// An endpoint found on the LAN.
#[derive(Debug, Clone)]
pub struct DiscoveredEndpoint {
    /// DNS-SD full name; [`DiscoveryEvent::Lost`] reports the same.
    pub fullname: String,
    pub info: WifiLanServiceInfo,
    pub addresses: Vec<SocketAddr>,
}

#[derive(Debug, Clone)]
pub enum DiscoveryEvent {
    Found(DiscoveredEndpoint),
    Lost { fullname: String },
}

/// Browsing for one service. Dropping it stops the browse.
pub struct Discovery {
    daemon: ServiceDaemon,
    events: mdns_sd::Receiver<ServiceEvent>,
    service: ServiceId,
    service_type: String,
}

impl Discovery {
    /// Start browsing for `service`.
    ///
    /// # Errors
    /// The mDNS daemon cannot start or browse.
    pub fn start(service: ServiceId) -> Result<Self, MdnsError> {
        let daemon = lan_daemon()?;
        let service_type = service.mdns_service_type();
        let events = daemon.browse(&service_type).map_err(MdnsError::Browse)?;
        Ok(Self {
            daemon,
            events,
            service,
            service_type,
        })
    }

    /// The next endpoint found or lost; `None` when the daemon stopped.
    /// Records that do not decode as a Nearby advertisement for this
    /// service are skipped.
    pub async fn next(&mut self) -> Option<DiscoveryEvent> {
        loop {
            match self.events.recv_async().await.ok()? {
                ServiceEvent::ServiceResolved(resolved) => {
                    let fullname = resolved.get_fullname().to_owned();
                    let Some(instance) = fullname
                        .strip_suffix(&self.service_type)
                        .and_then(|name| name.strip_suffix('.'))
                    else {
                        continue;
                    };
                    let info = match WifiLanServiceInfo::parse(
                        instance,
                        resolved.get_property_val_str(TXT_ENDPOINT_INFO),
                    ) {
                        Ok(info) if info.is_for(self.service) => info,
                        Ok(_) => continue,
                        Err(err) => {
                            tracing::debug!(%fullname, "skipping record: {err}");
                            continue;
                        }
                    };
                    let port = resolved.get_port();
                    let addresses = resolved
                        .get_addresses()
                        .iter()
                        .map(|ip| socket_address(ip, port))
                        .collect();
                    return Some(DiscoveryEvent::Found(DiscoveredEndpoint {
                        fullname,
                        info,
                        addresses,
                    }));
                }
                ServiceEvent::ServiceRemoved(_, fullname) => {
                    return Some(DiscoveryEvent::Lost { fullname });
                }
                other => tracing::trace!("mdns: {other:?}"),
            }
        }
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        if let Err(err) = self.daemon.stop_browse(&self.service_type) {
            tracing::debug!("stopping the browse: {err}");
        }
        if let Err(err) = self.daemon.shutdown() {
            tracing::debug!("stopping the mDNS daemon: {err}");
        }
    }
}

impl std::fmt::Debug for Advertiser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Advertiser")
            .field("fullname", &self.fullname)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Discovery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Discovery")
            .field("service_type", &self.service_type)
            .finish_non_exhaustive()
    }
}

/// Link-local IPv6 addresses only work with the scope of the interface the
/// record arrived on.
const fn socket_address(ip: &ScopedIp, port: u16) -> SocketAddr {
    match ip {
        ScopedIp::V6(v6) => {
            SocketAddr::V6(SocketAddrV6::new(*v6.addr(), port, 0, v6.scope_id().index))
        }
        other => SocketAddr::new(other.to_ip_addr(), port),
    }
}

/// Interface name prefixes of virtual networks a nearby device cannot reach:
/// container bridges, VMs, VPNs and Apple's peer-to-peer links. Advertising
/// their addresses lets a peer pick one and fail to connect.
const VIRTUAL_INTERFACE_PREFIXES: &[&str] = &[
    "docker",
    "br-",
    "veth",
    "virbr",
    "vmnet",
    "vboxnet",
    "tailscale",
    "zt",
    "wg",
    "tun",
    "tap",
    "utun",
    "awdl",
    "llw",
    "bridge",
    "vEthernet",
];

/// A daemon that only speaks on interfaces that can reach the LAN.
fn lan_daemon() -> Result<ServiceDaemon, MdnsError> {
    let daemon = ServiceDaemon::new().map_err(MdnsError::Daemon)?;
    daemon
        .disable_interface(vec![
            IfKind::LoopbackV4,
            IfKind::LoopbackV6,
            IfKind::Predicate(IfPredicate::new(|interface| {
                VIRTUAL_INTERFACE_PREFIXES
                    .iter()
                    .any(|prefix| interface.name.starts_with(prefix))
            })),
        ])
        .map_err(MdnsError::Daemon)?;
    Ok(daemon)
}
