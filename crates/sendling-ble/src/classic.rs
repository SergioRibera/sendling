//! Bluetooth Classic RFCOMM, the medium Quick Share connects over when the
//! two devices share no network.
//!
//! Peers find each other over BLE: the regular endpoint advertisement
//! carries the Bluetooth address ([`NearbyAdvertisement::bluetooth_mac`]),
//! so there is no classic inquiry. The channel is the RFCOMM service
//! [`NEARBY_SHARING_RFCOMM_UUID`], with the same framing as TCP and no
//! pairing.
//!
//! [`NearbyAdvertisement::bluetooth_mac`]: crate::NearbyAdvertisement::bluetooth_mac

use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use uuid::Uuid;

use crate::BleError;

#[cfg(target_os = "linux")]
#[path = "classic/linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "classic/windows.rs"]
mod platform;
#[cfg(not(any(target_os = "linux", windows)))]
#[path = "classic/unsupported.rs"]
mod platform;

/// The RFCOMM service of Quick Share: the name-based (MD5, version 3) UUID
/// of the service id `"NearbySharing"`.
pub const NEARBY_SHARING_RFCOMM_UUID: Uuid =
    Uuid::from_u128(0xa82e_fa21_ae5c_3dde_9bbc_f16d_a7b1_6c5a);

/// The SDP service name peers look for.
pub const NEARBY_SHARING_SERVICE_NAME: &str = "NearbySharing";

/// A Bluetooth address in display order (`AA:BB:…` is `[0xAA, 0xBB, …]`).
pub type BluetoothAddress = [u8; 6];

/// One RFCOMM connection.
#[derive(Debug)]
pub struct RfcommStream(platform::Stream);

/// The RFCOMM service for this process: accepts peers and dials them.
///
/// One per process: the platform registers the service once, for both
/// directions.
#[derive(Debug)]
pub struct Rfcomm(platform::Service);

impl Rfcomm {
    /// Register the service and start accepting connections.
    ///
    /// # Errors
    /// No adapter, the adapter is off, or the platform refused the service.
    pub async fn start() -> Result<Self, BleError> {
        platform::Service::start().await.map(Self)
    }

    /// This adapter's address, to put in the endpoint advertisement.
    #[must_use]
    pub const fn address(&self) -> BluetoothAddress {
        self.0.address()
    }

    /// Connect to `peer`'s RFCOMM service.
    ///
    /// # Errors
    /// The peer is out of range, refused, or did not answer in time.
    pub async fn connect(&self, peer: BluetoothAddress) -> Result<RfcommStream, BleError> {
        self.0.connect(peer).await.map(RfcommStream)
    }

    /// The next peer that connected to this service; `None` once the
    /// service stopped.
    pub async fn accept(&self) -> Option<(RfcommStream, BluetoothAddress)> {
        self.0
            .accept()
            .await
            .map(|(stream, peer)| (RfcommStream(stream), peer))
    }
}

impl AsyncRead for RfcommStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for RfcommStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Registers the service on this machine's adapter:
    /// `cargo test -p sendling-ble classic -- --ignored`.
    #[tokio::test]
    #[ignore = "needs a powered Bluetooth adapter"]
    async fn registers_the_service_on_the_live_adapter() {
        let service = Rfcomm::start().await.unwrap();
        assert_ne!(service.address(), [0; 6]);
    }
}
