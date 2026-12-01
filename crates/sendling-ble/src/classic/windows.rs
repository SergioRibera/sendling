//! RFCOMM through `WinRT`: `RfcommServiceProvider` with a
//! `StreamSocketListener` to be found, `GetRfcommServicesForIdAsync` and a
//! `StreamSocket` to dial.
//!
//! `WinRT` streams are buffers and async operations; each socket is
//! bridged to a tokio duplex by two tasks, one per direction.

use std::sync::Mutex;

use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use windows::Devices::Bluetooth::Rfcomm::{RfcommServiceId, RfcommServiceProvider};
use windows::Devices::Bluetooth::{BluetoothAdapter, BluetoothCacheMode, BluetoothDevice};
use windows::Foundation::TypedEventHandler;
use windows::Networking::Sockets::{
    SocketProtectionLevel, StreamSocket, StreamSocketListener,
    StreamSocketListenerConnectionReceivedEventArgs,
};
use windows::Storage::Streams::{Buffer, DataReader, DataWriter, InputStreamOptions};
use windows::core::GUID;

use super::{BluetoothAddress, NEARBY_SHARING_RFCOMM_UUID, NEARBY_SHARING_SERVICE_NAME};
use crate::BleError;

pub(super) type Stream = DuplexStream;

/// SDP attribute `ServiceName` (primary language base + 0).
const SDP_SERVICE_NAME: u32 = 0x0100;
/// SDP data element: text string with a one-byte length.
const SDP_TEXT_8: u8 = 0x25;
/// Bytes buffered between a socket and its duplex, each way.
const BRIDGE_BUFFER: usize = 256 * 1024;
/// Largest read asked of the socket at once.
const READ_CHUNK: u32 = 64 * 1024;

#[derive(Debug)]
pub(super) struct Service {
    address: BluetoothAddress,
    id: RfcommServiceId,
    provider: RfcommServiceProvider,
    listener: StreamSocketListener,
    token: i64,
    incoming: tokio::sync::Mutex<mpsc::Receiver<(Stream, BluetoothAddress)>>,
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.provider.StopAdvertising();
        let _ = self.listener.RemoveConnectionReceived(self.token);
    }
}

impl Service {
    pub(super) async fn start() -> Result<Self, BleError> {
        let adapter = BluetoothAdapter::GetDefaultAsync()
            .map_err(BleError::platform("finding the Bluetooth adapter"))?
            .await
            .map_err(|_| BleError::NoAdapter)?;
        let address = address_bytes(
            adapter
                .BluetoothAddress()
                .map_err(BleError::platform("reading the adapter address"))?,
        );
        let service_id = RfcommServiceId::FromUuid(uuid())
            .map_err(BleError::platform("naming the RFCOMM service"))?;
        let provider = RfcommServiceProvider::CreateAsync(&service_id)
            .map_err(BleError::platform("creating the RFCOMM service"))?
            .await
            .map_err(BleError::platform("creating the RFCOMM service"))?;

        let (tx, incoming) = mpsc::channel(4);
        let tx = Mutex::new(tx);
        // The handler runs on a `WinRT` thread, outside the runtime.
        let runtime = Handle::current();
        let listener = StreamSocketListener::new()
            .map_err(BleError::platform("creating the RFCOMM listener"))?;
        let token = listener
            .ConnectionReceived(&TypedEventHandler::<
                StreamSocketListener,
                StreamSocketListenerConnectionReceivedEventArgs,
            >::new(move |_, args| {
                let Some(args) = args.as_ref() else {
                    return Ok(());
                };
                let socket = args.Socket()?;
                let peer = socket
                    .Information()
                    .and_then(|info| info.RemoteAddress())
                    .and_then(|host| host.RawName())
                    .map(|name| parse_address(&name.to_string_lossy()))
                    .unwrap_or_default();
                if let Ok(tx) = tx.lock()
                    && tx.try_send((bridge(socket, &runtime), peer)).is_err()
                {
                    tracing::debug!("RFCOMM queue full; dropping a connection");
                }
                Ok(())
            }))
            .map_err(BleError::platform("listening for RFCOMM connections"))?;
        // No pairing: Quick Share listens on a plain socket.
        listener
            .BindServiceNameWithProtectionLevelAsync(
                &service_id
                    .AsString()
                    .map_err(BleError::platform("naming the RFCOMM service"))?,
                SocketProtectionLevel::PlainSocket,
            )
            .map_err(BleError::platform("binding the RFCOMM service"))?
            .await
            .map_err(BleError::platform("binding the RFCOMM service"))?;

        // The SDP ServiceName peers check, as Quick Share for Windows
        // writes it.
        let name = NEARBY_SHARING_SERVICE_NAME.as_bytes();
        let writer = DataWriter::new().map_err(BleError::platform("writing the SDP record"))?;
        let attribute = [
            &[SDP_TEXT_8, u8::try_from(name.len()).unwrap_or(u8::MAX)],
            name,
        ]
        .concat();
        writer
            .WriteBytes(&attribute)
            .map_err(BleError::platform("writing the SDP record"))?;
        provider
            .SdpRawAttributes()
            .and_then(|attributes| attributes.Insert(SDP_SERVICE_NAME, &writer.DetachBuffer()?))
            .map_err(BleError::platform("writing the SDP record"))?;
        provider
            .StartAdvertisingWithRadioDiscoverability(&listener, false)
            .map_err(BleError::platform("publishing the RFCOMM service"))?;

        Ok(Self {
            address,
            id: service_id,
            provider,
            listener,
            token,
            incoming: tokio::sync::Mutex::new(incoming),
        })
    }

    pub(super) const fn address(&self) -> BluetoothAddress {
        self.address
    }

