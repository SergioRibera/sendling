//! The three-message UKEY2 handshake, as typestates: each step consumes the
//! previous state, so a message can only be handled once and in order.

use hkdf::Hkdf;
use p256::ecdh::EphemeralSecret;
use p256::elliptic_curve::Generate;
use sendling_proto::Message;
use sendling_proto::securegcm::{
    Ukey2ClientFinished, Ukey2ClientInit, Ukey2HandshakeCipher, Ukey2Message, Ukey2ServerInit,
    ukey2_client_init::CipherCommitment, ukey2_message,
};
use sendling_proto::securemessage::GenericPublicKey;
use sha2::{Digest, Sha256, Sha512};
use subtle::ConstantTimeEq;

use crate::keys::{decode_public_key, encode_public_key};
use crate::{D2dConnection, NEXT_PROTOCOL, Ukey2Error};

const VERSION: i32 = 1;
const RANDOM_LEN: usize = 32;
/// Quick Share asks for 32 bytes of verification string; the PIN and the
/// Connections token are both derived from it.
const AUTH_STRING_LEN: usize = 32;
const NEXT_SECRET_LEN: usize = 32;
const AUTH_SALT: &[u8] = b"UKEY2 v1 auth";
const NEXT_SALT: &[u8] = b"UKEY2 v1 next";

/// Which side of the handshake this device played. The device that dials
/// is the client (initiator).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Initiator,
    Responder,
}

/// Client side, after `ClientInit` was produced.
#[derive(Debug)]
pub struct Initiator {
    secret: EphemeralSecret,
    client_init: Vec<u8>,
    client_finished: Vec<u8>,
}

/// Server side, before `ClientInit` arrives.
#[derive(Debug, Default)]
pub struct Responder;

/// Server side, after `ServerInit` was produced.
#[derive(Debug)]
pub struct AwaitingClientFinished {
    secret: EphemeralSecret,
    commitment: Vec<u8>,
    client_init: Vec<u8>,
    server_init: Vec<u8>,
}

/// A finished handshake: the authentication string to compare out of band
/// and the secret the D2D channel is keyed from.
#[derive(Debug)]
pub struct Handshake {
    role: Role,
    auth_string: [u8; AUTH_STRING_LEN],
    next_secret: [u8; NEXT_SECRET_LEN],
}

impl Initiator {
    /// Start a handshake. Returns the state and the framed `ClientInit` to
    /// send.
    #[must_use]
    pub fn start() -> (Self, Vec<u8>) {
        let secret = EphemeralSecret::generate_from_rng(&mut rand::rng());
        let client_finished = frame(
            ukey2_message::Type::ClientFinish,
            &Ukey2ClientFinished {
                public_key: Some(encode_public_key(&secret.public_key()).encode_to_vec()),
            },
        );

        let client_init = frame(
            ukey2_message::Type::ClientInit,
            &Ukey2ClientInit {
                version: Some(VERSION),
                random: Some(random_bytes().to_vec()),
                cipher_commitments: vec![CipherCommitment {
                    handshake_cipher: Some(Ukey2HandshakeCipher::P256Sha512.into()),
                    commitment: Some(Sha512::digest(&client_finished).to_vec()),
                }],
                next_protocol: Some(NEXT_PROTOCOL.to_owned()),
            },
        );

        let message = client_init.clone();
        (
            Self {
                secret,
                client_init,
                client_finished,
            },
            message,
        )
    }

    /// Handle the peer's `ServerInit`. Returns the framed `ClientFinished`
    /// to send and the finished handshake.
    ///
    /// # Errors
    /// The message does not decode, is not a valid `ServerInit`, picks a
    /// cipher that was not offered, or carries an invalid key.
    pub fn handle_server_init(self, message: &[u8]) -> Result<(Vec<u8>, Handshake), Ukey2Error> {
        let data = unframe(message, ukey2_message::Type::ServerInit)?;
        let server_init =
            Ukey2ServerInit::decode(data.as_slice()).map_err(Ukey2Error::decode("ServerInit"))?;
        check_version_and_random(server_init.version, server_init.random.as_deref())?;
        if server_init.handshake_cipher != Some(Ukey2HandshakeCipher::P256Sha512.into()) {
            return Err(Ukey2Error::NoSupportedCipher);
        }
        let peer_key = decode_key_bytes(server_init.public_key.as_deref())?;

        let shared = self.secret.diffie_hellman(&peer_key);
        let handshake = Handshake::derive(
            Role::Initiator,
            shared.raw_secret_bytes(),
            &self.client_init,
            message,
        );
        Ok((self.client_finished, handshake))
    }
}

