//! P-256 keys in UKEY2's `GenericPublicKey` encoding.

use p256::PublicKey;
use sendling_proto::securemessage::{EcP256PublicKey, GenericPublicKey, PublicKeyType};

use crate::Ukey2Error;

const COORDINATE_LEN: usize = 32;
const UNCOMPRESSED_TAG: u8 = 0x04;
const UNCOMPRESSED_LEN: usize = 1 + 2 * COORDINATE_LEN;

/// Encode `key` the way the Java implementation does: each coordinate is a
/// `BigInteger.toByteArray()`, so a coordinate whose top bit is set gets a
/// leading zero byte. The C++ and Java parsers accept both forms; matching
/// Java keeps the commitment bytes identical to what Android produces.
pub(crate) fn encode_public_key(key: &PublicKey) -> GenericPublicKey {
    // P-256 does not compress by default: `04 ‖ x ‖ y`.
    let sec1 = key.to_sec1_bytes();
    let (x, y) = sec1
        .get(1..)
        .filter(|_| sec1.len() == UNCOMPRESSED_LEN)
        .map(|xy| xy.split_at(COORDINATE_LEN))
        .expect("invariant: P-256 public keys encode uncompressed");
    GenericPublicKey {
        r#type: PublicKeyType::EcP256.into(),
        ec_p256_public_key: Some(EcP256PublicKey {
            x: signed_big_endian(x),
            y: signed_big_endian(y),
        }),
        rsa2048_public_key: None,
        dh2048_public_key: None,
    }
}

pub(crate) fn decode_public_key(key: &GenericPublicKey) -> Result<PublicKey, Ukey2Error> {
    if key.r#type != i32::from(PublicKeyType::EcP256) {
        return Err(Ukey2Error::BadPublicKey("not an EC P-256 key"));
    }
    let ec = key
        .ec_p256_public_key
        .as_ref()
        .ok_or(Ukey2Error::BadPublicKey("missing ec_p256_public_key"))?;
    let x = unsigned_coordinate(&ec.x)?;
    let y = unsigned_coordinate(&ec.y)?;
    let sec1 = [&[UNCOMPRESSED_TAG][..], &x, &y].concat();
    PublicKey::from_sec1_bytes(&sec1)
        .map_err(|_| Ukey2Error::BadPublicKey("point is not on the curve"))
}

fn signed_big_endian(coordinate: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(COORDINATE_LEN + 1);
    if coordinate.first().is_some_and(|b| b & 0x80 != 0) {
        out.push(0);
    }
    out.extend_from_slice(coordinate);
    out
}

/// Accept any two's-complement big-endian encoding of a non-negative
/// coordinate: shorter than 32 bytes (leading zeros dropped) or with
/// extra leading zero bytes.
fn unsigned_coordinate(bytes: &[u8]) -> Result<[u8; COORDINATE_LEN], Ukey2Error> {
    let start = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len());
    let significant = &bytes[start..];
    if significant.len() > COORDINATE_LEN {
        return Err(Ukey2Error::BadPublicKey("coordinate longer than 32 bytes"));
    }
    let mut out = [0; COORDINATE_LEN];
    out[COORDINATE_LEN - significant.len()..].copy_from_slice(significant);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdh::EphemeralSecret;
    use p256::elliptic_curve::Generate;

    #[test]
    fn public_key_round_trips() {
        for _ in 0..32 {
            let secret = EphemeralSecret::generate_from_rng(&mut rand::rng());
            let public = secret.public_key();
            let encoded = encode_public_key(&public);
            let ec = encoded.ec_p256_public_key.as_ref().unwrap();
            assert!(ec.x.len() == 32 || (ec.x.len() == 33 && ec.x[0] == 0));
            assert_eq!(decode_public_key(&encoded).unwrap(), public);
        }
    }

    #[test]
    fn short_coordinates_are_left_padded() {
        assert_eq!(unsigned_coordinate(&[1, 2]).unwrap()[30..], [1, 2]);
        assert!(unsigned_coordinate(&[1; 33]).is_err());
        assert_eq!(unsigned_coordinate(&[0; 40]).unwrap(), [0; 32]);
    }
}
