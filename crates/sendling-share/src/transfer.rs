//! Types both directions of a share report with.

use sendling_proto::sharing::connection_response_frame::Status;

/// Bytes moved so far out of everything the share carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub transferred: u64,
    pub total: u64,
}

impl Progress {
    /// Completion in `0.0..=1.0`; an empty share is complete.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "a progress bar does not need exact bytes"
    )]
    pub fn fraction(self) -> f64 {
        if self.total == 0 {
            1.0
        } else {
            self.transferred.min(self.total) as f64 / self.total as f64
        }
    }
}

/// Why a receiver declines a share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decline {
    /// The user said no.
    Rejected,
    NotEnoughSpace,
    /// Nothing offered is something this receiver can take.
    UnsupportedAttachmentType,
    /// The user did not answer in time.
    TimedOut,
    /// A status this build does not know.
    Other,
}

impl Decline {
    pub(crate) const fn to_status(self) -> Status {
        match self {
            Self::Rejected | Self::Other => Status::Reject,
            Self::NotEnoughSpace => Status::NotEnoughSpace,
            Self::UnsupportedAttachmentType => Status::UnsupportedAttachmentType,
            Self::TimedOut => Status::TimedOut,
        }
    }

    /// `None` for an acceptance.
    pub(crate) const fn from_status(status: Status) -> Option<Self> {
        match status {
            Status::Accept => None,
            Status::Reject => Some(Self::Rejected),
            Status::NotEnoughSpace => Some(Self::NotEnoughSpace),
            Status::UnsupportedAttachmentType => Some(Self::UnsupportedAttachmentType),
            Status::TimedOut => Some(Self::TimedOut),
            Status::Unknown => Some(Self::Other),
        }
    }
}
