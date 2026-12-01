//! RFCOMM through `BlueZ`'s profile manager.
//!
//! `BlueZ` accepts one profile per UUID per process, so the service is
//! registered once for both roles. Every connection then arrives as a
//! connect request: the ones whose peer was dialed here answer a pending
//! [`Service::connect`], the rest are incoming.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bluer::rfcomm::{ConnectRequest, Profile};
use bluer::{Adapter, Address, Session};
use futures_util::StreamExt;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use super::{BluetoothAddress, NEARBY_SHARING_RFCOMM_UUID, NEARBY_SHARING_SERVICE_NAME};
use crate::BleError;

pub(super) type Stream = bluer::rfcomm::Stream;

/// How long dialing a peer may take: paging, SDP and the RFCOMM handshake.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// RFCOMM channel the service listens on; peers find it through SDP.
const SERVER_CHANNEL: u16 = 22;

type Pending = Arc<Mutex<HashMap<Address, oneshot::Sender<Stream>>>>;

#[derive(Debug)]
pub(super) struct Service {
    adapter: Adapter,
    address: BluetoothAddress,
    pending: Pending,
    incoming: tokio::sync::Mutex<mpsc::Receiver<(Stream, BluetoothAddress)>>,
    dispatcher: JoinHandle<()>,
    _session: Session,
}

impl Drop for Service {
    fn drop(&mut self) {
        // Dropping the profile handle inside the task unregisters the
        // service.
        self.dispatcher.abort();
    }
}

impl Service {
    pub(super) async fn start() -> Result<Self, BleError> {
        let session = Session::new()
            .await
            .map_err(BleError::platform("connecting to BlueZ"))?;
        let adapter = session
            .default_adapter()
            .await
            .map_err(|_| BleError::NoAdapter)?;
        if !adapter
            .is_powered()
            .await
            .map_err(BleError::platform("reading the adapter state"))?
        {
            return Err(BleError::PoweredOff);
        }
        let address = adapter
            .address()
            .await
            .map_err(BleError::platform("reading the adapter address"))?;
        let profile = Profile {
            uuid: NEARBY_SHARING_RFCOMM_UUID,
            // BlueZ writes it as the SDP ServiceName peers check.
            name: Some(NEARBY_SHARING_SERVICE_NAME.to_owned()),
            // No role: one registration serves both directions (BlueZ takes
            // a UUID once). A UUID BlueZ does not know gets an SDP record and
            // a listening socket only with a channel.
            channel: Some(SERVER_CHANNEL),
            // No pairing: Quick Share listens on a plain socket.
            require_authentication: Some(false),
            require_authorization: Some(false),
            auto_connect: Some(false),
            ..Profile::default()
        };
        let handle = session
            .register_profile(profile)
            .await
            .map_err(BleError::platform("registering the RFCOMM service"))?;

        let pending = Pending::default();
        let (incoming_tx, incoming) = mpsc::channel(4);
        let dispatcher = tokio::spawn(dispatch(handle, Arc::clone(&pending), incoming_tx));
        Ok(Self {
            adapter,
            address: address.0,
            pending,
            incoming: tokio::sync::Mutex::new(incoming),
            dispatcher,
            _session: session,
        })
    }

    pub(super) const fn address(&self) -> BluetoothAddress {
        self.address
    }

    pub(super) async fn connect(&self, peer: BluetoothAddress) -> Result<Stream, BleError> {
        let address = Address(peer);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .map_err(|_| BleError::Unsupported("RFCOMM state poisoned"))?
            .insert(address, tx);
        let dial = async {
            let device = self
                .adapter
                .device(address)
                .map_err(BleError::platform("finding the peer"))?;
            device
                .connect_profile(&NEARBY_SHARING_RFCOMM_UUID)
                .await
                .map_err(BleError::platform("connecting over RFCOMM"))?;
            rx.await
                .map_err(BleError::platform("waiting for the RFCOMM channel"))
        };
        let result = tokio::time::timeout(CONNECT_TIMEOUT, dial)
            .await
            .unwrap_or_else(|_| {
                Err(BleError::platform("connecting over RFCOMM")(
                    std::io::Error::from(std::io::ErrorKind::TimedOut),
                ))
            });
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&address);
        }
        result
    }

    pub(super) async fn accept(&self) -> Option<(Stream, BluetoothAddress)> {
        self.incoming.lock().await.recv().await
    }
}

/// Hand each connection to whoever dialed it, or to the incoming queue.
async fn dispatch(
    mut handle: impl futures_util::Stream<Item = ConnectRequest> + Unpin,
    pending: Pending,
    incoming: mpsc::Sender<(Stream, BluetoothAddress)>,
) {
    while let Some(request) = handle.next().await {
        let peer = request.device();
        let stream = match request.accept() {
            Ok(stream) => stream,
            Err(err) => {
                tracing::debug!(%peer, "RFCOMM connection dropped: {err}");
                continue;
            }
        };
        let waiting = pending.lock().ok().and_then(|mut map| map.remove(&peer));
        match waiting {
            Some(dialer) => {
                let _ = dialer.send(stream);
            }
            None => {
                if incoming.send((stream, peer.0)).await.is_err() {
                    break;
                }
            }
        }
    }
}
