//! Connection establishment on a fresh socket.
//!
//! Dialer: `ConnectionRequest` → `ClientInit` → (`ServerInit`) →
//! `ClientFinished`. Listener: the mirror. Both then exchange a plain
//! `ConnectionResponse` and only after that switch to D2D encryption.

use std::sync::Arc;
use std::time::Duration;

use sendling_proto::connections::{
    ConnectionRequestFrame, OfflineFrame, connection_response_frame::ResponseStatus,
    v1_frame::FrameType,
};
use sendling_ukey2::{Handshake, Initiator, Responder};
use tokio::time::timeout;

use crate::frame_io::{FrameReader, FrameWriter, frame_type, v1};
use crate::upgrade::{Responder as UpgradeResponder, Upgrader};
use crate::{Connection, ConnectionError, EndpointId, Mediums, Transport, frames, transport};

/// Nearby's limit for the whole UKEY2 exchange.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
/// How long the peer has to accept or reject at the connections layer.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);

/// This device, as it introduces itself in `ConnectionRequest`.
#[derive(Debug, Clone)]
pub struct LocalEndpoint {
    pub id: EndpointId,
    /// Legacy `endpoint_name`; Quick Share reads the name from `info`.
    pub name: String,
    /// Opaque to this layer; Quick Share puts its advertisement here.
    pub info: Vec<u8>,
    /// Where this side can move the connection to.
    pub mediums: Mediums,
}

/// The peer, as it introduced itself in its `ConnectionRequest`.
#[derive(Debug, Clone)]
pub struct PeerEndpoint {
    pub id: EndpointId,
    pub name: Option<String>,
    pub info: Vec<u8>,
    /// The peer can host a Wi-Fi hotspot for this connection
    /// (`medium_role.support_wifi_hotspot_host`): worth asking for one with
    /// [`ConnectionHandle::request_hotspot`](crate::ConnectionHandle::request_hotspot).
    pub hosts_hotspot: bool,
}

/// A handshaken connection waiting for the local accept/reject.
#[derive(Debug)]
pub struct PendingConnection {
    reader: FrameReader,
    writer: FrameWriter,
    peer: Option<PeerEndpoint>,
    handshake: Handshake,
    responder: Option<UpgradeResponder>,
}

/// Dial: run the handshake as initiator over `transport`.
///
/// # Errors
/// I/O failure, a malformed or unexpected message, a failed UKEY2
/// handshake, or no answer within 15 s.
pub async fn connect(
    transport: impl Transport,
    local: &LocalEndpoint,
) -> Result<PendingConnection, ConnectionError> {
    let (reader, writer) = transport::split(transport);
    let (mut reader, mut writer) = (FrameReader::new(reader), FrameWriter::new(writer));

    let handshake = timeout(HANDSHAKE_TIMEOUT, async {
        writer
            .write_frame(&frames::connection_request(local))
            .await?;
        let (initiator, client_init) = Initiator::start();
        writer.write_raw(&client_init).await?;
        let server_init = reader.read_raw().await?;
        let (client_finished, handshake) = initiator.handle_server_init(&server_init)?;
        writer.write_raw(&client_finished).await?;
        Ok::<_, ConnectionError>(handshake)
    })
    .await
    .map_err(|_| ConnectionError::Timeout(HANDSHAKE_TIMEOUT))??;

    Ok(PendingConnection {
        reader,
        writer,
        peer: None,
        handshake,
        responder: None,
    })
}

/// Listen side: read the peer's `ConnectionRequest` and run the handshake as
/// responder over `transport`.
///
/// # Errors
/// I/O failure, a malformed or unexpected message, a failed UKEY2
/// handshake (the alert is sent before returning), or 15 s of silence.
pub async fn accept(transport: impl Transport) -> Result<PendingConnection, ConnectionError> {
    let (reader, writer) = transport::split(transport);
    let (mut reader, mut writer) = (FrameReader::new(reader), FrameWriter::new(writer));

    let (peer, handshake) = timeout(HANDSHAKE_TIMEOUT, async {
        let (frame, _) = reader.read_frame().await.map_err(|err| match err {
            ConnectionError::Io { ref source, .. }
                if source.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                ConnectionError::ClosedWithoutRequest
            }
            other => other,
        })?;
        let request = expect_connection_request(frame)?;
        let peer = PeerEndpoint::try_from(request)?;

        let client_init = reader.read_raw().await?;
        let (awaiting, server_init) = match Responder.handle_client_init(&client_init) {
            Ok(next) => next,
            Err(err) => {
                if let Some(alert) = err.alert() {
                    // Best effort: the error below is what matters.
                    let _ = writer.write_raw(&alert.encode()).await;
                }
                return Err(err.into());
            }
        };
        writer.write_raw(&server_init).await?;
        let client_finished = reader.read_raw().await?;
        let handshake = awaiting.handle_client_finished(&client_finished)?;
        Ok::<_, ConnectionError>((peer, handshake))
    })
    .await
    .map_err(|_| ConnectionError::Timeout(HANDSHAKE_TIMEOUT))??;

    Ok(PendingConnection {
        reader,
        writer,
        peer: Some(peer),
        handshake,
        responder: None,
    })
}

