//! The Nearby Connections BLE advertisement: how a Quick Share device
//! announces its endpoint over Bluetooth (service data of `0xFEF3`).
//!
//! Two layers. The medium layer (BLE v2):
//!
//! ```text
//! byte 0   version(3)=2 | socket version(3)=2 | fast(1) | second profile(1)
//! fast:    data length (1) | data | device token (2)
//! regular: service id hash (3) | data length (u32 BE) | data | device token (2)
//! ```
//!
//! The data is the Connections layer (v1):
//!
//! ```text
//! byte 0   version(3)=1 | PCP(5)
//! regular: service id hash (3)
//!          endpoint id (4) | info length (1) | endpoint info
//! regular: Bluetooth MAC (6, zeros when unknown) | UWB address length (1)
//!          [| UWB address] | flags (1, bit 0 = WebRTC connectable)
//! ```
//!
//! Quick Share uses the fast form (27 bytes, endpoint info cut to 17 bytes,
//! so no device name) when hidden, and the regular form with the full
//! endpoint info, which needs extended advertising, when visible to
//! everyone. Both checked against captures from Android 16.
//!
//! Receivers only learn the endpoint here and connect over Wi-Fi LAN with
//! the same endpoint id.

use uuid::Uuid;

/// `0000fef3-0000-1000-8000-00805f9b34fb`.
pub const NEARBY_SERVICE_UUID: Uuid = Uuid::from_u128(0x0000_fef3_0000_1000_8000_0080_5f9b_34fb);
pub const NEARBY_SERVICE_UUID16: u16 = 0xFEF3;

const MEDIUM_VERSION: u8 = 2;
const SOCKET_VERSION: u8 = 2;
const CONNECTIONS_VERSION: u8 = 1;
const FAST_FLAG: u8 = 1 << 1;
const MAX_FAST_INFO: usize = 17;
const MAX_INFO: usize = 131;
const MAC_LEN: usize = 6;

/// Which form an advertisement takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// Legacy-sized, no service id hash, short endpoint info.
    Fast,
    /// Extended advertising, full endpoint info.
    Regular,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NearbyAdvertisementError {
    #[error("advertisement ends early")]
    Truncated,
    #[error("unsupported medium version {medium} / socket version {socket}")]
    UnsupportedMedium { medium: u8, socket: u8 },
    #[error("unsupported Connections version {0}")]
    UnsupportedVersion(u8),
    #[error("endpoint info is {len} bytes, at most {max} allowed")]
    InfoTooLong { len: usize, max: usize },
}

/// A decoded Nearby BLE advertisement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NearbyAdvertisement {
    pub form: Form,
    /// PCP of the endpoint (3 = point-to-point for Quick Share).
    pub pcp: u8,
    /// `SHA-256(service id)[..3]`; absent in the fast form.
    pub service_id_hash: Option<[u8; 3]>,
    pub endpoint_id: [u8; 4],
    /// Opaque here; Quick Share puts its advertisement in it.
    pub endpoint_info: Vec<u8>,
    /// Bluetooth Classic address, in display order (`AA:BB:…` is
    /// `[0xAA, 0xBB, …]`): a peer connects over RFCOMM with it, no inquiry.
    /// Regular form only; `None` when absent or all zeros.
    pub bluetooth_mac: Option<[u8; MAC_LEN]>,
    pub device_token: [u8; 2],
}

impl NearbyAdvertisement {
    /// The fast form for `endpoint_id`; `endpoint_info` is cut to 17 bytes.
    #[must_use]
    pub fn fast(endpoint_id: [u8; 4], endpoint_info: &[u8]) -> Self {
        Self {
            form: Form::Fast,
            pcp: 3,
            service_id_hash: None,
            endpoint_id,
            endpoint_info: endpoint_info[..endpoint_info.len().min(MAX_FAST_INFO)].to_vec(),
            bluetooth_mac: None,
            device_token: random_token(),
        }
    }

