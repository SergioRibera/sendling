//! The 4-digit PIN both devices show, derived from the UKEY2 auth token.

const HASH_MODULO: i32 = 9973;
const HASH_BASE_MULTIPLIER: i32 = 31;

/// `Σ byte_i · 31^i mod 9973` over the token's bytes read as signed Java
/// bytes, printed as 4 digits. Same as `TokenToFourDigitString` in Nearby.
#[must_use]
pub fn four_digit_pin(auth_token: &[u8]) -> String {
    let mut hash: i32 = 0;
    let mut multiplier: i32 = 1;
    for &byte in auth_token {
        hash = (hash + i32::from(byte.cast_signed()) * multiplier) % HASH_MODULO;
        multiplier = (multiplier * HASH_BASE_MULTIPLIER) % HASH_MODULO;
    }
    format!("{:04}", hash.abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        assert_eq!(four_digit_pin(&[]), "0000");
        assert_eq!(four_digit_pin(&[1]), "0001");
        // 1 + 2·31 = 63
        assert_eq!(four_digit_pin(&[1, 2]), "0063");
        // -1 (0xFF as a Java byte) → abs
        assert_eq!(four_digit_pin(&[0xFF]), "0001");
        assert_eq!(four_digit_pin(&[0x7F; 32]).len(), 4);
    }
}
