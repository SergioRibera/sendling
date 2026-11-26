//! Payloads: BYTES are reassembled in memory, FILE chunks are handed up as
//! they arrive so the upper layer streams them to disk.

use std::collections::HashMap;

use sendling_proto::connections::PayloadTransferFrame;
use sendling_proto::connections::payload_transfer_frame::{
    PacketType, PayloadChunk, PayloadHeader, payload_chunk, payload_header::PayloadType,
};

use crate::ConnectionEvent;

/// Largest BYTES payload reassembled in memory. Sharing frames are a few
/// KiB; this only bounds what a peer can make us buffer.
const MAX_BYTES_PAYLOAD: i64 = 4 * 1024 * 1024;
/// Chunk size of outgoing files (Nearby's Wi-Fi LAN chunk size).
pub(crate) const FILE_CHUNK_LEN: usize = 512 * 1024;
const LAST_CHUNK: i32 = payload_chunk::Flags::LastChunk as i32;

/// Id of a payload, unique within a connection. Quick Share announces file
/// payload ids in the introduction before sending them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PayloadId(pub i64);

impl PayloadId {
    /// A random positive id.
    #[must_use]
    pub fn random() -> Self {
        Self(rand::random::<i64>() & i64::MAX)
    }
}

/// One chunk of an incoming FILE payload.
#[derive(Debug)]
pub struct IncomingFileChunk {
    pub id: PayloadId,
    pub total_size: i64,
    pub offset: i64,
    pub data: Vec<u8>,
    pub last: bool,
}

#[derive(Debug)]
enum Pending {
    Bytes { total_size: i64, data: Vec<u8> },
    File { total_size: i64, received: i64 },
}

/// Reassembly state of every incoming payload of a connection.
#[derive(Debug, Default)]
pub(crate) struct IncomingPayloads {
    pending: HashMap<PayloadId, Pending>,
}

impl IncomingPayloads {
    /// Feed one `PayloadTransferFrame`. Returns the event it completes, if
    /// any.
    pub(crate) fn handle(&mut self, frame: PayloadTransferFrame) -> Option<ConnectionEvent> {
        let header = frame.payload_header.unwrap_or_default();
        let id = PayloadId(header.id.unwrap_or_default());
        match frame.packet_type.and_then(|t| PacketType::try_from(t).ok()) {
            Some(PacketType::Data) => {
                self.handle_data(id, &header, frame.payload_chunk.unwrap_or_default())
            }
            Some(PacketType::Control) => {
                self.pending.remove(&id);
                Some(ConnectionEvent::PayloadCanceled(id))
            }
            Some(PacketType::PayloadAck | PacketType::UnknownPacketType) | None => {
                tracing::trace!(?id, "ignoring payload packet {:?}", frame.packet_type);
                None
            }
        }
    }

    fn handle_data(
        &mut self,
        id: PayloadId,
        header: &PayloadHeader,
        chunk: PayloadChunk,
    ) -> Option<ConnectionEvent> {
        let total_size = header.total_size.unwrap_or_default();
        let kind = header.r#type.and_then(|t| PayloadType::try_from(t).ok());
        let last = chunk.flags.unwrap_or_default() & LAST_CHUNK != 0;
        let offset = chunk.offset.unwrap_or_default();
        let body = chunk.body.unwrap_or_default();

        let pending = self.pending.entry(id).or_insert_with(|| match kind {
            Some(PayloadType::File | PayloadType::Stream) => Pending::File {
                total_size,
                received: 0,
            },
            Some(PayloadType::Bytes | PayloadType::UnknownPayloadType) | None => Pending::Bytes {
                total_size,
                data: Vec::new(),
            },
        });

        match pending {
            Pending::Bytes { total_size, data } => {
                let len = i64::try_from(data.len()).unwrap_or(i64::MAX);
                if offset != len
                    || len.saturating_add(i64::try_from(body.len()).unwrap_or(i64::MAX))
                        > MAX_BYTES_PAYLOAD.min(*total_size)
                {
                    tracing::warn!(
                        ?id,
                        offset,
                        len,
                        total_size,
                        "dropping malformed BYTES payload"
                    );
                    self.pending.remove(&id);
                    return None;
                }
                data.extend_from_slice(&body);
                if !last {
                    return None;
                }
                let Some(Pending::Bytes { data, .. }) = self.pending.remove(&id) else {
                    unreachable!("invariant: the entry matched as Bytes above")
                };
                Some(ConnectionEvent::Bytes { id, data })
            }
            Pending::File {
                total_size,
                received,
            } => {
                let total_size = *total_size;
                *received = received.saturating_add(i64::try_from(body.len()).unwrap_or(i64::MAX));
                if last {
                    self.pending.remove(&id);
                }
                Some(ConnectionEvent::FileChunk(IncomingFileChunk {
                    id,
                    total_size,
                    offset,
                    data: body,
                    last,
                }))
            }
        }
    }
}

pub(crate) fn header(
    id: PayloadId,
    kind: PayloadType,
    total_size: i64,
    file_name: Option<&str>,
) -> PayloadHeader {
    PayloadHeader {
        id: Some(id.0),
        r#type: Some(kind.into()),
        total_size: Some(total_size),
        is_sensitive: Some(false),
        file_name: file_name.map(str::to_owned),
        ..PayloadHeader::default()
    }
}

pub(crate) const fn chunk(offset: i64, body: Vec<u8>, last: bool) -> PayloadChunk {
    PayloadChunk {
        flags: Some(if last { LAST_CHUNK } else { 0 }),
        offset: Some(offset),
        body: Some(body),
        index: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames;

    fn transfer(
        id: i64,
        kind: PayloadType,
        total: i64,
        offset: i64,
        body: &[u8],
        last: bool,
    ) -> PayloadTransferFrame {
        let frame = frames::data_frame(
            header(PayloadId(id), kind, total, None),
            chunk(offset, body.to_vec(), last),
        );
        frame.v1.unwrap().payload_transfer.unwrap()
    }

    #[test]
    fn bytes_are_reassembled() {
        let mut payloads = IncomingPayloads::default();
        assert!(
            payloads
                .handle(transfer(7, PayloadType::Bytes, 5, 0, b"hel", false))
                .is_none()
        );
        assert!(
            payloads
                .handle(transfer(7, PayloadType::Bytes, 5, 3, b"lo", false))
                .is_none()
        );
        let Some(ConnectionEvent::Bytes { id, data }) =
            payloads.handle(transfer(7, PayloadType::Bytes, 5, 5, b"", true))
        else {
            panic!("expected a complete BYTES payload");
        };
        assert_eq!((id, data.as_slice()), (PayloadId(7), b"hello".as_slice()));
    }

    #[test]
    fn oversized_bytes_are_dropped() {
        let mut payloads = IncomingPayloads::default();
        assert!(
            payloads
                .handle(transfer(1, PayloadType::Bytes, 2, 0, b"toolong", true))
                .is_none()
        );
    }

    #[test]
    fn file_chunks_stream_through() {
        let mut payloads = IncomingPayloads::default();
        let Some(ConnectionEvent::FileChunk(chunk)) =
            payloads.handle(transfer(9, PayloadType::File, 4, 0, b"abcd", false))
        else {
            panic!("expected a file chunk");
        };
        assert_eq!((chunk.offset, chunk.last, chunk.data.len()), (0, false, 4));
        let Some(ConnectionEvent::FileChunk(chunk)) =
            payloads.handle(transfer(9, PayloadType::File, 4, 4, b"", true))
        else {
            panic!("expected the last chunk");
        };
        assert!(chunk.last);
    }
}
