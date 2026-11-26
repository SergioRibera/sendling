//! The Quick Share endpoint info.
//!
//! Byte 0: `version(3) | hidden(1) | device type(3) | reserved(1)`, where
//! `hidden` = 1 means no device name follows. Then a 2-byte salt and a
//! 14-byte encrypted metadata key (random without an account), then
//! `len(1) | name` when visible, then TLVs: vendor id (type 2) and
//! capabilities (type 3).

const VERSION: u8 = 0;
const VERSION_SHIFT: u8 = 5;
const VERSION_MASK: u8 = 0b111;
const HIDDEN_BIT: u8 = 1 << 4;
const DEVICE_TYPE_SHIFT: u8 = 1;
const DEVICE_TYPE_MASK: u8 = 0b111;
const SALT_LEN: usize = 2;
const METADATA_KEY_LEN: usize = 14;
const MIN_LEN: usize = 1 + SALT_LEN + METADATA_KEY_LEN;
const TLV_VENDOR_ID: u8 = 2;
/// Device names longer than this would push the endpoint info past the
/// 131 bytes Wi-Fi LAN allows.
const MAX_NAME_LEN: usize = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DeviceType {
    Unknown = 0,
    Phone = 1,
    Tablet = 2,
    Laptop = 3,
    Car = 4,
    Foldable = 5,
    Xr = 6,
}

impl From<u8> for DeviceType {
    fn from(raw: u8) -> Self {
        match raw {
            1 => Self::Phone,
            2 => Self::Tablet,
            3 => Self::Laptop,
            4 => Self::Car,
            5 => Self::Foldable,
            6 => Self::Xr,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AdvertisementError {
    #[error("endpoint info is {0} bytes, at least {MIN_LEN} needed")]
    TooShort(usize),
    #[error("unsupported advertisement version {0}")]
    UnsupportedVersion(u8),
    #[error("device name length does not match the endpoint info")]
    BadName,
    #[error("device name is {0} bytes, at most {MAX_NAME_LEN} allowed")]
    NameTooLong(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advertisement {
    pub device_type: DeviceType,
    /// `None` for a hidden (contacts-only) advertisement.
    pub name: Option<String>,
    pub salt: [u8; SALT_LEN],
    pub encrypted_metadata_key: [u8; METADATA_KEY_LEN],
    /// Non-zero for vendor builds (1 = Samsung).
    pub vendor_id: u8,
}

impl Advertisement {
    /// A visible advertisement with random salt and key, as Quick Share
    /// sends without an account.
    ///
    /// # Errors
    /// `name` is longer than 96 bytes.
    pub fn visible(name: &str, device_type: DeviceType) -> Result<Self, AdvertisementError> {
        if name.len() > MAX_NAME_LEN {
            return Err(AdvertisementError::NameTooLong(name.len()));
        }
        let mut salt = [0; SALT_LEN];
        let mut encrypted_metadata_key = [0; METADATA_KEY_LEN];
        rand::fill(&mut salt);
        rand::fill(&mut encrypted_metadata_key);
        Ok(Self {
            device_type,
            name: Some(name.to_owned()),
            salt,
            encrypted_metadata_key,
            vendor_id: 0,
        })
    }

    #[must_use]
    pub fn to_endpoint_info(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(MIN_LEN + 1 + self.name.as_ref().map_or(0, String::len));
        let hidden = if self.name.is_some() { 0 } else { HIDDEN_BIT };
        out.push(
            (VERSION << VERSION_SHIFT)
                | hidden
                | ((self.device_type as u8 & DEVICE_TYPE_MASK) << DEVICE_TYPE_SHIFT),
        );
        out.extend_from_slice(&self.salt);
        out.extend_from_slice(&self.encrypted_metadata_key);
        if let Some(name) = &self.name {
            // `visible` bounds the length; parsed names are at most 255.
            out.push(u8::try_from(name.len()).unwrap_or(u8::MAX));
            out.extend_from_slice(name.as_bytes());
        }
        if self.vendor_id != 0 {
            out.extend_from_slice(&[TLV_VENDOR_ID, 1, self.vendor_id]);
        }
        out
    }

    /// Decode a peer's endpoint info. Unknown TLVs are skipped.
    ///
    /// # Errors
    /// Too short, an unknown version, or a name length that overruns.
    pub fn parse(info: &[u8]) -> Result<Self, AdvertisementError> {
        let Some((&first, rest)) = info.split_first() else {
            return Err(AdvertisementError::TooShort(0));
        };
        if info.len() < MIN_LEN {
            return Err(AdvertisementError::TooShort(info.len()));
        }
        let version = (first >> VERSION_SHIFT) & VERSION_MASK;
        if version > 1 {
            return Err(AdvertisementError::UnsupportedVersion(version));
        }
        let (salt, rest) = rest.split_at(SALT_LEN);
        let (key, mut rest) = rest.split_at(METADATA_KEY_LEN);

        let name = if first & HIDDEN_BIT == 0 {
            let (&len, after) = rest.split_first().ok_or(AdvertisementError::BadName)?;
            let len = usize::from(len);
            if len == 0 || after.len() < len {
                return Err(AdvertisementError::BadName);
            }
            let (name, after) = after.split_at(len);
            rest = after;
            Some(String::from_utf8_lossy(name).into_owned())
        } else {
            None
        };

        let mut vendor_id = 0;
        while let [kind, len, tail @ ..] = rest {
            let len = usize::from(*len);
            let Some(value) = tail.get(..len) else { break };
            if *kind == TLV_VENDOR_ID && len == 1 {
                vendor_id = value[0];
            }
            rest = &tail[len..];
        }

        Ok(Self {
            device_type: DeviceType::from((first >> DEVICE_TYPE_SHIFT) & DEVICE_TYPE_MASK),
            name,
            salt: salt
                .try_into()
                .map_err(|_| AdvertisementError::TooShort(info.len()))?,
            encrypted_metadata_key: key
                .try_into()
                .map_err(|_| AdvertisementError::TooShort(info.len()))?,
            vendor_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let ad = Advertisement::visible("Sergio's laptop", DeviceType::Laptop).unwrap();
        let info = ad.to_endpoint_info();
        assert_eq!(info[0], 0b0000_0110);
        assert_eq!(Advertisement::parse(&info).unwrap(), ad);
    }

    #[test]
    fn hidden_has_no_name_and_tlvs_are_read() {
        let mut info = vec![HIDDEN_BIT | (1 << 1)];
        info.extend_from_slice(&[0; SALT_LEN + METADATA_KEY_LEN]);
        info.extend_from_slice(&[3, 1, 1, TLV_VENDOR_ID, 1, 1]);
        let ad = Advertisement::parse(&info).unwrap();
        assert_eq!(
            (ad.name, ad.device_type, ad.vendor_id),
            (None, DeviceType::Phone, 1)
        );
    }

    #[test]
    fn overrunning_name_is_rejected() {
        let mut info = vec![0];
        info.extend_from_slice(&[0; SALT_LEN + METADATA_KEY_LEN]);
        info.extend_from_slice(&[10, b'a']);
        assert!(matches!(
            Advertisement::parse(&info),
            Err(AdvertisementError::BadName)
        ));
    }
}
