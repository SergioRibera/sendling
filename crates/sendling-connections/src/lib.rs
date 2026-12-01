//! Nearby Connections, the transport Quick Share runs on, over Wi-Fi LAN.
//!
//! - [`ServiceId`], [`EndpointId`] and [`WifiLanServiceInfo`]: how an
//!   endpoint names itself on the network (mDNS instance name + TXT).
//! - [`mdns`]: advertise and discover those names.
//! - [`connect`] / [`accept`]: the connection handshake on a socket
//!   (`ConnectionRequest`, UKEY2, `ConnectionResponse`), ending in a
//!   [`PendingConnection`] whose authentication token the upper layer shows
//!   before accepting.
//! - [`Connection`]: the encrypted channel with payloads, keep-alives and
//!   disconnection handled.

mod connection;
mod endpoint;
mod error;
mod frame_io;
mod frames;
mod handshake;
#[cfg(feature = "mdns")]
pub mod mdns;
mod payload;
mod service;
mod service_info;
mod transport;
mod upgrade;
mod wifi_lan;

pub use connection::{Connection, ConnectionEvent, ConnectionHandle, DisconnectReason};
pub use endpoint::EndpointId;
pub use error::ConnectionError;
pub use handshake::{LocalEndpoint, PeerEndpoint, PendingConnection, accept, connect};
pub use payload::{IncomingFileChunk, PayloadId};
pub use service::ServiceId;
pub use service_info::{Pcp, ServiceInfoError, WifiLanServiceInfo};
pub use transport::Transport;
pub use upgrade::{Mediums, Membership, UpgradeError, UpgradeOffer, Upgrader};
pub use wifi_lan::LanListener;
