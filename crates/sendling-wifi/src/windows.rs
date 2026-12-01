//! The Native Wifi API (`wlanapi.dll`).
//!
//! The password comes from the saved profile (`WlanGetProfile` with
//! `WLAN_PROFILE_GET_PLAINTEXT_KEY`); joining saves a profile and connects
//! with it, as the Wi-Fi menu does.

use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
use windows::Win32::NetworkManagement::WiFi::{
    WLAN_CONNECTION_ATTRIBUTES, WLAN_CONNECTION_PARAMETERS, WLAN_INTERFACE_INFO_LIST,
    WLAN_PROFILE_GET_PLAINTEXT_KEY, WlanCloseHandle, WlanConnect, WlanEnumInterfaces,
    WlanFreeMemory, WlanGetProfile, WlanOpenHandle, WlanQueryInterface, WlanSetProfile,
    dot11_BSS_type_infrastructure, wlan_connection_mode_profile, wlan_interface_state_connected,
    wlan_intf_opcode_current_connection,
};
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR};

use super::{WifiError, WifiNetwork, WifiSecurity};

/// The Wi-Fi service, closed on drop.
struct Client(HANDLE);

impl Client {
    fn open() -> Result<Self, WifiError> {
        let mut negotiated = 0;
        let mut handle = HANDLE::default();
        // SAFETY: both out-pointers point at live locals.
        let status = unsafe { WlanOpenHandle(2, None, &raw mut negotiated, &raw mut handle) };
        check(status, "WlanOpenHandle")?;
        Ok(Self(handle))
    }

    /// The interfaces and whether each is connected.
    fn interfaces(&self) -> Result<Vec<(GUID, bool)>, WifiError> {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        // SAFETY: the handle is open; `list` receives memory the API owns.
        let status = unsafe { WlanEnumInterfaces(self.0, None, &raw mut list) };
        check(status, "WlanEnumInterfaces")?;
        // SAFETY: on success `list` points at a list of `dwNumberOfItems`
        // entries laid out from `InterfaceInfo`; it is freed below, after
        // the entries were copied out.
        let interfaces = unsafe {
            let count = (*list).dwNumberOfItems as usize;
            let first = (&raw const (*list).InterfaceInfo)
                .cast::<windows::Win32::NetworkManagement::WiFi::WLAN_INTERFACE_INFO>();
            let found = (0..count)
                .map(|index| {
                    let info = &*first.add(index);
                    (
                        info.InterfaceGuid,
                        info.isState == wlan_interface_state_connected,
                    )
                })
                .collect();
            WlanFreeMemory(list.cast());
            found
        };
        Ok(interfaces)
    }

    /// The connected interface, its SSID and its profile name.
    fn connection(&self) -> Result<Option<(GUID, String, String)>, WifiError> {
        for (guid, connected) in self.interfaces()? {
            if !connected {
                continue;
            }
            let mut size = 0;
            let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
            // SAFETY: the handle is open and `guid` names one of its
            // interfaces; `data` receives memory the API owns.
            let status = unsafe {
                WlanQueryInterface(
                    self.0,
                    &raw const guid,
                    wlan_intf_opcode_current_connection,
                    None,
                    &raw mut size,
                    &raw mut data,
                    None,
                )
            };
            if status != ERROR_SUCCESS.0 {
                continue;
            }
            // SAFETY: for this opcode `data` is a WLAN_CONNECTION_ATTRIBUTES,
            // copied out before it is freed.
            let (ssid, profile) = unsafe {
                let attributes = &*data.cast::<WLAN_CONNECTION_ATTRIBUTES>();
                let raw = &attributes.wlanAssociationAttributes.dot11Ssid;
                let len = (raw.uSSIDLength as usize).min(raw.ucSSID.len());
                let ssid = String::from_utf8_lossy(&raw.ucSSID[..len]).into_owned();
                let profile = wide(&attributes.strProfileName);
                WlanFreeMemory(data);
                (ssid, profile)
            };
            return Ok(Some((guid, ssid, profile)));
        }
        Ok(None)
    }

