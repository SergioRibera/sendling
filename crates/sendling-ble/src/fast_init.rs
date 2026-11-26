//! The Fast Initiation beacon: what a device that is about to share
//! broadcasts so nearby receivers wake up and become visible.
//!
//! Service data for the 16-bit UUID `0xFE2C`, 24 bytes:
//!
//! ```text
//! model id (3) FC 12 8E
//! meta     (1) version(3) | type(3) | uwb supported(1) | sender cert supported(1)
//! tx power (1) adjusted TX power, signed
//! uwb meta (1)
//! uwb addr (8)
//! salt     (1)
//! secret id hash (8)
//! flags    (1) require BT advertising(1) | self-only advertising(1) | unused(6)
//! ```
//!
//! Checked against what Android 16 (Play services 26.45) broadcasts when its
//! share sheet opens: `fc128e 01 42 00 0000000000000000 27 cf52b2dbc4e5413e 00`.

use uuid::Uuid;

/// `0000fe2c-0000-1000-8000-00805f9b34fb`.
pub const SERVICE_UUID: Uuid = Uuid::from_u128(0x0000_fe2c_0000_1000_8000_0080_5f9b_34fb);
/// The 16-bit form, as advertising data carries it (little-endian on air).
pub const SERVICE_UUID16: u16 = 0xFE2C;
pub const MODEL_ID: [u8; 3] = [0xFC, 0x12, 0x8E];

const LEN: usize = 24;
/// Older senders stop after the TX power byte.
const MIN_LEN: usize = 5;
const VERSION_SHIFT: u8 = 5;
const TYPE_SHIFT: u8 = 2;
const THREE_BITS: u8 = 0b111;
const UWB_BIT: u8 = 1 << 1;
const CERT_BIT: u8 = 1;
const REQUIRE_BT_BIT: u8 = 1 << 7;
const SELF_ONLY_BIT: u8 = 1 << 6;
/// What Android 16 reports; receivers estimate distance from it.
const DEFAULT_TX_POWER: i8 = 0x42;

/// Why the sender advertises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastInitType {
    /// The share sheet is open: receivers show a "device nearby is sharing"
    /// notification.
    Notify,
    /// Looking for receivers without bothering the user.
    Silent,
    /// A value this build does not know.
    Other(u8),
}

impl From<u8> for FastInitType {
    fn from(raw: u8) -> Self {
        match raw {
            0 => Self::Notify,
            1 => Self::Silent,
            other => Self::Other(other),
        }
    }
}

impl From<FastInitType> for u8 {
    fn from(kind: FastInitType) -> Self {
        match kind {
            FastInitType::Notify => 0,
            FastInitType::Silent => 1,
            FastInitType::Other(raw) => raw & THREE_BITS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FastInitError {
    #[error("service data is {0} bytes, at least {MIN_LEN} needed")]
    TooShort(usize),
    #[error("not a Quick Share model id: {0:02x?}")]
    WrongModel([u8; 3]),
}

/// A decoded Fast Initiation beacon.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per flag bit of the wire format"
)]
pub struct FastInit {
    pub version: u8,
    pub kind: FastInitType,
    pub uwb_supported: bool,
    pub sender_cert_supported: bool,
    pub adjusted_tx_power: i8,
    pub uwb_metadata: u8,
    pub uwb_address: [u8; 8],
    pub salt: u8,
    pub secret_id_hash: [u8; 8],
    pub require_bt_advertising: bool,
    pub self_only: bool,
}

impl FastInit {
    /// The beacon a sender without an account broadcasts: random salt and
    /// secret id hash, no UWB, no certificates.
    #[must_use]
    pub fn new(kind: FastInitType) -> Self {
        let mut secret_id_hash = [0; 8];
        rand::fill(&mut secret_id_hash);
        Self {
            version: 0,
            kind,
            uwb_supported: false,
            sender_cert_supported: false,
            adjusted_tx_power: DEFAULT_TX_POWER,
            uwb_metadata: 0,
            uwb_address: [0; 8],
            salt: rand::random(),
            secret_id_hash,
            require_bt_advertising: false,
            self_only: false,
        }
    }

