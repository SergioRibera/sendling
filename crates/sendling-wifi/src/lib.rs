//! The computer's own Wi-Fi: the network it is on (with its password, to
//! share it) and joining a network someone shared.
//!
//! - Linux: `NetworkManager` over D-Bus.
//! - Windows: the Native Wifi API (`wlanapi.dll`), not `netsh`, whose
//!   output is translated.
//! - macOS: `networksetup`, `ipconfig` and the keychain (`security`), which
//!   asks the user before handing the password over.
//!
//! Every call blocks (child processes, the Wi-Fi service), so it runs on
//! tokio's blocking pool.

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
#[allow(
    unsafe_code,
    reason = "the Native Wifi API is C; every block states its invariants"
)]
mod platform;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
#[path = "unsupported.rs"]
mod platform;

use std::future::Future;
use std::pin::Pin;

use sendling_connections::{Membership, UpgradeError, UpgradeOffer, Upgrader};
pub use sendling_share::{WifiNetwork, WifiSecurity};

/// Why the computer's Wi-Fi could not be read or joined.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WifiError {
    #[error("This computer is not on a Wi-Fi network.")]
    NotConnected,
    #[error("Networks that sign in with an account (WPA Enterprise) cannot be shared.")]
    Enterprise,
    #[error("The system did not give out the Wi-Fi password.")]
    NoPassword,
    #[cfg_attr(
        target_os = "linux",
        allow(dead_code, reason = "only the other backends give up this way")
    )]
    #[error("Wi-Fi is not available on this system.")]
    Unsupported,
    #[error("{tool} failed: {message}")]
    Tool { tool: &'static str, message: String },
}

/// The name of the Wi-Fi network the computer is on, if any. Cheap: no
/// password is read.
pub async fn current_ssid() -> Option<String> {
    blocking(platform::current_ssid)
        .await
        .inspect_err(|err| tracing::debug!("Wi-Fi: {err}"))
        .ok()
        .flatten()
}

/// The network the computer is on, with its password.
///
/// # Errors
/// Not on Wi-Fi, an enterprise network, or the system kept the password.
pub async fn current() -> Result<WifiNetwork, WifiError> {
    blocking(platform::current).await
}

/// Wakes when the computer's Wi-Fi may have changed. `None` where the
/// system has no such signal: callers poll instead.
#[allow(
    clippy::missing_const_for_fn,
    reason = "const only where the backend has no watcher"
)]
#[must_use]
pub fn watch() -> Option<tokio::sync::mpsc::UnboundedReceiver<()>> {
    platform::watch()
}

/// Join `network`, saving it for next time.
///
/// # Errors
/// The system refused or could not reach the network.
pub async fn connect(network: WifiNetwork) -> Result<(), WifiError> {
    blocking(move || platform::connect(&network)).await
}

/// A network joined only while it is held: dropping it leaves the network,
/// and the system goes back to the one it was on. A phone's hotspot during
/// a transfer.
#[derive(Debug)]
pub struct TemporaryJoin(Option<platform::Joined>);

/// Join `network` for as long as the returned [`TemporaryJoin`] lives,
/// without saving it (Linux; elsewhere it is joined like any network).
///
/// # Errors
/// The system refused or could not reach the network.
pub async fn join_temporarily(network: WifiNetwork) -> Result<TemporaryJoin, WifiError> {
    blocking(move || platform::join_temporarily(&network))
        .await
        .map(|joined| TemporaryJoin(Some(joined)))
}

impl Drop for TemporaryJoin {
    fn drop(&mut self) {
        let Some(joined) = self.0.take() else { return };
        // Waits for the Wi-Fi service on purpose: one short call, and a
        // process about to exit must not stay on the borrowed network.
        if let Err(err) = platform::leave(&joined) {
            tracing::warn!("cannot leave the temporary network: {err}");
        }
        tracing::info!("left the temporary network");
    }
}

async fn blocking<T: Send + 'static>(
    call: impl FnOnce() -> Result<T, WifiError> + Send + 'static,
) -> Result<T, WifiError> {
    tokio::task::spawn_blocking(call)
        .await
        .map_err(|err| WifiError::Tool {
            tool: "Wi-Fi",
            message: err.to_string(),
        })?
}

/// Run `tool` and return its standard output.
#[cfg(target_os = "macos")]
fn run(tool: &'static str, args: &[&str]) -> Result<String, WifiError> {
    let output = std::process::Command::new(tool)
        .args(args)
        .output()
        .map_err(|err| WifiError::Tool {
            tool,
            message: err.to_string(),
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(WifiError::Tool {
            tool,
            message: stderr.trim().to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Takes the faster medium a peer offers during a transfer: its LAN
/// address as is, its hotspot by joining it until the connection ends
/// (the computer then goes back to the network it was on).
#[derive(Debug, Clone, Copy, Default)]
pub struct JoinOffers;

impl Upgrader for JoinOffers {
    fn join<'a>(
        &'a self,
        offer: &'a UpgradeOffer,
    ) -> Pin<Box<dyn Future<Output = Result<Membership, UpgradeError>> + Send + 'a>> {
        Box::pin(async move {
            match offer {
                UpgradeOffer::WifiLan { .. } => Ok(Box::new(()) as Membership),
                UpgradeOffer::WifiHotspot { ssid, password, .. } => {
                    tracing::info!("joining the peer's hotspot");
                    tracing::debug!(%ssid, "hotspot");
                    let network = WifiNetwork {
                        ssid: ssid.clone(),
                        // Android hotspots are WPA2-PSK; WPA3 transition
                        // networks accept it too.
                        security: WifiSecurity::WpaPsk,
                        password: password.clone(),
                        hidden: false,
                    };
                    let joined = join_temporarily(network)
                        .await
                        .map_err(|err| UpgradeError(err.to_string()))?;
                    Ok(Box::new(joined) as Membership)
                }
            }
        })
    }
}
