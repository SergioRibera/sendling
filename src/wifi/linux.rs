//! `NetworkManager` through `nmcli`.

use super::{WifiError, WifiNetwork, WifiSecurity, run};

const WIRELESS: &str = "802-11-wireless";

pub(super) fn current_ssid() -> Result<Option<String>, WifiError> {
    let Some(uuid) = active_wireless()? else {
        return Ok(None);
    };
    Ok(values(&uuid, "802-11-wireless.ssid", false)?
        .into_iter()
        .next()
        .filter(|ssid| !ssid.is_empty()))
}

pub(super) fn current() -> Result<WifiNetwork, WifiError> {
    let uuid = active_wireless()?.ok_or(WifiError::NotConnected)?;
    let fields = values(
        &uuid,
        "802-11-wireless.ssid,802-11-wireless.hidden,802-11-wireless-security.key-mgmt",
        false,
    )?;
    let [ssid, hidden, key_mgmt] =
        <[String; 3]>::try_from(fields).map_err(|fields| WifiError::Tool {
            tool: "nmcli",
            message: format!("expected 3 values, got {}", fields.len()),
        })?;
    let (security, secret) = security(&key_mgmt)?;
    let password = match secret {
        // One secret per call: nmcli lists several in its own order.
        Some(field) => values(&uuid, field, true)?
            .into_iter()
            .next()
            .filter(|password| !password.is_empty())
            .ok_or(WifiError::NoPassword)?,
        None => String::new(),
    };
    Ok(WifiNetwork {
        ssid,
        security,
        password,
        hidden: hidden == "yes",
    })
}

pub(super) fn connect(network: &WifiNetwork) -> Result<(), WifiError> {
    let mut args = vec![
        "-w",
        "30",
        "device",
        "wifi",
        "connect",
        network.ssid.as_str(),
    ];
    if !network.password.is_empty() {
        // nmcli takes the password on its command line; it has no other
        // way to pass it to `device wifi connect`.
        args.extend(["password", network.password.as_str()]);
    }
    if network.hidden {
        args.extend(["hidden", "yes"]);
    }
    run("nmcli", &args).map(drop)
}

/// The UUID of the active Wi-Fi connection.
fn active_wireless() -> Result<Option<String>, WifiError> {
    let listing = run(
        "nmcli",
        &["-t", "-f", "UUID,TYPE", "connection", "show", "--active"],
    )?;
    Ok(active_in(&listing))
}

/// UUIDs never contain `:`, so the terse listing splits cleanly.
fn active_in(listing: &str) -> Option<String> {
    listing.lines().find_map(|line| {
        let (uuid, kind) = line.split_once(':')?;
        (kind == WIRELESS).then(|| uuid.to_owned())
    })
}

/// The values of `fields` (comma-separated) of connection `uuid`, one per
/// line, unescaped.
fn values(uuid: &str, fields: &str, secrets: bool) -> Result<Vec<String>, WifiError> {
    let mut args = vec!["-e", "no"];
    if secrets {
        args.push("-s");
    }
    args.extend(["-g", fields, "connection", "show", uuid]);
    Ok(run("nmcli", &args)?.lines().map(str::to_owned).collect())
}

/// The security of a `key-mgmt` value and the field that holds its secret.
fn security(key_mgmt: &str) -> Result<(WifiSecurity, Option<&'static str>), WifiError> {
    match key_mgmt {
        "" | "owe" => Ok((WifiSecurity::Open, None)),
        "none" => Ok((WifiSecurity::Wep, Some("802-11-wireless-security.wep-key0"))),
        "wpa-psk" => Ok((WifiSecurity::WpaPsk, Some("802-11-wireless-security.psk"))),
        "sae" => Ok((WifiSecurity::Sae, Some("802-11-wireless-security.psk"))),
        _ => Err(WifiError::Enterprise),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_active_wifi_among_other_links() {
        let listing = "420c:802-3-ethernet\nf7b7-a464:802-11-wireless\nf33b:tun\n";
        assert_eq!(active_in(listing).as_deref(), Some("f7b7-a464"));
        assert_eq!(active_in("420c:802-3-ethernet\n"), None);
    }

    /// Reads this machine's Wi-Fi: `cargo test -p sendling wifi -- --ignored`.
    #[test]
    #[ignore = "needs NetworkManager and a Wi-Fi connection"]
    fn reads_the_live_network() {
        let network = current().unwrap();
        assert!(!network.ssid.is_empty());
        assert!(network.security == WifiSecurity::Open || !network.password.is_empty());
        assert_eq!(current_ssid().unwrap(), Some(network.ssid));
    }

    #[test]
    fn maps_key_management() {
        assert_eq!(security("").unwrap().0, WifiSecurity::Open);
        assert_eq!(security("wpa-psk").unwrap().0, WifiSecurity::WpaPsk);
        assert_eq!(security("sae").unwrap().0, WifiSecurity::Sae);
        assert_eq!(security("none").unwrap().0, WifiSecurity::Wep);
        assert_eq!(security("wpa-eap"), Err(WifiError::Enterprise));
    }
}