impl PendingConnection {
    /// The 32-byte UKEY2 verification string. Quick Share derives its PIN
    /// from it.
    #[must_use]
    pub const fn auth_token(&self) -> &[u8; 32] {
        self.handshake.auth_string()
    }

    /// The peer's `ConnectionRequest`; `None` when we dialed.
    #[must_use]
    pub const fn peer(&self) -> Option<&PeerEndpoint> {
        self.peer.as_ref()
    }

    /// Take bandwidth upgrades the peer offers once connected: `upgrader`
    /// gets this device onto the offered network, `local` is the id this
    /// side introduces itself with there. Without it offers are declined.
    #[must_use]
    pub fn upgrade_with(mut self, local: EndpointId, upgrader: Arc<dyn Upgrader>) -> Self {
        self.responder = Some(UpgradeResponder { local, upgrader });
        self
    }

    /// Accept, wait for the peer's answer and switch to encryption.
    ///
    /// # Errors
    /// The peer rejects, does not answer within 60 s, or the socket fails.
    pub async fn accept(mut self) -> Result<Connection, ConnectionError> {
        self.writer
            .write_frame(&frames::connection_response(true))
            .await?;
        timeout(RESPONSE_TIMEOUT, read_connection_response(&mut self.reader))
            .await
            .map_err(|_| ConnectionError::Timeout(RESPONSE_TIMEOUT))??;

        let (sealer, opener) = self.handshake.into_connection().split();
        self.writer.enable_encryption(sealer);
        self.reader.enable_encryption(opener);
        Ok(Connection::spawn(
            self.reader,
            self.writer,
            self.peer,
            self.responder,
        ))
    }

    /// Reject and close.
    ///
    /// # Errors
    /// The response cannot be written.
    pub async fn reject(mut self) -> Result<(), ConnectionError> {
        let written = self
            .writer
            .write_frame(&frames::connection_response(false))
            .await;
        self.writer.shutdown().await;
        written
    }
}

impl TryFrom<ConnectionRequestFrame> for PeerEndpoint {
    type Error = ConnectionError;

    fn try_from(request: ConnectionRequestFrame) -> Result<Self, Self::Error> {
        let id = request.endpoint_id.unwrap_or_default();
        Ok(Self {
            id: EndpointId::try_from(id.as_bytes()).map_err(ConnectionError::BadEndpointId)?,
            // Not UTF-8 from some senders (see the schema); the name
            // Quick Share shows comes from `info` anyway.
            name: request
                .endpoint_name
                .and_then(|name| String::from_utf8(name).ok()),
            hosts_hotspot: request
                .medium_metadata
                .as_ref()
                .and_then(|metadata| metadata.medium_role.as_ref())
                .and_then(|role| role.support_wifi_hotspot_host)
                .unwrap_or_default(),
            info: request.endpoint_info.unwrap_or_default(),
        })
    }
}

fn expect_connection_request(
    frame: OfflineFrame,
) -> Result<ConnectionRequestFrame, ConnectionError> {
    let kind = frame_type(&frame);
    v1(frame)
        .connection_request
        .filter(|_| kind == Some(FrameType::ConnectionRequest))
        .ok_or_else(|| ConnectionError::UnexpectedFrame {
            expected: FrameType::ConnectionRequest,
            actual: format!("{kind:?}"),
        })
}

#[expect(deprecated, reason = "old peers only set `status`")]
async fn read_connection_response(reader: &mut FrameReader) -> Result<(), ConnectionError> {
    loop {
        let (frame, _) = reader.read_frame().await?;
        let kind = frame_type(&frame);
        if kind == Some(FrameType::KeepAlive) {
            continue;
        }
        let response = v1(frame)
            .connection_response
            .filter(|_| kind == Some(FrameType::ConnectionResponse))
            .ok_or_else(|| ConnectionError::UnexpectedFrame {
                expected: FrameType::ConnectionResponse,
                actual: format!("{kind:?}"),
            })?;
        // Old peers only set the deprecated `status` (0 = success).
        let accepted = match response
            .response
            .and_then(|r| ResponseStatus::try_from(r).ok())
        {
            Some(ResponseStatus::Accept) => true,
            Some(ResponseStatus::Reject) => false,
            Some(ResponseStatus::UnknownResponseStatus) | None => response.status == Some(0),
        };
        return if accepted {
            Ok(())
        } else {
            Err(ConnectionError::PeerRejected)
        };
    }
}