impl Responder {
    /// Handle the peer's `ClientInit`. Returns the next state and the framed
    /// `ServerInit` to send.
    ///
    /// # Errors
    /// The message is not a valid `ClientInit`, offers no P-256 commitment
    /// or asks for another next protocol. [`Ukey2Error::alert`] gives the
    /// alert to send back before closing.
    pub fn handle_client_init(
        self,
        message: &[u8],
    ) -> Result<(AwaitingClientFinished, Vec<u8>), Ukey2Error> {
        let data = unframe(message, ukey2_message::Type::ClientInit)?;
        let client_init =
            Ukey2ClientInit::decode(data.as_slice()).map_err(Ukey2Error::decode("ClientInit"))?;
        check_version_and_random(client_init.version, client_init.random.as_deref())?;
        if client_init.next_protocol.as_deref() != Some(NEXT_PROTOCOL) {
            return Err(Ukey2Error::BadNextProtocol(client_init.next_protocol));
        }
        let commitment = client_init
            .cipher_commitments
            .into_iter()
            .find(|c| c.handshake_cipher == Some(Ukey2HandshakeCipher::P256Sha512.into()))
            .and_then(|c| c.commitment)
            .ok_or(Ukey2Error::NoSupportedCipher)?;

        let secret = EphemeralSecret::generate_from_rng(&mut rand::rng());
        let server_init = frame(
            ukey2_message::Type::ServerInit,
            &Ukey2ServerInit {
                version: Some(VERSION),
                random: Some(random_bytes().to_vec()),
                handshake_cipher: Some(Ukey2HandshakeCipher::P256Sha512.into()),
                public_key: Some(encode_public_key(&secret.public_key()).encode_to_vec()),
            },
        );

        let reply = server_init.clone();
        Ok((
            AwaitingClientFinished {
                secret,
                commitment,
                client_init: message.to_vec(),
                server_init,
            },
            reply,
        ))
    }
}

impl AwaitingClientFinished {
    /// Handle the peer's `ClientFinished`.
    ///
    /// # Errors
    /// The message does not hash to the commitment sent in `ClientInit`, or
    /// carries an invalid key. No alert is sent for these: the connection is
    /// just closed.
    pub fn handle_client_finished(self, message: &[u8]) -> Result<Handshake, Ukey2Error> {
        let digest = Sha512::digest(message);
        if !bool::from(digest.as_slice().ct_eq(&self.commitment)) {
            return Err(Ukey2Error::CommitmentMismatch);
        }
        let data = unframe(message, ukey2_message::Type::ClientFinish)?;
        let finished = Ukey2ClientFinished::decode(data.as_slice())
            .map_err(Ukey2Error::decode("ClientFinished"))?;
        let peer_key = decode_key_bytes(finished.public_key.as_deref())?;

        let shared = self.secret.diffie_hellman(&peer_key);
        Ok(Handshake::derive(
            Role::Responder,
            shared.raw_secret_bytes(),
            &self.client_init,
            &self.server_init,
        ))
    }
}

impl Handshake {
    /// `derived = SHA-256(ECDH x)`, then HKDF-SHA256 with the framed
    /// `ClientInit ‖ ServerInit` as info: one salt for the authentication
    /// string, another for the next-protocol secret.
    fn derive(role: Role, shared_x: &[u8], client_init: &[u8], server_init: &[u8]) -> Self {
        let derived = Sha256::digest(shared_x);
        let info = [client_init, server_init].concat();
        Self {
            role,
            auth_string: hkdf_sha256(AUTH_SALT, &derived, &info),
            next_secret: hkdf_sha256(NEXT_SALT, &derived, &info),
        }
    }

    #[must_use]
    pub const fn role(&self) -> Role {
        self.role
    }

    /// The 32-byte verification string both sides derived. Quick Share
    /// turns it into the 4-digit PIN shown on screen.
    #[must_use]
    pub const fn auth_string(&self) -> &[u8; AUTH_STRING_LEN] {
        &self.auth_string
    }

    /// Key the D2D channel for this side.
    #[must_use]
    pub fn into_connection(self) -> D2dConnection {
        D2dConnection::from_next_secret(self.role, &self.next_secret)
    }
}

