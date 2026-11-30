//! Quick Share on top of Nearby Connections.
//!
//! - [`Advertisement`]: the endpoint info a Quick Share device advertises
//!   and sends in its `ConnectionRequest` (name, device type, visibility).
//! - [`pin`]: the 4-digit code both screens show.
//! - [`receive`] → [`IncomingShare`]: answer a connection, show what the
//!   sender offers, then accept into a directory or reject.
//! - [`send`]: offer files to a connected receiver and stream them.
//!
//! Only the "everyone" visibility is implemented: no Google account, so the
//! paired-key step sends random data and reports `UNABLE`, exactly what
//! Quick Share does without certificates.

mod advertisement;
mod error;
mod frames;
mod paired_key;
pub mod pin;
mod receive;
mod send;
mod transfer;
mod wifi;

pub use advertisement::{Advertisement, AdvertisementError, DeviceType};
pub use error::ShareError;
pub use receive::{
    IncomingShare, Offer, OfferedFile, OfferedText, OfferedWifi, Received, Space, receive,
};
pub use send::{FileToSend, SendOutcome, Share, send};
pub use transfer::{Decline, Progress};
pub use wifi::{WifiNetwork, WifiSecurity};

/// The README examples, compiled as doc tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
