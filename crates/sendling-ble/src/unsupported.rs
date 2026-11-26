//! Platforms without a Bluetooth backend.

use tokio::sync::mpsc;

use crate::{BleError, Sighting};

#[derive(Debug)]
pub(crate) struct Scan;

#[derive(Debug)]
pub(crate) struct Advertisement;

#[expect(clippy::unused_async, reason = "same signature as the other platforms")]
pub(crate) async fn scan(_tx: mpsc::Sender<Sighting>) -> Result<Scan, BleError> {
    Err(BleError::Unsupported(
        "Bluetooth LE is not supported on this OS",
    ))
}

#[expect(clippy::unused_async, reason = "same signature as the other platforms")]
pub(crate) async fn advertise(_service_data: Vec<u8>) -> Result<Advertisement, BleError> {
    Err(BleError::Unsupported(
        "Bluetooth LE is not supported on this OS",
    ))
}
