//! No RFCOMM backend on this OS yet.

use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::BluetoothAddress;
use crate::BleError;

/// Never constructed.
#[derive(Debug)]
pub(super) struct Stream(Infallible);

#[derive(Debug)]
pub(super) struct Service(Infallible);

#[expect(
    clippy::unused_async,
    reason = "same signatures as the Linux and Windows backends"
)]
impl Service {
    pub(super) async fn start() -> Result<Self, BleError> {
        Err(BleError::Unsupported(
            "Bluetooth Classic is not supported on this OS yet",
        ))
    }

    pub(super) const fn address(&self) -> BluetoothAddress {
        match self.0 {}
    }

    pub(super) async fn connect(&self, _peer: BluetoothAddress) -> Result<Stream, BleError> {
        match self.0 {}
    }

    pub(super) async fn accept(&self) -> Option<(Stream, BluetoothAddress)> {
        match self.0 {}
    }
}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        _buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.0 {}
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        _buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.0 {}
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.0 {}
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.0 {}
    }
}
