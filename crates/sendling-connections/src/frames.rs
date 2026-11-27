//! Builders for the offline frames this crate sends.

use sendling_proto::connections::{
    ConnectionRequestFrame, ConnectionResponseFrame, DisconnectionFrame, KeepAliveFrame,
    OfflineFrame, OsInfo, PayloadTransferFrame, V1Frame, connection_request_frame,
    connection_response_frame, offline_frame, os_info, payload_transfer_frame, v1_frame::FrameType,
};

use crate::LocalEndpoint;

/// Keep-alive cadence and timeout announced in `ConnectionRequest`; the
/// defaults of Nearby Connections.
pub(crate) const KEEP_ALIVE_INTERVAL_MILLIS: i32 = 5_000;
pub(crate) const KEEP_ALIVE_TIMEOUT_MILLIS: i32 = 30_000;

fn offline(kind: FrameType, fill: impl FnOnce(&mut V1Frame)) -> OfflineFrame {
    let mut v1 = V1Frame {
        r#type: Some(kind.into()),
        ..V1Frame::default()
    };
    fill(&mut v1);
    OfflineFrame {
        version: Some(offline_frame::Version::V1.into()),
        v1: Some(v1),
    }
}

pub(crate) fn connection_request(local: &LocalEndpoint) -> OfflineFrame {
    offline(FrameType::ConnectionRequest, |v1| {
        v1.connection_request = Some(ConnectionRequestFrame {
            endpoint_id: Some(local.id.to_wire_string()),
            endpoint_name: Some(local.name.clone().into_bytes()),
            endpoint_info: Some(local.info.clone()),
            nonce: Some(rand::random()),
            mediums: vec![connection_request_frame::Medium::WifiLan.into()],
            keep_alive_interval_millis: Some(KEEP_ALIVE_INTERVAL_MILLIS),
            keep_alive_timeout_millis: Some(KEEP_ALIVE_TIMEOUT_MILLIS),
            ..ConnectionRequestFrame::default()
        });
    })
}

#[expect(
    deprecated,
    reason = "Nearby still sets `status` for peers that predate `response`"
)]
pub(crate) fn connection_response(accept: bool) -> OfflineFrame {
    let (status, response) = if accept {
        (0, connection_response_frame::ResponseStatus::Accept)
    } else {
        // Deprecated `status`, still set by Nearby for old peers: its
        // `Status::kConnectionRejected`.
        (9, connection_response_frame::ResponseStatus::Reject)
    };
    offline(FrameType::ConnectionResponse, |v1| {
        v1.connection_response = Some(ConnectionResponseFrame {
            status: Some(status),
            response: Some(response.into()),
            os_info: Some(OsInfo {
                r#type: Some(local_os().into()),
            }),
            multiplex_socket_bitmask: Some(0),
            ..ConnectionResponseFrame::default()
        });
    })
}

pub(crate) fn keep_alive(ack: bool, seq_num: u32) -> OfflineFrame {
    offline(FrameType::KeepAlive, |v1| {
        v1.keep_alive = Some(KeepAliveFrame {
            ack: Some(ack),
            seq_num: Some(seq_num),
        });
    })
}

pub(crate) fn disconnection(ack_safe_to_disconnect: bool) -> OfflineFrame {
    offline(FrameType::Disconnection, |v1| {
        v1.disconnection = Some(DisconnectionFrame {
            request_safe_to_disconnect: None,
            ack_safe_to_disconnect: ack_safe_to_disconnect.then_some(true),
        });
    })
}

pub(crate) fn payload_transfer(frame: PayloadTransferFrame) -> OfflineFrame {
    offline(FrameType::PayloadTransfer, |v1| {
        v1.payload_transfer = Some(frame);
    })
}

pub(crate) fn data_frame(
    header: payload_transfer_frame::PayloadHeader,
    chunk: payload_transfer_frame::PayloadChunk,
) -> OfflineFrame {
    payload_transfer(PayloadTransferFrame {
        packet_type: Some(payload_transfer_frame::PacketType::Data.into()),
        payload_header: Some(header),
        payload_chunk: Some(chunk),
        control_message: None,
    })
}

/// `PAYLOAD_CANCELED` for `header`, `offset` bytes into it.
pub(crate) fn payload_canceled(
    header: payload_transfer_frame::PayloadHeader,
    offset: i64,
) -> OfflineFrame {
    payload_transfer(PayloadTransferFrame {
        packet_type: Some(payload_transfer_frame::PacketType::Control.into()),
        payload_header: Some(header),
        payload_chunk: None,
        control_message: Some(payload_transfer_frame::ControlMessage {
            event: Some(payload_transfer_frame::control_message::EventType::PayloadCanceled.into()),
            offset: Some(offset),
        }),
    })
}

const fn local_os() -> os_info::OsType {
    if cfg!(target_os = "windows") {
        os_info::OsType::Windows
    } else if cfg!(any(target_os = "macos", target_os = "ios")) {
        os_info::OsType::Apple
    } else if cfg!(target_os = "android") {
        os_info::OsType::Android
    } else {
        os_info::OsType::Linux
    }
}
