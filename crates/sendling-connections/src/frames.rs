//! Builders for the offline frames this crate sends.

use sendling_proto::connections::{
    BandwidthUpgradeNegotiationFrame, ConnectionRequestFrame, ConnectionResponseFrame,
    DisconnectionFrame, KeepAliveFrame, MediumMetadata, MediumRole, OfflineFrame, OsInfo,
    PayloadTransferFrame, V1Frame, bandwidth_upgrade_negotiation_frame, connection_request_frame,
    connection_response_frame, offline_frame, os_info, payload_transfer_frame, v1_frame::FrameType,
};

use crate::{EndpointId, LocalEndpoint, Mediums};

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
    let (announced, medium_metadata) = mediums(local.mediums);
    offline(FrameType::ConnectionRequest, |v1| {
        v1.connection_request = Some(ConnectionRequestFrame {
            endpoint_id: Some(local.id.to_wire_string()),
            endpoint_name: Some(local.name.clone().into_bytes()),
            endpoint_info: Some(local.info.clone()),
            nonce: Some(rand::random()),
            mediums: announced,
            medium_metadata,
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

/// What `ConnectionRequest` announces about the mediums this side can
/// move a connection to.
pub(crate) fn mediums(mediums: Mediums) -> (Vec<i32>, Option<MediumMetadata>) {
    use connection_request_frame::Medium;
    let mut list = Vec::new();
    if mediums.wifi_lan {
        list.push(Medium::WifiLan.into());
    }
    if mediums.wifi_hotspot_client {
        list.push(Medium::WifiHotspot.into());
    }
    if mediums.bluetooth {
        list.push(Medium::Bluetooth.into());
    }
    let metadata = mediums.wifi_hotspot_client.then(|| MediumMetadata {
        supports_5_ghz: Some(mediums.supports_5_ghz),
        ap_frequency: Some(-1),
        medium_role: Some(MediumRole {
            support_wifi_hotspot_client: Some(true),
            ..MediumRole::default()
        }),
        ..MediumMetadata::default()
    });
    (list, metadata)
}

fn bandwidth_upgrade(
    event: bandwidth_upgrade_negotiation_frame::EventType,
    fill: impl FnOnce(&mut BandwidthUpgradeNegotiationFrame),
) -> OfflineFrame {
    offline(FrameType::BandwidthUpgradeNegotiation, |v1| {
        let mut frame = BandwidthUpgradeNegotiationFrame {
            event_type: Some(event.into()),
            ..BandwidthUpgradeNegotiationFrame::default()
        };
        fill(&mut frame);
        v1.bandwidth_upgrade_negotiation = Some(frame);
    })
}

/// First frame on the new channel, in clear: who is joining, and whether
/// it agrees to drop encryption there.
pub(crate) fn client_introduction(local: EndpointId, disable_encryption: bool) -> OfflineFrame {
    use bandwidth_upgrade_negotiation_frame::{ClientIntroduction, EventType};
    bandwidth_upgrade(EventType::ClientIntroduction, |frame| {
        frame.client_introduction = Some(ClientIntroduction {
            endpoint_id: Some(local.to_wire_string()),
            supports_disabling_encryption: Some(disable_encryption),
            last_endpoint_id: None,
        });
    })
}

pub(crate) fn last_write_to_prior_channel() -> OfflineFrame {
    bandwidth_upgrade(
        bandwidth_upgrade_negotiation_frame::EventType::LastWriteToPriorChannel,
        |_| {},
    )
}

pub(crate) fn safe_to_close_prior_channel() -> OfflineFrame {
    use bandwidth_upgrade_negotiation_frame::{EventType, SafeToClosePriorChannel};
    bandwidth_upgrade(EventType::SafeToClosePriorChannel, |frame| {
        frame.safe_to_close_prior_channel = Some(SafeToClosePriorChannel::default());
    })
}

/// The offer `path` could not be taken; the initiator tries another.
pub(crate) fn upgrade_failure(
    path: bandwidth_upgrade_negotiation_frame::UpgradePathInfo,
) -> OfflineFrame {
    bandwidth_upgrade(
        bandwidth_upgrade_negotiation_frame::EventType::UpgradeFailure,
        |frame| frame.upgrade_path_info = Some(path),
    )
}

/// Offer Wi-Fi LAN: dial `address:port`. Encryption stays on.
pub(crate) fn wifi_lan_upgrade(address: std::net::Ipv4Addr, port: u16) -> OfflineFrame {
    use bandwidth_upgrade_negotiation_frame::upgrade_path_info::{Medium, WifiLanSocket};
    use bandwidth_upgrade_negotiation_frame::{EventType, UpgradePathInfo};
    bandwidth_upgrade(EventType::UpgradePathAvailable, |frame| {
        frame.upgrade_path_info = Some(UpgradePathInfo {
            medium: Some(Medium::WifiLan.into()),
            wifi_lan_socket: Some(WifiLanSocket {
                ip_address: Some(address.octets().to_vec()),
                wifi_port: Some(i32::from(port)),
                address_candidates: Vec::new(),
            }),
            supports_disabling_encryption: Some(false),
            supports_client_introduction_ack: Some(true),
            ..UpgradePathInfo::default()
        });
    })
}

pub(crate) fn client_introduction_ack() -> OfflineFrame {
    use bandwidth_upgrade_negotiation_frame::{ClientIntroductionAck, EventType};
    bandwidth_upgrade(EventType::ClientIntroductionAck, |frame| {
        frame.client_introduction_ack = Some(ClientIntroductionAck::default());
    })
}

/// Ask the peer to host its Wi-Fi hotspot and offer it
/// (`UPGRADE_PATH_REQUEST`): the side that did not start the connection
/// cannot host, so it asks for a role switch.
pub(crate) fn hotspot_request(supports_5_ghz: bool) -> OfflineFrame {
    use bandwidth_upgrade_negotiation_frame::upgrade_path_info::{Medium, UpgradePathRequest};
    use bandwidth_upgrade_negotiation_frame::{EventType, UpgradePathInfo};
    bandwidth_upgrade(EventType::UpgradePathRequest, |frame| {
        frame.upgrade_path_info = Some(UpgradePathInfo {
            medium: Some(Medium::WifiHotspot.into()),
            upgrade_path_request: Some(UpgradePathRequest {
                mediums: vec![Medium::WifiHotspot.into()],
                medium_meta_data: Some(MediumMetadata {
                    supports_5_ghz: Some(supports_5_ghz),
                    medium_role: Some(MediumRole {
                        support_wifi_hotspot_client: Some(true),
                        ..MediumRole::default()
                    }),
                    ..MediumMetadata::default()
                }),
            }),
            ..UpgradePathInfo::default()
        });
    })
}
