//! The BLE v2 advertisement header: what a device that serves its
//! advertisement from a GATT characteristic puts in the `0xFEF3` service
//! data instead of the advertisement itself. Quick Share on desktops
//! announces itself this way.
//!
//! ```text
//! byte 0   version(3)=2 | extended advertising(1) | slots(4)
//!          service id bloom filter (10) | advertisement hash (4) | [PSM (2, BE)]
//! ```
//!
//! The endpoint id and info are only in the GATT characteristic, which
//! this crate does not read: transfers go over Wi-Fi LAN, where mDNS names
//! the endpoint anyway. The header says who is nearby and which services
//! they offer.

use crate::nearby::NearbyAdvertisementError;

const VERSION: u8 = 2;
const BLOOM_FILTER_LEN: usize = 10;
const BLOOM_FILTER_BITS: usize = BLOOM_FILTER_LEN * 8;
const HASH_COUNT: i32 = 5;

/// A decoded BLE v2 advertisement header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvertisementHeader {
    /// The device can also advertise with extended advertising.
    pub extended: bool,
    /// Advertisements served from the GATT characteristic.
    pub slots: u8,
    pub service_id_bloom_filter: [u8; BLOOM_FILTER_LEN],
    /// Changes whenever the advertisement behind the header changes.
    pub advertisement_hash: [u8; 4],
    /// L2CAP channel for reading the advertisement; 0 when absent.
    pub psm: u16,
}

impl AdvertisementHeader {
    /// Decode the service data of `0xFEF3`.
    ///
    /// # Errors
    /// Shorter than a header, or another version.
    pub fn parse(service_data: &[u8]) -> Result<Self, NearbyAdvertisementError> {
        let (&first, rest) = service_data
            .split_first()
            .ok_or(NearbyAdvertisementError::Truncated)?;
        let version = first >> 5;
        if version != VERSION {
            return Err(NearbyAdvertisementError::UnsupportedVersion(version));
        }
        let (bloom, rest) = rest
            .split_first_chunk::<BLOOM_FILTER_LEN>()
            .ok_or(NearbyAdvertisementError::Truncated)?;
        let (hash, rest) = rest
            .split_first_chunk::<4>()
            .ok_or(NearbyAdvertisementError::Truncated)?;
        let psm = rest
            .first_chunk::<2>()
            .map_or(0, |psm| u16::from_be_bytes(*psm));
        Ok(Self {
            extended: first & 0b1_0000 != 0,
            slots: first & 0b1111,
            service_id_bloom_filter: *bloom,
            advertisement_hash: *hash,
            psm,
        })
    }

    /// Whether the device may offer `service_id` (`"NearbySharing"` for
    /// Quick Share). A bloom filter: `false` is certain, `true` is not.
    #[must_use]
    pub fn may_offer(&self, service_id: &str) -> bool {
        bloom_positions(service_id).all(|position| {
            self.service_id_bloom_filter
                .get(position / 8)
                .is_some_and(|byte| byte >> (position % 8) & 1 == 1)
        })
    }
}

/// The bits `service_id` sets: double hashing over the low 64 bits of
/// `MurmurHash3_x64_128`, as Nearby Connections does.
fn bloom_positions(service_id: &str) -> impl Iterator<Item = usize> {
    let (low, _) = murmur3_x64_128(service_id.as_bytes());
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "the two 32-bit halves are reinterpreted as i32, as Nearby does"
    )]
    let (first, second) = (low as u32 as i32, (low >> 32) as u32 as i32);
    (1..=HASH_COUNT).map(move |round| {
        let combined = first.wrapping_add(round.wrapping_mul(second));
        // Negative hashes have every bit flipped.
        let positive = if combined < 0 { !combined } else { combined };
        usize::try_from(positive).unwrap_or_default() % BLOOM_FILTER_BITS
    })
}

/// `MurmurHash3_x64_128` with seed 0: `(h1, h2)`.
fn murmur3_x64_128(data: &[u8]) -> (u64, u64) {
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;

    let mix1 = |k: u64| k.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
    let mix2 = |k: u64| k.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
    let word = |bytes: &[u8]| {
        bytes
            .iter()
            .rev()
            .fold(0_u64, |word, &byte| (word << 8) | u64::from(byte))
    };

    let (mut h1, mut h2) = (0_u64, 0_u64);
    let mut blocks = data.chunks_exact(16);
    for block in &mut blocks {
        let (k1, k2) = block.split_at(8);
        h1 ^= mix1(word(k1));
        h1 = h1
            .rotate_left(27)
            .wrapping_add(h2)
            .wrapping_mul(5)
            .wrapping_add(0x52dc_e729);
        h2 ^= mix2(word(k2));
        h2 = h2
            .rotate_left(31)
            .wrapping_add(h1)
            .wrapping_mul(5)
            .wrapping_add(0x3849_5ab5);
    }
    let tail = blocks.remainder();
    if tail.len() > 8 {
        h2 ^= mix2(word(&tail[8..]));
    }
    if !tail.is_empty() {
        h1 ^= mix1(word(&tail[..tail.len().min(8)]));
    }

    let len = data.len() as u64;
    h1 ^= len;
    h2 ^= len;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    h1 = fmix(h1);
    h2 = fmix(h2);
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    (h1, h2)
}

const fn fmix(mut k: u64) -> u64 {
    k ^= k >> 33;
    k = k.wrapping_mul(0xff51_afd7_ed55_8ccd);
    k ^= k >> 33;
    k = k.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    k ^ (k >> 33)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A desktop Quick Share device, captured over the air.
    const CAPTURED: [u8; 17] = [
        0x41, 0x20, 0x02, 0x02, 0x11, 0x12, 0x00, 0x08, 0x03, 0x00, 0x00, 0x15, 0x7e, 0x4a, 0x8b,
        0x00, 0x00,
    ];

    #[test]
    fn murmur3_matches_the_reference() {
        assert_eq!(murmur3_x64_128(b""), (0, 0));
        assert_eq!(
            murmur3_x64_128(b"hello"),
            (0xcbd8_a7b3_41bd_9b02, 0x5b1e_906a_48ae_1d19)
        );
        assert_eq!(
            murmur3_x64_128(b"NearbySharing"),
            (0x7985_79c2_52d5_fe64, 0x94d2_c58b_cc87_064a)
        );
        // A block, then a short tail and a tail past 8 bytes.
        assert_eq!(
            murmur3_x64_128(b"0123456789abcdefXYZ"),
            (0x99d3_7502_6c4a_901d, 0x4e69_e256_eaf8_9cf3)
        );
        assert_eq!(
            murmur3_x64_128(b"0123456789abcdef0123456789"),
            (0x849a_0242_3668_b6cc, 0x6bd3_03df_48d1_50af)
        );
    }

    #[test]
    fn parses_a_captured_header_that_offers_quick_share() {
        let header = AdvertisementHeader::parse(&CAPTURED).unwrap();
        assert!(!header.extended);
        assert_eq!(header.slots, 1);
        assert_eq!(header.advertisement_hash, [0x15, 0x7e, 0x4a, 0x8b]);
        assert_eq!(header.psm, 0);
        assert!(header.may_offer("NearbySharing"));
        assert!(!header.may_offer("NotQuickShare"));
    }

    #[test]
    fn rejects_short_or_other_versions() {
        assert_eq!(
            AdvertisementHeader::parse(&CAPTURED[..10]),
            Err(NearbyAdvertisementError::Truncated)
        );
        assert_eq!(
            AdvertisementHeader::parse(&[0x21; 17]),
            Err(NearbyAdvertisementError::UnsupportedVersion(1))
        );
    }
}