    /// The regular form for `endpoint_id` in the service hashed as
    /// `service_id_hash`.
    ///
    /// # Errors
    /// `endpoint_info` is longer than 131 bytes.
    pub fn regular(
        service_id_hash: [u8; 3],
        endpoint_id: [u8; 4],
        endpoint_info: Vec<u8>,
    ) -> Result<Self, NearbyAdvertisementError> {
        if endpoint_info.len() > MAX_INFO {
            return Err(NearbyAdvertisementError::InfoTooLong {
                len: endpoint_info.len(),
                max: MAX_INFO,
            });
        }
        Ok(Self {
            form: Form::Regular,
            pcp: 3,
            service_id_hash: Some(service_id_hash),
            endpoint_id,
            endpoint_info,
            bluetooth_mac: None,
            device_token: random_token(),
        })
    }

    /// Announce the Bluetooth Classic address, so peers can connect over
    /// RFCOMM. Only the regular form carries it.
    #[must_use]
    pub const fn with_bluetooth_mac(mut self, mac: [u8; MAC_LEN]) -> Self {
        self.bluetooth_mac = Some(mac);
        self
    }

    /// The service data for `0xFEF3`.
    #[must_use]
    pub fn to_service_data(&self) -> Vec<u8> {
        let fast = self.form == Form::Fast;
        let info_len = u8::try_from(self.endpoint_info.len()).unwrap_or(u8::MAX);

        let mut data = vec![(CONNECTIONS_VERSION << 5) | (self.pcp & 0b1_1111)];
        if let (false, Some(hash)) = (fast, self.service_id_hash) {
            data.extend_from_slice(&hash);
        }
        data.extend_from_slice(&self.endpoint_id);
        data.push(info_len);
        data.extend_from_slice(&self.endpoint_info[..usize::from(info_len)]);
        if !fast {
            data.extend_from_slice(&self.bluetooth_mac.unwrap_or_default());
            data.push(0); // no UWB address
            data.push(0); // not WebRTC connectable
        }

        let mut out =
            vec![(MEDIUM_VERSION << 5) | (SOCKET_VERSION << 2) | if fast { FAST_FLAG } else { 0 }];
        if fast {
            out.push(u8::try_from(data.len()).unwrap_or(u8::MAX));
        } else {
            out.extend_from_slice(&self.service_id_hash.unwrap_or_default());
            out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(u32::MAX).to_be_bytes());
        }
        out.extend_from_slice(&data);
        out.extend_from_slice(&self.device_token);
        out
    }

    /// Decode the service data of `0xFEF3`.
    ///
    /// # Errors
    /// Truncated, or a version this build does not speak.
    pub fn parse(service_data: &[u8]) -> Result<Self, NearbyAdvertisementError> {
        let mut reader = Reader(service_data);
        let header = reader.byte()?;
        let (medium, socket) = (header >> 5, (header >> 2) & 0b111);
        if medium != MEDIUM_VERSION || socket != SOCKET_VERSION {
            return Err(NearbyAdvertisementError::UnsupportedMedium { medium, socket });
        }
        let form = if header & FAST_FLAG != 0 {
            Form::Fast
        } else {
            Form::Regular
        };

        let data = match form {
            Form::Fast => {
                let len = reader.byte()?;
                reader.take(usize::from(len))?
            }
            Form::Regular => {
                reader.array::<3>()?;
                let len = u32::from_be_bytes(reader.array()?);
                reader
                    .take(usize::try_from(len).map_err(|_| NearbyAdvertisementError::Truncated)?)?
            }
        };
        let device_token = reader.array().unwrap_or_default();

        let mut inner = Reader(data);
        let version_and_pcp = inner.byte()?;
        let version = version_and_pcp >> 5;
        if version != CONNECTIONS_VERSION {
            return Err(NearbyAdvertisementError::UnsupportedVersion(version));
        }
        let service_id_hash = match form {
            Form::Fast => None,
            Form::Regular => Some(inner.array()?),
        };
        let endpoint_id = inner.array()?;
        let info_len = usize::from(inner.byte()?);
        let max = if form == Form::Fast {
            MAX_FAST_INFO
        } else {
            MAX_INFO
        };
        if info_len > max {
            return Err(NearbyAdvertisementError::InfoTooLong { len: info_len, max });
        }
        let endpoint_info = inner.take(info_len)?.to_vec();
        // UWB and flags follow the MAC; nothing here needs them.
        let bluetooth_mac = match form {
            Form::Fast => None,
            Form::Regular => inner
                .array::<MAC_LEN>()
                .ok()
                .filter(|mac| *mac != [0; MAC_LEN]),
        };
        Ok(Self {
            form,
            pcp: version_and_pcp & 0b1_1111,
            service_id_hash,
            endpoint_id,
            endpoint_info,
            bluetooth_mac,
            device_token,
        })
    }
}

