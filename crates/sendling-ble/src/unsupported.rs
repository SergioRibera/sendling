//! Platforms without a Bluetooth backend.

use crate::{BleError, Reporter};

#[derive(Debug)]
pub(crate) struct Scan;

#[derive(Debug)]
pub(crate) struct Advertisement;

#[expect(clippy::unused_async, reason = "same signature as the other platforms")]
pub(crate) async fn scan(_reporter: Reporter) -> Result<Scan, BleError> {
    Err(BleError::Unsupported(
        "Bluetooth LE is not supported on this OS",
    ))
}

#[expect(clippy::unused_async, reason = "same signature as the other platforms")]
pub(crate) async fn advertise(
    _uuid: u16,
    _service_data: Vec<u8>,
) -> Result<Advertisement, BleError> {
    Err(BleError::Unsupported(
        "Bluetooth LE is not supported on this OS",
    ))
}
