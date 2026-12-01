//! `networksetup`, `ipconfig` and the keychain.
//!
//! macOS 14.4 and later hide the network name from apps without Location
//! access; `ipconfig getsummary` then prints `<redacted>` and sharing
//! reports [`WifiError::NotConnected`].

use super::{WifiError, WifiNetwork, WifiSecurity, run};

pub(super) fn current_ssid() -> Result<Option<String>, WifiError> {
    let device = wifi_device()?;
    let summary = run("ipconfig", &["getsummary", &device])?;
    Ok(ssid_in(&summary))
}

pub(super) fn current() -> Result<WifiNetwork, WifiError> {
    let ssid = current_ssid()?.ok_or(WifiError::NotConnected)?;
    // The keychain asks the user before it answers.
    let password = run(
        "security",
        &[
            "find-generic-password",
            "-D",
            "AirPort network password",
            "-a",
            &ssid,
            "-w",
        ],
    )
    .map(|out| out.trim_end_matches('\n').to_owned())
    .map_err(|_| WifiError::NoPassword)?;
    // macOS does not say which WPA flavour the network uses; WPA-PSK is
    // what every receiver can join with.
    let security = if password.is_empty() {
        WifiSecurity::Open
    } else {
        WifiSecurity::WpaPsk
    };
    Ok(WifiNetwork {
        ssid,
        security,
        password,
        hidden: false,
    })
}

pub(super) fn connect(network: &WifiNetwork) -> Result<(), WifiError> {
    let device = wifi_device()?;
    let mut args = vec!["-setairportnetwork", device.as_str(), network.ssid.as_str()];
    if !network.password.is_empty() {
        args.push(network.password.as_str());
    }
    let out = run("networksetup", &args)?;
    // networksetup exits 0 and prints the reason when it cannot join.
    if out.trim().is_empty() {
        Ok(())
    } else {
        Err(WifiError::Tool {
            tool: "networksetup",
            message: out.trim().to_owned(),
        })
    }
}

/// The BSD name of the Wi-Fi interface (`en0` on most Macs).
fn wifi_device() -> Result<String, WifiError> {
    let ports = run("networksetup", &["-listallhardwareports"])?;
    device_in(&ports).ok_or(WifiError::Unsupported)
}

fn device_in(ports: &str) -> Option<String> {
    let mut lines = ports.lines();
    while let Some(line) = lines.next() {
        if line.trim() == "Hardware Port: Wi-Fi" {
            return lines
                .next()
                .and_then(|device| device.trim().strip_prefix("Device: "))
                .map(str::to_owned);
        }
    }
    None
}

fn ssid_in(summary: &str) -> Option<String> {
    summary
        .lines()
        .find_map(|line| line.trim().strip_prefix("SSID : "))
        .map(str::to_owned)
        .filter(|ssid| !ssid.is_empty() && ssid != "<redacted>")
}

/// Joined like any network: this backend cannot keep a join temporary.
#[derive(Debug)]
pub(super) struct Joined;

pub(super) fn join_temporarily(network: &WifiNetwork) -> Result<Joined, WifiError> {
    connect(network).map(|()| Joined)
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "same signature as the Linux backend"
)]
pub(super) const fn leave(_joined: &Joined) -> Result<(), WifiError> {
    Ok(())
}

/// No change notifications here: the app polls.
pub(super) const fn watch() -> Option<tokio::sync::mpsc::UnboundedReceiver<()>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ports_and_summary() {
        let ports = "Hardware Port: Ethernet\nDevice: en1\n\nHardware Port: Wi-Fi\nDevice: en0\n";
        assert_eq!(device_in(ports).as_deref(), Some("en0"));
        assert_eq!(
            ssid_in("  BSSID : 1:2\n  SSID : Casa 5G\n").as_deref(),
            Some("Casa 5G")
        );
        assert_eq!(ssid_in("  SSID : <redacted>\n"), None);
    }
}