pub(crate) fn hkdf_sha256<const N: usize>(salt: &[u8], ikm: &[u8], info: &[u8]) -> [u8; N] {
    let mut out = [0; N];
    Hkdf::<Sha256>::new(Some(salt), ikm)
        .expand(info, &mut out)
        .expect("invariant: HKDF-SHA256 output of at most 8160 bytes");
    out
}

fn random_bytes() -> [u8; RANDOM_LEN] {
    let mut out = [0; RANDOM_LEN];
    rand::fill(&mut out);
    out
}

fn frame(kind: ukey2_message::Type, message: &impl Message) -> Vec<u8> {
    Ukey2Message {
        message_type: Some(kind.into()),
        message_data: Some(message.encode_to_vec()),
    }
    .encode_to_vec()
}

fn unframe(message: &[u8], expected: ukey2_message::Type) -> Result<Vec<u8>, Ukey2Error> {
    let outer = Ukey2Message::decode(message).map_err(Ukey2Error::decode("Ukey2Message"))?;
    let actual = outer.message_type.unwrap_or_default();
    if actual == i32::from(ukey2_message::Type::Alert) {
        let alert = outer
            .message_data
            .as_deref()
            .and_then(|data| sendling_proto::securegcm::Ukey2Alert::decode(data).ok());
        return Err(Ukey2Error::PeerAlert {
            kind: alert
                .as_ref()
                .and_then(|a| a.r#type.and_then(|t| t.try_into().ok())),
            message: alert.and_then(|a| a.error_message),
        });
    }
    if actual != i32::from(expected) {
        return Err(Ukey2Error::UnexpectedMessage { expected, actual });
    }
    Ok(outer.message_data.unwrap_or_default())
}

fn check_version_and_random(version: Option<i32>, random: Option<&[u8]>) -> Result<(), Ukey2Error> {
    let version = version.unwrap_or_default();
    if version != VERSION {
        return Err(Ukey2Error::BadVersion(version));
    }
    let random_len = random.map_or(0, <[u8]>::len);
    if random_len != RANDOM_LEN {
        return Err(Ukey2Error::BadRandom(random_len));
    }
    Ok(())
}

fn decode_key_bytes(bytes: Option<&[u8]>) -> Result<p256::PublicKey, Ukey2Error> {
    let bytes = bytes.ok_or(Ukey2Error::BadPublicKey("missing public key"))?;
    let key = GenericPublicKey::decode(bytes).map_err(Ukey2Error::decode("GenericPublicKey"))?;
    decode_public_key(&key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run() -> (Handshake, Handshake) {
        let (initiator, client_init) = Initiator::start();
        let (awaiting, server_init) = Responder.handle_client_init(&client_init).unwrap();
        let (client_finished, client) = initiator.handle_server_init(&server_init).unwrap();
        let server = awaiting.handle_client_finished(&client_finished).unwrap();
        (client, server)
    }

    #[test]
    fn both_sides_agree() {
        let (client, server) = run();
        assert_eq!(client.auth_string(), server.auth_string());
        assert_eq!(client.next_secret, server.next_secret);
        assert_ne!(client.auth_string(), &client.next_secret);
        assert_eq!(client.role(), Role::Initiator);
        assert_eq!(server.role(), Role::Responder);
    }

    #[test]
    fn tampered_client_finished_is_rejected() {
        let (initiator, client_init) = Initiator::start();
        let (awaiting, server_init) = Responder.handle_client_init(&client_init).unwrap();
        let (mut client_finished, _) = initiator.handle_server_init(&server_init).unwrap();
        if let Some(last) = client_finished.last_mut() {
            *last ^= 1;
        }
        assert!(matches!(
            awaiting.handle_client_finished(&client_finished),
            Err(Ukey2Error::CommitmentMismatch)
        ));
    }

    #[test]
    fn wrong_next_protocol_gets_an_alert() {
        let message = frame(
            ukey2_message::Type::ClientInit,
            &Ukey2ClientInit {
                version: Some(VERSION),
                random: Some(vec![0; RANDOM_LEN]),
                cipher_commitments: vec![],
                next_protocol: Some("nope".into()),
            },
        );
        let err = Responder.handle_client_init(&message).unwrap_err();
        assert!(err.alert().is_some());
    }
}
