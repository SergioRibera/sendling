//! The Wi-Fi LAN advertisement: what an endpoint puts in its mDNS instance
//! name and TXT record.
//!
//! Instance name = URL-safe base64 (no padding) of
//! `version(3 bits) | pcp(5 bits)`, endpoint id (4), service id hash (3),
//! then optionally a UWB address (length-prefixed) and one flags byte whose
//! bit 0 says whether the endpoint accepts WebRTC. TXT `n` = URL-safe base64
//! of the endpoint info (at most 131 bytes).

use base64::Engine as _;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

use crate::{EndpointId, ServiceId};

/// Nearby encodes with `absl::WebSafeBase64Escape` (no padding); accept
/// padded input too, other implementations emit it.
pub(crate) const WEB_SAFE: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

const VERSION_V1: u8 = 1;
const VERSION_SHIFT: u8 = 5;
const VERSION_MASK: u8 = 0b1110_0000;
const PCP_MASK: u8 = 0b0001_1111;
/// version/pcp + endpoint id + hash + UWB length. Nearby rejects shorter.
const MIN_LEN: usize = 1 + EndpointId::LEN + ServiceId::HASH_LEN + 1;
const MAX_ENDPOINT_INFO_LEN: usize = 131;
/// TXT key of the endpoint info.
#[cfg_attr(
    not(feature = "mdns"),
    expect(dead_code, reason = "read by the mdns module")
)]
pub(crate) const TXT_ENDPOINT_INFO: &str = "n";

/// Pre-connection protocol: the topology the service runs. Quick Share uses
/// point-to-point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Pcp {
    P2pStar = 1,
    P2pCluster = 2,
    P2pPointToPoint = 3,
}

impl TryFrom<u8> for Pcp {
    type Error = ServiceInfoError;

