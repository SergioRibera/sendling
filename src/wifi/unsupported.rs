//! Mobile and other targets: no access to the computer's Wi-Fi here.

use super::{WifiError, WifiNetwork};

#[expect(
    clippy::unnecessary_wraps,
    reason = "same signature as the desktop backends"
)]
pub(super) const fn current_ssid() -> Result<Option<String>, WifiError> {
    Ok(None)
}

pub(super) const fn current() -> Result<WifiNetwork, WifiError> {
    Err(WifiError::Unsupported)
}

pub(super) const fn connect(_network: &WifiNetwork) -> Result<(), WifiError> {
    Err(WifiError::Unsupported)
}

/// No change notifications here: the app polls.
pub(super) const fn watch() -> Option<tokio::sync::mpsc::UnboundedReceiver<()>> {
    None
}
