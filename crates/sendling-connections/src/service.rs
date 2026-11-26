use std::fmt::Write as _;

use sha2::{Digest, Sha256};

/// A Nearby Connections service id: the namespace endpoints advertise in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceId(&'static str);

impl ServiceId {
    /// The service Quick Share advertises and discovers.
    pub const NEARBY_SHARING: Self = Self("NearbySharing");

    /// Bytes of `SHA-256(service id)` in the mDNS service type.
    const TYPE_HASH_LEN: usize = 6;
    /// Bytes of `SHA-256(service id)` inside every advertisement.
    pub const HASH_LEN: usize = 3;

    #[must_use]
    pub const fn new(id: &'static str) -> Self {
        Self(id)
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.0
    }

    /// The 3-byte hash carried in advertisements (`FC 9F 5E` for Quick Share).
    #[must_use]
    pub fn hash(self) -> [u8; Self::HASH_LEN] {
        let digest = Sha256::digest(self.0.as_bytes());
        let mut out = [0; Self::HASH_LEN];
        out.copy_from_slice(&digest[..Self::HASH_LEN]);
        out
    }

    /// The DNS-SD service type: `_` + upper-case hex of the first 6 hash
    /// bytes + `._tcp.local.` (`_FC9F5ED42C8A._tcp.local.` for Quick Share).
    #[must_use]
    pub fn mdns_service_type(self) -> String {
        let digest = Sha256::digest(self.0.as_bytes());
        let mut out = String::from("_");
        for byte in &digest[..Self::TYPE_HASH_LEN] {
            let _ = write!(out, "{byte:02X}");
        }
        out.push_str("._tcp.local.");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_share_constants() {
        assert_eq!(ServiceId::NEARBY_SHARING.hash(), [0xFC, 0x9F, 0x5E]);
        assert_eq!(
            ServiceId::NEARBY_SHARING.mdns_service_type(),
            "_FC9F5ED42C8A._tcp.local."
        );
    }
}