    /// The service data for `0xFE2C`.
    #[must_use]
    pub fn to_service_data(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(LEN);
        out.extend_from_slice(&MODEL_ID);
        out.push(
            ((self.version & THREE_BITS) << VERSION_SHIFT)
                | ((u8::from(self.kind) & THREE_BITS) << TYPE_SHIFT)
                | if self.uwb_supported { UWB_BIT } else { 0 }
                | if self.sender_cert_supported {
                    CERT_BIT
                } else {
                    0
                },
        );
        out.push(self.adjusted_tx_power.cast_unsigned());
        out.push(self.uwb_metadata);
        out.extend_from_slice(&self.uwb_address);
        out.push(self.salt);
        out.extend_from_slice(&self.secret_id_hash);
        out.push(
            if self.require_bt_advertising {
                REQUIRE_BT_BIT
            } else {
                0
            } | if self.self_only { SELF_ONLY_BIT } else { 0 },
        );
        out
    }

    /// Decode the service data of `0xFE2C`. Fields past the TX power are
    /// optional: missing ones read as zero.
    ///
    /// # Errors
    /// Shorter than 5 bytes, or another model id.
    pub fn parse(data: &[u8]) -> Result<Self, FastInitError> {
        if data.len() < MIN_LEN {
            return Err(FastInitError::TooShort(data.len()));
        }
        let mut padded = [0_u8; LEN];
        let used = data.len().min(LEN);
        padded[..used].copy_from_slice(&data[..used]);
        let [m0, m1, m2, meta, tx, uwb_metadata, rest @ ..] = padded;
        if [m0, m1, m2] != MODEL_ID {
            return Err(FastInitError::WrongModel([m0, m1, m2]));
        }
        let (uwb_address, rest) = rest.split_at(8);
        let (&salt, rest) = rest.split_first().unwrap_or((&0, &[]));
        let (secret_id_hash, rest) = rest.split_at(8);
        let flags = rest.first().copied().unwrap_or_default();
        Ok(Self {
            version: (meta >> VERSION_SHIFT) & THREE_BITS,
            kind: FastInitType::from((meta >> TYPE_SHIFT) & THREE_BITS),
            uwb_supported: meta & UWB_BIT != 0,
            sender_cert_supported: meta & CERT_BIT != 0,
            adjusted_tx_power: tx.cast_signed(),
            uwb_metadata,
            uwb_address: uwb_address.try_into().unwrap_or_default(),
            salt,
            secret_id_hash: secret_id_hash.try_into().unwrap_or_default(),
            require_bt_advertising: flags & REQUIRE_BT_BIT != 0,
            self_only: flags & SELF_ONLY_BIT != 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Captured from a Lenovo tablet (Android 16) opening the share sheet.
    const ANDROID_NOTIFY: [u8; 24] = [
        0xfc, 0x12, 0x8e, 0x01, 0x42, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0x27, 0xcf, 0x52, 0xb2, 0xdb,
        0xc4, 0xe5, 0x41, 0x3e, 0x00,
    ];

    #[test]
    fn parses_what_android_sends() {
        let beacon = FastInit::parse(&ANDROID_NOTIFY).unwrap();
        assert_eq!(beacon.version, 0);
        assert_eq!(beacon.kind, FastInitType::Notify);
        assert!(beacon.sender_cert_supported);
        assert!(!beacon.uwb_supported);
        assert_eq!(beacon.adjusted_tx_power, 0x42);
        assert_eq!(beacon.salt, 0x27);
        assert_eq!(beacon.to_service_data(), ANDROID_NOTIFY);
    }

    #[test]
    fn round_trips_and_rejects_other_models() {
        let beacon = FastInit::new(FastInitType::Silent);
        let data = beacon.to_service_data();
        assert_eq!(data.len(), LEN);
        assert_eq!(FastInit::parse(&data).unwrap(), beacon);
        assert_eq!(
            FastInit::parse(&[1, 2, 3, 4, 5]),
            Err(FastInitError::WrongModel([1, 2, 3]))
        );
        assert_eq!(
            FastInit::parse(&[0xfc, 0x12]),
            Err(FastInitError::TooShort(2))
        );
    }

    #[test]
    fn short_beacons_are_padded() {
        let beacon = FastInit::parse(&[0xfc, 0x12, 0x8e, 0b0000_0100, 0xf0]).unwrap();
        assert_eq!(beacon.kind, FastInitType::Silent);
        assert_eq!(beacon.adjusted_tx_power, -16);
    }

    #[test]
    fn uuid_forms_agree() {
        assert_eq!(SERVICE_UUID.as_fields().0, u32::from(SERVICE_UUID16));
    }
}
