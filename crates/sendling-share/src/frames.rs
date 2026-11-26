//! Sharing frames: a `nearby.sharing.service.proto.Frame` per BYTES payload.

use std::time::Duration;

use sendling_connections::{Connection, ConnectionEvent, ConnectionHandle, PayloadId};
use sendling_proto::Message;
use sendling_proto::sharing::{Frame, V1Frame, frame, v1_frame::FrameType};
use tokio::time::timeout;

use crate::ShareError;

pub(crate) fn v1(kind: FrameType, fill: impl FnOnce(&mut V1Frame)) -> Frame {
    let mut v1 = V1Frame {
        r#type: Some(kind.into()),
        ..V1Frame::default()
    };
    fill(&mut v1);
    Frame {
        version: Some(frame::Version::V1.into()),
        v1: Some(v1),
    }
}

pub(crate) async fn write(handle: &ConnectionHandle, frame: &Frame) -> Result<(), ShareError> {
    handle.send_bytes(frame.encode_to_vec()).await?;
    Ok(())
}

pub(crate) fn kind(frame: &V1Frame) -> Option<FrameType> {
    frame.r#type.and_then(|t| FrameType::try_from(t).ok())
}

/// The next sharing frame from the peer, within `limit`. Fails on
/// disconnection or a payload that is not a sharing frame.
pub(crate) async fn read(
    connection: &mut Connection,
    limit: Duration,
    what: &'static str,
) -> Result<V1Frame, ShareError> {
    let next = async {
        loop {
            match connection.next_event().await {
                Some(ConnectionEvent::Bytes { data, .. }) => {
                    let frame = Frame::decode(data.as_slice()).map_err(ShareError::Decode)?;
                    return Ok(frame.v1.unwrap_or_default());
                }
                Some(ConnectionEvent::FileChunk(chunk)) => {
                    tracing::warn!(id = ?chunk.id, "file data before it was accepted; dropping");
                }
                Some(ConnectionEvent::PayloadCanceled(_)) => {}
                Some(ConnectionEvent::Disconnected(reason)) => {
                    tracing::debug!(?reason, "disconnected while waiting for {what}");
                    return Err(ShareError::Disconnected);
                }
                None => return Err(ShareError::Disconnected),
            }
        }
    };
    timeout(limit, next)
        .await
        .map_err(|_| ShareError::Timeout(what))?
}

/// Like [`read`], but skips frames until one of type `wanted` arrives.
/// A CANCEL frame ends the wait.
pub(crate) async fn read_kind(
    connection: &mut Connection,
    wanted: FrameType,
    limit: Duration,
    what: &'static str,
) -> Result<V1Frame, ShareError> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let frame = read(connection, left, what).await?;
        match kind(&frame) {
            Some(k) if k == wanted => return Ok(frame),
            Some(FrameType::Cancel) => return Err(ShareError::Canceled),
            other => tracing::debug!("skipping {other:?} while waiting for {what}"),
        }
    }
}

/// How long the side that cancels waits for the peer to close (Nearby's
/// `kInitiatorCancelDelay`); closing first reads as a failure there.
const CANCEL_DELAY: Duration = Duration::from_secs(5);

/// Cancel the share as Nearby does: `PAYLOAD_CANCELED` for every payload, a
/// CANCEL frame, then wait for the peer to close before closing ourselves.
/// Best effort: the peer may already be gone.
pub(crate) async fn cancel(
    connection: &mut Connection,
    handle: &ConnectionHandle,
    payloads: impl IntoIterator<Item = PayloadId>,
) {
    for id in payloads {
        if let Err(err) = handle.cancel_payload(id).await {
            tracing::debug!(?id, "sending PAYLOAD_CANCELED: {err}");
        }
    }
    let frame = v1(FrameType::Cancel, |_| {});
    if let Err(err) = write(handle, &frame).await {
        tracing::debug!("sending CANCEL: {err}");
    }
    let peer_closed = async {
        while let Some(event) = connection.next_event().await {
            if matches!(event, ConnectionEvent::Disconnected(_)) {
                break;
            }
        }
    };
    let _ = timeout(CANCEL_DELAY, peer_closed).await;
    handle.disconnect().await;
}