    pub(super) async fn connect(&self, peer: BluetoothAddress) -> Result<Stream, BleError> {
        let device = BluetoothDevice::FromBluetoothAddressAsync(address_u64(peer))
            .map_err(BleError::platform("finding the peer"))?
            .await
            .map_err(BleError::platform("finding the peer"))?;
        let found = device
            .GetRfcommServicesForIdWithCacheModeAsync(&self.id, BluetoothCacheMode::Uncached)
            .map_err(BleError::platform("looking up the peer's RFCOMM service"))?
            .await
            .map_err(BleError::platform("looking up the peer's RFCOMM service"))?;
        // The list is not `Send`: take the service out before the next await.
        let service = found
            .Services()
            .and_then(|services| services.GetAt(0))
            .map_err(|_| BleError::Unsupported("the peer offers no Quick Share RFCOMM service"))?;
        let socket = StreamSocket::new().map_err(BleError::platform("opening an RFCOMM socket"))?;
        socket
            .ConnectWithProtectionLevelAsync(
                &service
                    .ConnectionHostName()
                    .map_err(BleError::platform("connecting over RFCOMM"))?,
                &service
                    .ConnectionServiceName()
                    .map_err(BleError::platform("connecting over RFCOMM"))?,
                SocketProtectionLevel::PlainSocket,
            )
            .map_err(BleError::platform("connecting over RFCOMM"))?
            .await
            .map_err(BleError::platform("connecting over RFCOMM"))?;
        Ok(bridge(socket, &Handle::current()))
    }

    pub(super) async fn accept(&self) -> Option<(Stream, BluetoothAddress)> {
        self.incoming.lock().await.recv().await
    }
}

/// A tokio duplex fed by `socket`, and feeding it. `WinRT` stream
/// interfaces are not `Send`, so each direction runs on its own thread and
/// waits on the socket there; `runtime` drives the duplex side.
fn bridge(socket: StreamSocket, runtime: &Handle) -> DuplexStream {
    let (ours, theirs) = tokio::io::duplex(BRIDGE_BUFFER);
    let (mut from_app, mut to_app) = tokio::io::split(theirs);
    let reader = socket.clone();
    let runtime_in = runtime.clone();
    let spawned = std::thread::Builder::new()
        .name("rfcomm-read".into())
        .spawn(move || {
            let read = || {
                let input = reader.InputStream()?;
                let buffer = Buffer::Create(READ_CHUNK)?;
                let filled = input
                    .ReadAsync(&buffer, READ_CHUNK, InputStreamOptions::Partial)?
                    .join()?;
                let mut bytes = vec![0; filled.Length()? as usize];
                DataReader::FromBuffer(&filled)?.ReadBytes(&mut bytes)?;
                Ok::<_, windows::core::Error>(bytes)
            };
            loop {
                match read() {
                    Ok(bytes) if bytes.is_empty() => break,
                    Ok(bytes) => {
                        if runtime_in.block_on(to_app.write_all(&bytes)).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        tracing::debug!("RFCOMM read: {err}");
                        break;
                    }
                }
            }
            let _ = runtime_in.block_on(to_app.shutdown());
        });
    if let Err(err) = spawned {
        tracing::warn!("cannot start the RFCOMM reader: {err}");
    }
    let runtime_out = runtime.clone();
    let spawned = std::thread::Builder::new()
        .name("rfcomm-write".into())
        .spawn(move || {
            let mut chunk = vec![0; READ_CHUNK as usize];
            loop {
                let len = match runtime_out.block_on(from_app.read(&mut chunk)) {
                    Ok(0) | Err(_) => break,
                    Ok(len) => len,
                };
                let write = || {
                    let output = socket.OutputStream()?;
                    let writer = DataWriter::new()?;
                    writer.WriteBytes(&chunk[..len])?;
                    output.WriteAsync(&writer.DetachBuffer()?)?.join()?;
                    output.FlushAsync()?.join()?;
                    Ok::<_, windows::core::Error>(())
                };
                if let Err(err) = write() {
                    tracing::debug!("RFCOMM write: {err}");
                    break;
                }
            }
            let _ = socket.Close();
        });
    if let Err(err) = spawned {
        tracing::warn!("cannot start the RFCOMM writer: {err}");
    }
    ours
}

const fn uuid() -> GUID {
    GUID::from_u128(NEARBY_SHARING_RFCOMM_UUID.as_u128())
}

/// `WinRT` addresses are the six bytes in the low end of a `u64`.
const fn address_bytes(address: u64) -> BluetoothAddress {
    let bytes = address.to_be_bytes();
    [bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7]]
}

fn address_u64(address: BluetoothAddress) -> u64 {
    address
        .iter()
        .fold(0, |value, byte| (value << 8) | u64::from(*byte))
}

/// `(AA:BB:CC:DD:EE:FF)`, as `WinRT` names a Bluetooth host.
fn parse_address(name: &str) -> BluetoothAddress {
    let mut address = [0; 6];
    let parts = name
        .trim_matches(|c| c == '(' || c == ')')
        .split(':')
        .filter_map(|part| u8::from_str_radix(part, 16).ok());
    for (slot, byte) in address.iter_mut().zip(parts) {
        *slot = byte;
    }
    address
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_round_trip_and_parse() {
        let mac = [0xC0, 0xBF, 0xBE, 0xB7, 0xB7, 0xF3];
        assert_eq!(address_u64(mac), 0xC0BF_BEB7_B7F3);
        assert_eq!(address_bytes(0xC0BF_BEB7_B7F3), mac);
        assert_eq!(parse_address("(C0:BF:BE:B7:B7:F3)"), mac);
    }
}
