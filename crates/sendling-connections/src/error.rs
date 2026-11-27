use std::io;

use sendling_proto::connections::v1_frame::FrameType;

#[derive(Debug, thiserror::Error)]
pub enum ConnectionError {
    #[error("{context}")]
    Io {
        context: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("peer announced a {len}-byte frame, at most {max} allowed")]
    FrameTooLarge { len: u32, max: u32 },
    #[error("cannot decode {what}")]
    Decode {
        what: &'static str,
        #[source]
        source: sendling_proto::prost::DecodeError,
    },
    #[error("expected a {expected:?} frame, got {actual}")]
    UnexpectedFrame { expected: FrameType, actual: String },
    #[error("UKEY2 handshake failed")]
    Ukey2(#[from] sendling_ukey2::Ukey2Error),
    #[error("ConnectionRequest has an invalid endpoint id of {0} bytes")]
    BadEndpointId(usize),
    #[error("the peer rejected the connection")]
    PeerRejected,
    #[error("no frame from the peer within {0:?}")]
    Timeout(std::time::Duration),
    #[error("the connection is closed")]
    Closed,
    /// The peer opened the socket and closed it without a
    /// `ConnectionRequest`. Quick Share for Windows does this around every
    /// share it sends; it is not a failure.
    #[error("the peer closed the connection without a request")]
    ClosedWithoutRequest,
}

impl ConnectionError {
    pub(crate) const fn io(context: &'static str) -> impl FnOnce(io::Error) -> Self {
        move |source| Self::Io { context, source }
    }

    pub(crate) const fn decode(
        what: &'static str,
    ) -> impl FnOnce(sendling_proto::prost::DecodeError) -> Self {
        move |source| Self::Decode { what, source }
    }
}
