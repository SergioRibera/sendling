//! UKEY2 handshake and the D2D SecureMessage channel, as Quick Share speaks
//! them.
//!
//! The flow, one connection:
//!
//! 1. [`Initiator::start`] → `ClientInit`, sent by the device that dials.
//! 2. [`Responder::handle_client_init`] → `ServerInit`.
//! 3. [`Initiator::handle_server_init`] → `ClientFinished` + [`Handshake`].
//! 4. [`AwaitingClientFinished::handle_client_finished`] → [`Handshake`].
//! 5. [`Handshake::into_connection`] → [`D2dConnection`], which seals and
//!    opens every later frame.

mod d2d;
mod error;
mod handshake;
mod keys;

pub use d2d::{D2dConnection, D2dOpener, D2dSealer};
pub use error::{Alert, Ukey2Error};
pub use handshake::{AwaitingClientFinished, Handshake, Initiator, Responder, Role};

/// `next_protocol` both sides must agree on: the D2D channel below.
pub const NEXT_PROTOCOL: &str = "AES_256_CBC-HMAC_SHA256";