    fn try_from(raw: u8) -> Result<Self, Self::Error> {
        match raw {
            1 => Ok(Self::P2pStar),
            2 => Ok(Self::P2pCluster),
            3 => Ok(Self::P2pPointToPoint),
            other => Err(ServiceInfoError::UnknownPcp(other)),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ServiceInfoError {
    #[error("instance name is not URL-safe base64")]
    NotBase64(#[source] base64::DecodeError),
    #[error("instance name decodes to {0} bytes, expected at least {MIN_LEN}")]
    TooShort(usize),
    #[error("unsupported advertisement version {0}")]
    UnsupportedVersion(u8),
    #[error("unknown PCP {0}")]
    UnknownPcp(u8),
    #[error("endpoint info is {0} bytes, at most {MAX_ENDPOINT_INFO_LEN} allowed")]
    EndpointInfoTooLong(usize),
    #[error("TXT endpoint info is not URL-safe base64")]
    EndpointInfoNotBase64(#[source] base64::DecodeError),
}

/// A decoded Wi-Fi LAN advertisement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiLanServiceInfo {
    pub pcp: Pcp,
    pub endpoint_id: EndpointId,
    pub service_id_hash: [u8; ServiceId::HASH_LEN],
    pub endpoint_info: Vec<u8>,
}

impl WifiLanServiceInfo {
    /// The advertisement of `service`, point-to-point.
    ///
    /// # Errors
    /// `endpoint_info` is longer than the 131 bytes Nearby accepts.
    pub fn new(
        service: ServiceId,
        endpoint_id: EndpointId,
        endpoint_info: Vec<u8>,
    ) -> Result<Self, ServiceInfoError> {
        if endpoint_info.len() > MAX_ENDPOINT_INFO_LEN {
            return Err(ServiceInfoError::EndpointInfoTooLong(endpoint_info.len()));
        }
        Ok(Self {
            pcp: Pcp::P2pPointToPoint,
            endpoint_id,
            service_id_hash: service.hash(),
            endpoint_info,
        })
    }

    /// The mDNS instance name. Written with an empty UWB address and a flags
    /// byte saying "no WebRTC", as Nearby does when WebRTC state is known.
    #[must_use]
    pub fn instance_name(&self) -> String {
        let mut raw = Vec::with_capacity(MIN_LEN + 1);
        raw.push((VERSION_V1 << VERSION_SHIFT) | (self.pcp as u8 & PCP_MASK));
        raw.extend_from_slice(self.endpoint_id.as_bytes());
        raw.extend_from_slice(&self.service_id_hash);
        raw.push(0); // UWB address length
        raw.push(0); // flags: WebRTC not connectable
        WEB_SAFE.encode(raw)
    }

    /// The TXT `n` value.
    #[must_use]
    pub fn txt_endpoint_info(&self) -> String {
        WEB_SAFE.encode(&self.endpoint_info)
    }

    /// Decode an advertisement from its instance name and TXT `n` value.
    ///
    /// # Errors
    /// Either part is not valid base64, the name is too short, or the
    /// version, PCP or endpoint info length is not one Nearby accepts.
    pub fn parse(
        instance_name: &str,
        txt_endpoint_info: Option<&str>,
    ) -> Result<Self, ServiceInfoError> {
        let raw = WEB_SAFE
            .decode(instance_name)
            .map_err(ServiceInfoError::NotBase64)?;
        // The UWB length byte is optional when nothing follows it.
        let [first, id @ ..] = raw.as_slice() else {
            return Err(ServiceInfoError::TooShort(raw.len()));
        };
        if raw.len() < MIN_LEN - 1 {
            return Err(ServiceInfoError::TooShort(raw.len()));
        }
        let version = (first & VERSION_MASK) >> VERSION_SHIFT;
        if version != VERSION_V1 {
            return Err(ServiceInfoError::UnsupportedVersion(version));
        }
        let pcp = Pcp::try_from(first & PCP_MASK)?;
        let (endpoint_id, rest) = id.split_at(EndpointId::LEN);
        let endpoint_id =
            EndpointId::try_from(endpoint_id).map_err(|_| ServiceInfoError::TooShort(raw.len()))?;
        let service_id_hash: [u8; ServiceId::HASH_LEN] = rest
            .get(..ServiceId::HASH_LEN)
            .and_then(|hash| hash.try_into().ok())
            .ok_or(ServiceInfoError::TooShort(raw.len()))?;

        let endpoint_info = match txt_endpoint_info {
            Some(txt) => WEB_SAFE
                .decode(txt)
                .map_err(ServiceInfoError::EndpointInfoNotBase64)?,
            None => Vec::new(),
        };
        if endpoint_info.len() > MAX_ENDPOINT_INFO_LEN {
            return Err(ServiceInfoError::EndpointInfoTooLong(endpoint_info.len()));
        }
        Ok(Self {
            pcp,
            endpoint_id,
            service_id_hash,
            endpoint_info,
        })
    }

    /// Whether this advertisement belongs to `service`.
    #[must_use]
    pub fn is_for(&self, service: ServiceId) -> bool {
        self.service_id_hash == service.hash()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let info = WifiLanServiceInfo::new(
            ServiceId::NEARBY_SHARING,
            EndpointId::from(*b"AB12"),
            vec![6, 1, 2, 3],
        )
        .unwrap();
        let name = info.instance_name();
        // 0x23 = version 1, point-to-point.
        assert_eq!(
            WEB_SAFE.decode(&name).unwrap()[..8],
            [0x23, b'A', b'B', b'1', b'2', 0xFC, 0x9F, 0x5E]
        );
        let parsed = WifiLanServiceInfo::parse(&name, Some(&info.txt_endpoint_info())).unwrap();
        assert_eq!(parsed, info);
        assert!(parsed.is_for(ServiceId::NEARBY_SHARING));
    }

    #[test]
    fn rejects_unknown_versions_and_short_names() {
        assert!(matches!(
            WifiLanServiceInfo::parse(&WEB_SAFE.encode([0x43, 1, 2, 3, 4, 5, 6, 7, 0]), None),
            Err(ServiceInfoError::UnsupportedVersion(2))
        ));
        assert!(matches!(
            WifiLanServiceInfo::parse(&WEB_SAFE.encode([0x23, 1, 2]), None),
            Err(ServiceInfoError::TooShort(3))
        ));
    }
}
