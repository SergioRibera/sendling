//! Wi-Fi networks a share carries: the name and security in the
//! introduction, the password in its own payload.

use sendling_proto::sharing::WifiCredentials;
use sendling_proto::sharing::wifi_credentials_metadata::SecurityType;

/// How a Wi-Fi network is secured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifiSecurity {
    Open,
    WpaPsk,
    Wep,
    /// WPA3 personal.
    Sae,
    Unknown,
}

impl From<i32> for WifiSecurity {
    fn from(value: i32) -> Self {
        match SecurityType::try_from(value) {
            Ok(SecurityType::Open) => Self::Open,
            Ok(SecurityType::WpaPsk) => Self::WpaPsk,
            Ok(SecurityType::Wep) => Self::Wep,
            Ok(SecurityType::Sae) => Self::Sae,
            Ok(SecurityType::UnknownSecurityType) | Err(_) => Self::Unknown,
        }
    }
}

/// A Wi-Fi network with its password.
#[derive(Clone, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    pub security: WifiSecurity,
    pub password: String,
    pub hidden: bool,
}

/// The password stays out of logs.
impl std::fmt::Debug for WifiNetwork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WifiNetwork")
            .field("ssid", &self.ssid)
            .field("security", &self.security)
            .field("hidden", &self.hidden)
            .finish_non_exhaustive()
    }
}

impl From<WifiSecurity> for SecurityType {
    fn from(security: WifiSecurity) -> Self {
        match security {
            WifiSecurity::Open => Self::Open,
            WifiSecurity::WpaPsk => Self::WpaPsk,
            WifiSecurity::Wep => Self::Wep,
            WifiSecurity::Sae => Self::Sae,
            WifiSecurity::Unknown => Self::UnknownSecurityType,
        }
    }
}

impl WifiNetwork {
    /// The payload that carries the password.
    pub(crate) fn credentials(&self) -> WifiCredentials {
        WifiCredentials {
            password: Some(self.password.clone()),
            hidden_ssid: Some(self.hidden),
        }
    }
}