fn random_token() -> [u8; 2] {
    let mut token = [0; 2];
    rand::fill(&mut token);
    token
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    const fn take(&mut self, len: usize) -> Result<&'a [u8], NearbyAdvertisementError> {
        if self.0.len() < len {
            return Err(NearbyAdvertisementError::Truncated);
        }
        let (head, tail) = self.0.split_at(len);
        self.0 = tail;
        Ok(head)
    }

    fn byte(&mut self) -> Result<u8, NearbyAdvertisementError> {
        Ok(self.take(1)?[0])
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], NearbyAdvertisementError> {
        self.take(N)?
            .try_into()
            .map_err(|_| NearbyAdvertisementError::Truncated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hidden Android device (fast form), captured over the air.
    const FAST: [u8; 27] = [
        0x4a, 0x17, 0x23, 0x41, 0x49, 0x41, 0x52, 0x11, 0x34, 0xd5, 0x26, 0x1f, 0xbb, 0x63, 0x4d,
        0x67, 0x01, 0xe4, 0x54, 0x98, 0x51, 0x4d, 0x67, 0xe5, 0xb4, 0x39, 0xa6,
    ];

    #[test]
    fn parses_and_rebuilds_a_captured_fast_advertisement() {
        let ad = NearbyAdvertisement::parse(&FAST).unwrap();
        assert_eq!(ad.form, Form::Fast);
        assert_eq!(ad.pcp, 3);
        assert_eq!(&ad.endpoint_id, b"AIAR");
        assert_eq!(ad.endpoint_info.len(), 17);
        assert_eq!(ad.device_token, [0x39, 0xa6]);
        assert_eq!(ad.to_service_data(), FAST);
    }

    #[test]
    fn regular_round_trips_with_the_captured_layout() {
        let info: Vec<u8> = (0..37).collect();
        let ad = NearbyAdvertisement::regular([0xfc, 0x9f, 0x5e], *b"A545", info.clone()).unwrap();
        let data = ad.to_service_data();
        // Header 0x48, hash, then a 54-byte Connections advertisement, as
        // captured from a visible Android phone.
        assert_eq!(&data[..8], &[0x48, 0xfc, 0x9f, 0x5e, 0, 0, 0, 54]);
        assert_eq!(&data[8..12], &[0x23, 0xfc, 0x9f, 0x5e]);
        assert_eq!(data.len(), 8 + 54 + 2);
        let parsed = NearbyAdvertisement::parse(&data).unwrap();
        assert_eq!(parsed, ad);
        assert_eq!(parsed.endpoint_info, info);
    }

    #[test]
    fn rejects_other_versions_and_truncation() {
        assert!(matches!(
            NearbyAdvertisement::parse(&[0x2a, 0x00]),
            Err(NearbyAdvertisementError::UnsupportedMedium { medium: 1, .. })
        ));
        assert_eq!(
            NearbyAdvertisement::parse(&FAST[..10]),
            Err(NearbyAdvertisementError::Truncated)
        );
    }

    #[test]
    fn the_bluetooth_mac_round_trips_in_the_regular_form() {
        let mac = [0xAA, 0xBB, 0xCC, 0x11, 0x22, 0x33];
        let ad = NearbyAdvertisement::regular([0xfc, 0x9f, 0x5e], *b"A545", vec![7; 20])
            .unwrap()
            .with_bluetooth_mac(mac);
        let parsed = NearbyAdvertisement::parse(&ad.to_service_data()).unwrap();
        assert_eq!(parsed.bluetooth_mac, Some(mac));
        let without =
            NearbyAdvertisement::regular([0xfc, 0x9f, 0x5e], *b"A545", vec![7; 20]).unwrap();
        assert_eq!(
            NearbyAdvertisement::parse(&without.to_service_data())
                .unwrap()
                .bluetooth_mac,
            None
        );
    }
    #[test]
    fn fast_cuts_long_info() {
        let ad = NearbyAdvertisement::fast(*b"ABCD", &[7; 40]);
        assert_eq!(ad.endpoint_info.len(), 17);
        assert_eq!(ad.to_service_data().len(), 27);
    }
}