    /// The saved profile XML, with the key in clear when allowed.
    fn profile(&self, guid: &GUID, name: &str) -> Result<String, WifiError> {
        let mut xml = PWSTR::null();
        let mut flags = WLAN_PROFILE_GET_PLAINTEXT_KEY;
        // SAFETY: the handle is open, the name is a live wide string, and
        // `xml` receives memory the API owns.
        let status = unsafe {
            WlanGetProfile(
                self.0,
                guid,
                &HSTRING::from(name),
                None,
                &raw mut xml,
                Some(&raw mut flags),
                None,
            )
        };
        check(status, "WlanGetProfile")?;
        // SAFETY: on success `xml` is a NUL-terminated wide string, read
        // before it is freed.
        unsafe {
            let text = xml.to_string().unwrap_or_default();
            WlanFreeMemory(xml.0.cast());
            Ok(text)
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // SAFETY: the handle came from WlanOpenHandle and is closed once.
        unsafe { WlanCloseHandle(self.0, None) };
    }
}

pub(super) fn current_ssid() -> Result<Option<String>, WifiError> {
    Ok(Client::open()?.connection()?.map(|(_, ssid, _)| ssid))
}

pub(super) fn current() -> Result<WifiNetwork, WifiError> {
    let client = Client::open()?;
    let (guid, ssid, profile) = client.connection()?.ok_or(WifiError::NotConnected)?;
    let xml = client.profile(&guid, &profile)?;
    let security = security(
        tag(&xml, "authentication").unwrap_or_default(),
        tag(&xml, "encryption").unwrap_or_default(),
    )?;
    let password = if security == WifiSecurity::Open {
        String::new()
    } else if tag(&xml, "protected") == Some("true") {
        // Windows kept the key encrypted for this caller.
        return Err(WifiError::NoPassword);
    } else {
        tag(&xml, "keyMaterial")
            .map(unescape)
            .ok_or(WifiError::NoPassword)?
    };
    Ok(WifiNetwork {
        ssid,
        security,
        password,
        hidden: tag(&xml, "nonBroadcast") == Some("true"),
    })
}

pub(super) fn connect(network: &WifiNetwork) -> Result<(), WifiError> {
    let client = Client::open()?;
    let guid = client
        .interfaces()?
        .first()
        .map(|(guid, _)| *guid)
        .ok_or(WifiError::Unsupported)?;
    let xml = HSTRING::from(profile_xml(network));
    let mut reason = 0;
    // SAFETY: the handle is open, `guid` names one of its interfaces, the
    // XML is a live wide string and `reason` a live local.
    let status = unsafe {
        WlanSetProfile(
            client.0,
            &raw const guid,
            0,
            &xml,
            PCWSTR::null(),
            true,
            None,
            &raw mut reason,
        )
    };
    check(status, "WlanSetProfile")?;
    let name = HSTRING::from(network.ssid.as_str());
    let parameters = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_profile,
        strProfile: PCWSTR(name.as_ptr()),
        pDot11Ssid: std::ptr::null_mut(),
        pDesiredBssidList: std::ptr::null_mut(),
        dot11BssType: dot11_BSS_type_infrastructure,
        dwFlags: 0,
    };
    // SAFETY: the parameters and the profile name they point at outlive
    // the call.
    let status = unsafe { WlanConnect(client.0, &raw const guid, &raw const parameters, None) };
    check(status, "WlanConnect")
}

fn check(status: u32, call: &'static str) -> Result<(), WifiError> {
    if status == ERROR_SUCCESS.0 {
        Ok(())
    } else {
        Err(WifiError::Tool {
            tool: call,
            message: windows::core::Error::from_hresult(windows::core::HRESULT::from_win32(status))
                .message(),
        })
    }
}

fn wide(buffer: &[u16]) -> String {
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

/// The text of the first `<name>…</name>` in `xml`.
fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = xml.find(&open)? + open.len();
    let end = start + xml[start..].find(&close)?;
    Some(&xml[start..end])
}

fn security(authentication: &str, encryption: &str) -> Result<WifiSecurity, WifiError> {
    match (authentication, encryption) {
        ("open", "WEP") | ("shared", _) => Ok(WifiSecurity::Wep),
        ("open" | "OWE", _) => Ok(WifiSecurity::Open),
        ("WPAPSK" | "WPA2PSK", _) => Ok(WifiSecurity::WpaPsk),
        ("WPA3SAE", _) => Ok(WifiSecurity::Sae),
        _ => Err(WifiError::Enterprise),
    }
}

/// A profile for `network`, as the Wi-Fi menu would save it.
fn profile_xml(network: &WifiNetwork) -> String {
    let ssid = escape(&network.ssid);
    let (authentication, encryption, key_type) = match network.security {
        WifiSecurity::Open => ("open", "none", None),
        WifiSecurity::Wep => ("open", "WEP", Some("networkKey")),
        WifiSecurity::Sae => ("WPA3SAE", "AES", Some("passPhrase")),
        WifiSecurity::WpaPsk | WifiSecurity::Unknown => ("WPA2PSK", "AES", Some("passPhrase")),
    };
    let key = key_type.map_or_else(String::new, |key_type| {
        format!(
            "<sharedKey><keyType>{key_type}</keyType><protected>false</protected>\
             <keyMaterial>{}</keyMaterial></sharedKey>",
            escape(&network.password)
        )
    });
    format!(
        "<?xml version=\"1.0\"?>\
         <WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
         <name>{ssid}</name>\
         <SSIDConfig><SSID><name>{ssid}</name></SSID><nonBroadcast>{}</nonBroadcast></SSIDConfig>\
         <connectionType>ESS</connectionType><connectionMode>auto</connectionMode>\
         <MSM><security><authEncryption><authentication>{authentication}</authentication>\
         <encryption>{encryption}</encryption><useOneX>false</useOneX></authEncryption>{key}\
         </security></MSM></WLANProfile>",
        network.hidden
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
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
    fn reads_a_saved_profile() {
        let xml = "<authentication>WPA2PSK</authentication><encryption>AES</encryption>\
                   <protected>false</protected><keyMaterial>a&amp;b</keyMaterial>";
        assert_eq!(
            security(tag(xml, "authentication").unwrap(), "AES"),
            Ok(WifiSecurity::WpaPsk)
        );
        assert_eq!(
            tag(xml, "keyMaterial").map(unescape).as_deref(),
            Some("a&b")
        );
        assert_eq!(security("WPA2", "AES"), Err(WifiError::Enterprise));
    }

    #[test]
    fn writes_a_profile_with_escaped_values() {
        let xml = profile_xml(&WifiNetwork {
            ssid: "Tom & Jerry".into(),
            security: WifiSecurity::Sae,
            password: "<pw>".into(),
            hidden: true,
        });
        assert!(xml.contains("<name>Tom &amp; Jerry</name>"));
        assert!(xml.contains("<authentication>WPA3SAE</authentication>"));
        assert!(xml.contains("<keyMaterial>&lt;pw&gt;</keyMaterial>"));
        assert!(xml.contains("<nonBroadcast>true</nonBroadcast>"));
    }
}
