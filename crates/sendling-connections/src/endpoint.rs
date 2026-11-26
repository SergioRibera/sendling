use std::fmt;

/// The 4-character id an endpoint advertises and connects with.
///
/// Our ids are drawn from `[A-Z0-9]`, like Nearby's; ids read from peers are
/// kept as the raw 4 bytes they sent.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct EndpointId([u8; Self::LEN]);

impl EndpointId {
    pub const LEN: usize = 4;
    const ALPHABET: &[u8; 36] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

    #[must_use]
    pub fn random() -> Self {
        let mut raw = [0_u8; Self::LEN];
        rand::fill(&mut raw);
        Self(raw.map(|b| Self::ALPHABET[usize::from(b) % Self::ALPHABET.len()]))
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; Self::LEN] {
        &self.0
    }

    /// The id as the `string` field of the frames: the 4 bytes, lossily
    /// decoded when a peer sent non-UTF-8.
    #[must_use]
    pub fn to_wire_string(self) -> String {
        String::from_utf8_lossy(&self.0).into_owned()
    }
}

impl From<[u8; Self::LEN]> for EndpointId {
    fn from(raw: [u8; Self::LEN]) -> Self {
        Self(raw)
    }
}

impl TryFrom<&[u8]> for EndpointId {
    type Error = usize;

    /// Fails with the actual length when it is not 4.
    fn try_from(raw: &[u8]) -> Result<Self, Self::Error> {
        raw.try_into().map(Self).map_err(|_| raw.len())
    }
}

impl fmt::Display for EndpointId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(&self.0))
    }
}

impl fmt::Debug for EndpointId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EndpointId({self})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_ids_are_alphanumeric() {
        for _ in 0..64 {
            let id = EndpointId::random();
            assert!(id.as_bytes().iter().all(u8::is_ascii_alphanumeric));
            assert!(id.as_bytes().iter().all(|b| !b.is_ascii_lowercase()));
        }
    }
}
