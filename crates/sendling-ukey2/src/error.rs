use sendling_proto::securegcm::{Ukey2Alert, ukey2_alert::AlertType, ukey2_message};
use sendling_proto::{Message, securegcm::Ukey2Message};

/// Why a handshake or a D2D message failed.
#[derive(Debug, thiserror::Error)]
pub enum Ukey2Error {
    #[error("cannot decode {what}")]
    Decode {
        what: &'static str,
        #[source]
        source: sendling_proto::prost::DecodeError,
    },
    #[error("expected a {expected:?} message, got {actual:?}")]
    UnexpectedMessage {
        expected: ukey2_message::Type,
        actual: i32,
    },
    #[error("peer sent an alert: {kind:?} {message:?}")]
    PeerAlert {
        kind: Option<AlertType>,
        message: Option<String>,
    },
    #[error("unsupported UKEY2 version {0}")]
    BadVersion(i32),
    #[error("random must be 32 bytes, got {0}")]
    BadRandom(usize),
    #[error("no supported handshake cipher was offered")]
    NoSupportedCipher,
    #[error("unsupported next protocol {0:?}")]
    BadNextProtocol(Option<String>),
    #[error("invalid public key: {0}")]
    BadPublicKey(&'static str),
    #[error("ClientFinished does not match the commitment in ClientInit")]
    CommitmentMismatch,
    #[error("SecureMessage signature does not verify")]
    BadSignature,
    #[error("SecureMessage uses unsupported schemes (sig {signature}, enc {encryption})")]
    UnsupportedScheme { signature: i32, encryption: i32 },
    #[error("SecureMessage body does not decrypt")]
    BadCiphertext,
    #[error("SecureMessage has no D2D metadata")]
    MissingMetadata,
    #[error("unexpected D2D metadata (type {kind}, version {version})")]
    BadMetadata { kind: i32, version: i32 },
    #[error("D2D sequence number {actual}, expected {expected}")]
    BadSequence { expected: i32, actual: i32 },
}

impl Ukey2Error {
    pub(crate) const fn decode(
        what: &'static str,
    ) -> impl FnOnce(sendling_proto::prost::DecodeError) -> Self {
        move |source| Self::Decode { what, source }
    }

    /// The alert the responder sends before closing, for errors the peer
    /// caused during the handshake. `None` for failures with no alert
    /// (the initiator never answers `ClientFinished` errors).
    #[must_use]
    pub fn alert(&self) -> Option<Alert> {
        let kind = match self {
            Self::Decode { .. } => AlertType::BadMessageData,
            Self::UnexpectedMessage { .. } => AlertType::IncorrectMessage,
            Self::BadVersion(_) => AlertType::BadVersion,
            Self::BadRandom(_) => AlertType::BadRandom,
            Self::NoSupportedCipher => AlertType::BadHandshakeCipher,
            Self::BadNextProtocol(_) => AlertType::BadNextProtocol,
            Self::BadPublicKey(_) => AlertType::BadPublicKey,
            Self::PeerAlert { .. }
            | Self::CommitmentMismatch
            | Self::BadSignature
            | Self::UnsupportedScheme { .. }
            | Self::BadCiphertext
            | Self::MissingMetadata
            | Self::BadMetadata { .. }
            | Self::BadSequence { .. } => return None,
        };
        Some(Alert {
            kind,
            message: self.to_string(),
        })
    }
}

/// A UKEY2 alert, ready to frame and send.
#[derive(Debug, Clone)]
pub struct Alert {
    pub kind: AlertType,
    pub message: String,
}

impl Alert {
    /// The framed `Ukey2Message` carrying this alert.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let alert = Ukey2Alert {
            r#type: Some(self.kind.into()),
            error_message: Some(self.message.clone()),
        };
        Ukey2Message {
            message_type: Some(ukey2_message::Type::Alert.into()),
            message_data: Some(alert.encode_to_vec()),
        }
        .encode_to_vec()
    }
}
