//! The D2D channel keyed by UKEY2: every frame after the handshake is a
//! signcrypted `SecureMessage` (AES-256-CBC + HMAC-SHA256) around a
//! `DeviceToDeviceMessage` carrying a per-direction sequence number.

use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use hmac::{Hmac, KeyInit, Mac};
use sendling_proto::Message;
use sendling_proto::securegcm::{DeviceToDeviceMessage, GcmMetadata, Type as GcmType};
use sendling_proto::securemessage::{EncScheme, Header, HeaderAndBody, SecureMessage, SigScheme};
use sha2::{Digest, Sha256};

use crate::handshake::hkdf_sha256;
use crate::{Role, Ukey2Error};

type Aes256CbcEnc = cbc::Encryptor<aes::Aes256>;
type Aes256CbcDec = cbc::Decryptor<aes::Aes256>;
type HmacSha256 = Hmac<Sha256>;

const KEY_LEN: usize = 32;
const IV_LEN: usize = 16;
/// `GcmMetadata.version` of every D2D message.
const GCM_VERSION: i32 = 1;

/// `SHA-256("D2D")`.
const D2D_SALT: [u8; 32] = [
    0x82, 0xAA, 0x55, 0xA0, 0xD3, 0x97, 0xF8, 0x83, 0x46, 0xCA, 0x1C, 0xEE, 0x8D, 0x39, 0x09, 0xB9,
    0x5F, 0x13, 0xFA, 0x7D, 0xEB, 0x1D, 0x4A, 0xB3, 0x83, 0x76, 0xB8, 0x25, 0x6D, 0xA8, 0x55, 0x10,
];
/// Salt of the SecureMessage sub-keys: `SHA-256("SecureMessage")`.
const SECURE_MESSAGE_SALT_INPUT: &[u8] = b"SecureMessage";
/// Purposes: `"ENC:"`/`"SIG:"` followed by the scheme number
/// (`AES_256_CBC` = 2, `HMAC_SHA256` = 1), as the binary builds them.
const ENCRYPTION_PURPOSE: &[u8] = b"ENC:2";
const SIGNATURE_PURPOSE: &[u8] = b"SIG:1";

/// Keys of one direction.
struct DirectionKeys {
    encryption: [u8; KEY_LEN],
    signature: [u8; KEY_LEN],
}

impl DirectionKeys {
    fn derive(next_secret: &[u8], purpose: &[u8]) -> Self {
        let direction: [u8; KEY_LEN] = hkdf_sha256(&D2D_SALT, next_secret, purpose);
        let salt = Sha256::digest(SECURE_MESSAGE_SALT_INPUT);
        Self {
            encryption: hkdf_sha256(&salt, &direction, ENCRYPTION_PURPOSE),
            signature: hkdf_sha256(&salt, &direction, SIGNATURE_PURPOSE),
        }
    }

    fn mac(&self) -> HmacSha256 {
        <HmacSha256 as KeyInit>::new_from_slice(&self.signature)
            .expect("invariant: HMAC accepts keys of any length")
    }
}

impl std::fmt::Debug for DirectionKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DirectionKeys(..)")
    }
}

/// An established D2D channel. Seals outgoing frames and opens incoming
/// ones, checking the sequence numbers of each direction.
///
/// The two directions share nothing, so [`D2dConnection::split`] hands them
/// to a reader and a writer that run concurrently.
#[derive(Debug)]
pub struct D2dConnection {
    sealer: D2dSealer,
    opener: D2dOpener,
}

/// Outgoing half of a [`D2dConnection`].
#[derive(Debug)]
pub struct D2dSealer {
    keys: DirectionKeys,
    sequence: i32,
}

/// Incoming half of a [`D2dConnection`].
#[derive(Debug)]
pub struct D2dOpener {
    keys: DirectionKeys,
    sequence: i32,
}

impl D2dConnection {
    pub(crate) fn from_next_secret(role: Role, next_secret: &[u8]) -> Self {
        let client = DirectionKeys::derive(next_secret, b"client");
        let server = DirectionKeys::derive(next_secret, b"server");
        let (encode, decode) = match role {
            Role::Initiator => (client, server),
            Role::Responder => (server, client),
        };
        Self {
            sealer: D2dSealer {
                keys: encode,
                sequence: 0,
            },
            opener: D2dOpener {
                keys: decode,
                sequence: 0,
            },
        }
    }

    /// See [`D2dSealer::seal`].
    #[must_use]
    pub fn seal(&mut self, payload: &[u8]) -> Vec<u8> {
        self.sealer.seal(payload)
    }

    /// See [`D2dOpener::open`].
    ///
    /// # Errors
    /// See [`D2dOpener::open`].
    pub fn open(&mut self, message: &[u8]) -> Result<Vec<u8>, Ukey2Error> {
        self.opener.open(message)
    }

    /// Separate the directions.
    #[must_use]
    pub const fn split(self) -> (D2dSealer, D2dOpener) {
        (self.sealer, self.opener)
    }
}

