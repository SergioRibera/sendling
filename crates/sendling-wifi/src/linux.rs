//! `NetworkManager` over D-Bus.
//!
//! The password is read with `GetSecrets` (what `nmcli -s` does, so the
//! same polkit rules apply) and handed back inside the settings of
//! `AddAndActivateConnection`, never on a command line.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use zbus::blocking::fdo::PropertiesProxy;
use zbus::blocking::{Connection, Proxy};
use zbus::names::InterfaceName;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

use super::{WifiError, WifiNetwork, WifiSecurity};

const SERVICE: &str = "org.freedesktop.NetworkManager";
const ROOT: &str = "/org/freedesktop/NetworkManager";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const SETTINGS: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "802-11-wireless";
const SECURITY: &str = "802-11-wireless-security";
/// `NM_DEVICE_TYPE_WIFI`.
const DEVICE_TYPE_WIFI: u32 = 2;
/// `NM_ACTIVE_CONNECTION_STATE_ACTIVATED` / `_DEACTIVATED`.
const ACTIVATED: u32 = 2;
const DEACTIVATED: u32 = 4;
/// How long joining may take before it is reported as failed.
const JOIN_TIMEOUT: Duration = Duration::from_secs(30);

/// `a{sa{sv}}`: setting name → property → value.
type Settings = HashMap<String, HashMap<String, OwnedValue>>;

pub(super) fn current_ssid() -> Result<Option<String>, WifiError> {
    let bus = bus()?;
    let Some(connection) = active_wireless(&bus)? else {
        return Ok(None);
    };
    let settings: Settings = proxy(&bus, &connection, SETTINGS)?
        .call("GetSettings", &())
        .map_err(dbus)?;
    Ok(Some(ssid(&settings)).filter(|ssid| !ssid.is_empty()))
}

pub(super) fn current() -> Result<WifiNetwork, WifiError> {
    let bus = bus()?;
    let connection = active_wireless(&bus)?.ok_or(WifiError::NotConnected)?;
    let settings: Settings = proxy(&bus, &connection, SETTINGS)?
        .call("GetSettings", &())
        .map_err(dbus)?;
    let key_mgmt = string(&settings, SECURITY, "key-mgmt").unwrap_or_default();
    let (security, secret) = security(&key_mgmt)?;
    let password = match secret {
        Some(field) => {
            let secrets: Settings = proxy(&bus, &connection, SETTINGS)?
                .call("GetSecrets", &(SECURITY,))
                .map_err(dbus)?;
            string(&secrets, SECURITY, field)
                .filter(|password| !password.is_empty())
                .ok_or(WifiError::NoPassword)?
        }
        None => String::new(),
    };
    Ok(WifiNetwork {
        ssid: ssid(&settings),
        security,
        password,
        hidden: boolean(&settings, WIRELESS, "hidden"),
    })
}

pub(super) fn connect(network: &WifiNetwork) -> Result<(), WifiError> {
    let bus = bus()?;
    let device = wifi_device(&bus)?;
    let root = ObjectPath::try_from("/").map_err(dbus)?;
    let (_, active): (OwnedObjectPath, OwnedObjectPath) = proxy(&bus, ROOT, SERVICE)?
        .call(
            "AddAndActivateConnection",
            &(join_settings(network), &device, root),
        )
        .map_err(dbus)?;
    activated(&bus, &active)
}

/// A network joined only for a transfer.
#[derive(Debug)]
pub(super) struct Joined {
    active: OwnedObjectPath,
}

/// Join `network` without saving it: `NetworkManager` keeps the profile in
/// memory and deletes it once it is deactivated, then autoconnects the
/// network the computer was on.
pub(super) fn join_temporarily(network: &WifiNetwork) -> Result<Joined, WifiError> {
    let bus = bus()?;
    let device = wifi_device(&bus)?;
    let root = ObjectPath::try_from("/").map_err(dbus)?;
    let options = HashMap::from([("persist", Value::from("volatile"))]);
    let (_, active, _): (
        OwnedObjectPath,
        OwnedObjectPath,
        HashMap<String, OwnedValue>,
    ) = proxy(&bus, ROOT, SERVICE)?
        .call(
            "AddAndActivateConnection2",
            &(join_settings(network), &device, root, options),
        )
        .map_err(dbus)?;
    activated(&bus, &active)?;
    tracing::info!("joined temporarily");
    tracing::debug!(ssid = %network.ssid, "joined");
    Ok(Joined { active })
}

