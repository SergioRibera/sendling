//! Quick Share wire schemas.
//!
//! The package tree is kept as generated; the short aliases below are the
//! entry points the rest of the workspace uses.

#[allow(
    clippy::all,
    clippy::pedantic,
    clippy::nursery,
    missing_debug_implementations,
    unreachable_pub,
    clippy::allow_attributes_without_reason,
    reason = "prost-generated code"
)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/protos.rs"));
}

pub use generated::*;
pub use prost::{self, Message};

/// Nearby Connections offline frames (`location.nearby.connections`).
pub use generated::location::nearby::connections;
/// Enums shared by the sharing frames (`location.nearby.proto.sharing`).
pub use generated::location::nearby::proto::sharing as sharing_enums;
/// Nearby Sharing frames carried inside BYTES payloads
/// (`nearby.sharing.service.proto`).
pub use generated::nearby::sharing::service::proto as sharing;
/// UKEY2 handshake and device-to-device messages (`securegcm`).
pub use generated::securegcm;
/// SecureMessage envelope (`securemessage`).
pub use generated::securemessage;

/// The README examples, compiled as doc tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