impl D2dSealer {
    /// Seal `payload` (a serialized `OfflineFrame`) into a `SecureMessage`.
    #[must_use]
    pub fn seal(&mut self, payload: &[u8]) -> Vec<u8> {
        // Sequence numbers start at 1: the counter is bumped before use.
        self.sequence = self.sequence.wrapping_add(1);
        let body = DeviceToDeviceMessage {
            message: Some(payload.to_vec()),
            sequence_number: Some(self.sequence),
        }
        .encode_to_vec();

        let mut iv = [0; IV_LEN];
        rand::fill(&mut iv);
        let ciphertext = Aes256CbcEnc::new(&self.keys.encryption.into(), &iv.into())
            .encrypt_padded_vec::<Pkcs7>(&body);

        let header_and_body = HeaderAndBody {
            header: Header {
                signature_scheme: SigScheme::HmacSha256.into(),
                encryption_scheme: EncScheme::Aes256Cbc.into(),
                verification_key_id: None,
                decryption_key_id: None,
                iv: Some(iv.to_vec()),
                public_metadata: Some(
                    GcmMetadata {
                        r#type: GcmType::DeviceToDeviceMessage.into(),
                        version: Some(GCM_VERSION),
                    }
                    .encode_to_vec(),
                ),
                associated_data_length: None,
            },
            body: ciphertext,
        }
        .encode_to_vec();

        let mut mac = self.keys.mac();
        mac.update(&header_and_body);
        SecureMessage {
            header_and_body,
            signature: mac.finalize().into_bytes().to_vec(),
        }
        .encode_to_vec()
    }
}

impl D2dOpener {
    /// Open a `SecureMessage` from the peer and return its payload.
    ///
    /// # Errors
    /// The signature does not verify, the schemes or metadata are not the
    /// D2D ones, the body does not decrypt, or the sequence number is not
    /// the next one expected.
    pub fn open(&mut self, message: &[u8]) -> Result<Vec<u8>, Ukey2Error> {
        let secure = SecureMessage::decode(message).map_err(Ukey2Error::decode("SecureMessage"))?;
        let mut mac = self.keys.mac();
        mac.update(&secure.header_and_body);
        mac.verify_slice(&secure.signature)
            .map_err(|_| Ukey2Error::BadSignature)?;

        let header_and_body = HeaderAndBody::decode(secure.header_and_body.as_slice())
            .map_err(Ukey2Error::decode("HeaderAndBody"))?;
        let header = header_and_body.header;
        if header.signature_scheme != i32::from(SigScheme::HmacSha256)
            || header.encryption_scheme != i32::from(EncScheme::Aes256Cbc)
        {
            return Err(Ukey2Error::UnsupportedScheme {
                signature: header.signature_scheme,
                encryption: header.encryption_scheme,
            });
        }
        check_metadata(header.public_metadata.as_deref())?;

        let iv: [u8; IV_LEN] = header
            .iv
            .as_deref()
            .and_then(|iv| iv.try_into().ok())
            .ok_or(Ukey2Error::BadCiphertext)?;
        let plaintext = Aes256CbcDec::new(&self.keys.encryption.into(), &iv.into())
            .decrypt_padded_vec::<Pkcs7>(&header_and_body.body)
            .map_err(|_| Ukey2Error::BadCiphertext)?;

        let d2d = DeviceToDeviceMessage::decode(plaintext.as_slice())
            .map_err(Ukey2Error::decode("DeviceToDeviceMessage"))?;
        let expected = self.sequence.wrapping_add(1);
        let actual = d2d.sequence_number.unwrap_or_default();
        if actual != expected {
            return Err(Ukey2Error::BadSequence { expected, actual });
        }
        self.sequence = expected;
        Ok(d2d.message.unwrap_or_default())
    }
}

fn check_metadata(metadata: Option<&[u8]>) -> Result<(), Ukey2Error> {
    let metadata = metadata.ok_or(Ukey2Error::MissingMetadata)?;
    let metadata = GcmMetadata::decode(metadata).map_err(Ukey2Error::decode("GcmMetadata"))?;
    let version = metadata.version.unwrap_or_default();
    if metadata.r#type != i32::from(GcmType::DeviceToDeviceMessage) || version != GCM_VERSION {
        return Err(Ukey2Error::BadMetadata {
            kind: metadata.r#type,
            version,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Initiator, Responder};

    fn pair() -> (D2dConnection, D2dConnection) {
        let (initiator, client_init) = Initiator::start();
        let (awaiting, server_init) = Responder.handle_client_init(&client_init).unwrap();
        let (finished, client) = initiator.handle_server_init(&server_init).unwrap();
        let server = awaiting.handle_client_finished(&finished).unwrap();
        (client.into_connection(), server.into_connection())
    }

    #[test]
    fn d2d_salt_is_sha256_of_d2d() {
        assert_eq!(Sha256::digest(b"D2D").as_slice(), D2D_SALT);
    }

    #[test]
    fn messages_flow_both_ways_in_order() {
        let (mut client, mut server) = pair();
        for i in 0..3_u8 {
            let sealed = client.seal(&[i; 40]);
            assert_eq!(server.open(&sealed).unwrap(), [i; 40]);
            let sealed = server.seal(&[i]);
            assert_eq!(client.open(&sealed).unwrap(), [i]);
        }
    }

    #[test]
    fn replayed_message_is_rejected() {
        let (mut client, mut server) = pair();
        let sealed = client.seal(b"hello");
        server.open(&sealed).unwrap();
        assert!(matches!(
            server.open(&sealed),
            Err(Ukey2Error::BadSequence {
                expected: 2,
                actual: 1
            })
        ));
    }

    #[test]
    fn own_messages_do_not_open_with_own_keys() {
        let (mut client, _) = pair();
        let sealed = client.seal(b"loop");
        assert!(matches!(
            client.open(&sealed),
            Err(Ukey2Error::BadSignature)
        ));
    }
}