pub(super) fn leave(joined: &Joined) -> Result<(), WifiError> {
    let bus = bus()?;
    proxy(&bus, ROOT, SERVICE)?
        .call::<_, _, ()>("DeactivateConnection", &(&joined.active,))
        .map_err(dbus)
}

/// Activation goes on after the call returns: wait for its outcome.
fn activated(bus: &Connection, active: &OwnedObjectPath) -> Result<(), WifiError> {
    let deadline = Instant::now() + JOIN_TIMEOUT;
    loop {
        let state: u32 = proxy(bus, active.as_str(), ACTIVE)?
            .get_property("State")
            .unwrap_or(DEACTIVATED);
        tracing::debug!(state, "network activation");
        match state {
            ACTIVATED => return Ok(()),
            DEACTIVATED => {
                return Err(WifiError::Tool {
                    tool: "NetworkManager",
                    message: "the network refused the connection (wrong password?)".to_owned(),
                });
            }
            _ if Instant::now() >= deadline => {
                return Err(WifiError::Tool {
                    tool: "NetworkManager",
                    message: "the network did not answer".to_owned(),
                });
            }
            _ => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

/// Wakes on every change of `NetworkManager`'s active connections.
pub(super) fn watch() -> Option<mpsc::UnboundedReceiver<()>> {
    let (tx, rx) = mpsc::unbounded_channel();
    let spawned = std::thread::Builder::new()
        .name("wifi-watch".into())
        .spawn(move || {
            if let Err(err) = follow(&tx) {
                tracing::debug!("Wi-Fi changes unavailable: {err}");
            }
        });
    spawned
        .inspect_err(|err| tracing::warn!("cannot watch Wi-Fi changes: {err}"))
        .ok()
        .map(|_| rx)
}

fn follow(tx: &mpsc::UnboundedSender<()>) -> Result<(), WifiError> {
    let bus = bus()?;
    let properties = PropertiesProxy::builder(&bus)
        .destination(SERVICE)
        .and_then(|builder| builder.path(ROOT))
        .and_then(zbus::blocking::proxy::Builder::build)
        .map_err(dbus)?;
    let interface = InterfaceName::try_from(SERVICE).map_err(dbus)?;
    for signal in properties.receive_properties_changed().map_err(dbus)? {
        let Ok(args) = signal.args() else { continue };
        if args.interface_name != interface {
            continue;
        }
        let relevant = args
            .changed_properties
            .keys()
            .any(|name| matches!(*name, "ActiveConnections" | "PrimaryConnection"));
        if relevant && tx.send(()).is_err() {
            break;
        }
    }
    Ok(())
}

fn bus() -> Result<Connection, WifiError> {
    Connection::system().map_err(dbus)
}

fn proxy<'a>(bus: &Connection, path: &'a str, interface: &'a str) -> Result<Proxy<'a>, WifiError> {
    Proxy::new(bus, SERVICE, path, interface).map_err(dbus)
}

/// The settings path of the active Wi-Fi connection.
fn active_wireless(bus: &Connection) -> Result<Option<String>, WifiError> {
    let actives: Vec<OwnedObjectPath> = proxy(bus, ROOT, SERVICE)?
        .get_property("ActiveConnections")
        .map_err(dbus)?;
    for active in actives {
        let active = proxy(bus, active.as_str(), ACTIVE)?;
        let kind: String = active.get_property("Type").unwrap_or_default();
        if kind == WIRELESS {
            let settings: OwnedObjectPath = active.get_property("Connection").map_err(dbus)?;
            return Ok(Some(settings.as_str().to_owned()));
        }
    }
    Ok(None)
}

/// The first Wi-Fi device.
fn wifi_device(bus: &Connection) -> Result<OwnedObjectPath, WifiError> {
    let devices: Vec<OwnedObjectPath> = proxy(bus, ROOT, SERVICE)?
        .call("GetDevices", &())
        .map_err(dbus)?;
    devices
        .into_iter()
        .find(|device| {
            proxy(bus, device.as_str(), DEVICE)
                .and_then(|device| device.get_property::<u32>("DeviceType").map_err(dbus))
                .is_ok_and(|kind| kind == DEVICE_TYPE_WIFI)
        })
        .ok_or(WifiError::Unsupported)
}

/// What `AddAndActivateConnection` needs to join `network`.
fn join_settings(network: &WifiNetwork) -> HashMap<&'static str, HashMap<&'static str, Value<'_>>> {
    let mut settings = HashMap::new();
    settings.insert(
        "connection",
        HashMap::from([
            ("type", Value::from(WIRELESS)),
            ("id", Value::from(network.ssid.as_str())),
        ]),
    );
    settings.insert(
        WIRELESS,
        HashMap::from([
            ("ssid", Value::from(network.ssid.as_bytes())),
            ("mode", Value::from("infrastructure")),
            ("hidden", Value::from(network.hidden)),
        ]),
    );
    let password = network.password.as_str();
    let security = match network.security {
        WifiSecurity::Wep => Some(HashMap::from([
            ("key-mgmt", Value::from("none")),
            ("wep-key0", Value::from(password)),
            // NM_WEP_KEY_TYPE_PASSPHRASE: what a person types.
            ("wep-key-type", Value::from(2_u32)),
        ])),
        WifiSecurity::Sae => Some(HashMap::from([
            ("key-mgmt", Value::from("sae")),
            ("psk", Value::from(password)),
        ])),
        WifiSecurity::WpaPsk | WifiSecurity::Unknown if !password.is_empty() => {
            Some(HashMap::from([
                ("key-mgmt", Value::from("wpa-psk")),
                ("psk", Value::from(password)),
            ]))
        }
        WifiSecurity::Open | WifiSecurity::WpaPsk | WifiSecurity::Unknown => None,
    };
    if let Some(security) = security {
        settings.insert(SECURITY, security);
    }
    settings
}

fn ssid(settings: &Settings) -> String {
    settings
        .get(WIRELESS)
        .and_then(|wireless| wireless.get("ssid"))
        .and_then(|value| <Vec<u8>>::try_from(value.try_clone().ok()?).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

fn string(settings: &Settings, setting: &str, key: &str) -> Option<String> {
    let value = settings.get(setting)?.get(key)?;
    String::try_from(value.try_clone().ok()?).ok()
}

fn boolean(settings: &Settings, setting: &str, key: &str) -> bool {
    settings
        .get(setting)
        .and_then(|values| values.get(key))
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(false)
}

/// The security of a `key-mgmt` value and the secret that holds its key.
fn security(key_mgmt: &str) -> Result<(WifiSecurity, Option<&'static str>), WifiError> {
    match key_mgmt {
        "" | "owe" => Ok((WifiSecurity::Open, None)),
        "none" => Ok((WifiSecurity::Wep, Some("wep-key0"))),
        "wpa-psk" => Ok((WifiSecurity::WpaPsk, Some("psk"))),
        "sae" => Ok((WifiSecurity::Sae, Some("psk"))),
        _ => Err(WifiError::Enterprise),
    }
}

fn dbus(err: impl std::fmt::Display) -> WifiError {
    WifiError::Tool {
        tool: "NetworkManager",
        message: err.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    #[ignore = "needs NetworkManager on the system bus"]
    fn watches_the_live_bus() {
        let mut changes = watch().unwrap();
        std::thread::sleep(Duration::from_secs(1));
        // Still subscribed: the thread did not give up on the bus.
        assert_eq!(changes.try_recv(), Err(mpsc::error::TryRecvError::Empty));
    }

    #[test]
    fn maps_key_management() {
        assert_eq!(security("").unwrap().0, WifiSecurity::Open);
        assert_eq!(
            security("wpa-psk").unwrap(),
            (WifiSecurity::WpaPsk, Some("psk"))
        );
        assert_eq!(security("sae").unwrap().0, WifiSecurity::Sae);
        assert_eq!(
            security("none").unwrap(),
            (WifiSecurity::Wep, Some("wep-key0"))
        );
        assert_eq!(security("wpa-eap"), Err(WifiError::Enterprise));
    }

    #[test]
    fn join_settings_carry_the_password_in_the_security_setting() {
        let network = WifiNetwork {
            ssid: "Casa 5G".into(),
            security: WifiSecurity::Sae,
            password: "correct horse".into(),
            hidden: true,
        };
        let settings = join_settings(&network);
        assert_eq!(settings[WIRELESS]["ssid"], Value::from(&b"Casa 5G"[..]));
        assert_eq!(settings[WIRELESS]["hidden"], Value::from(true));
        assert_eq!(settings[SECURITY]["key-mgmt"], Value::from("sae"));
        assert_eq!(settings[SECURITY]["psk"], Value::from("correct horse"));

        let open = WifiNetwork {
            security: WifiSecurity::Open,
            password: String::new(),
            ..network
        };
        assert!(!join_settings(&open).contains_key(SECURITY));
    }
}
