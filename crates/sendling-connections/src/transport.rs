use tokio::io::{AsyncRead, AsyncWrite};

/// A byte stream a connection runs over: a TCP socket for Wi-Fi LAN, later
/// Bluetooth RFCOMM or a BLE L2CAP channel.
///
/// Connections hold their transport as a trait object: the medium is picked
/// at runtime, and one `Connection` type serves every medium.
pub trait Transport: AsyncRead + AsyncWrite + Send + Unpin + 'static {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> Transport for T {}

pub(crate) type BoxedReader = Box<dyn AsyncRead + Send + Unpin>;
pub(crate) type BoxedWriter = Box<dyn AsyncWrite + Send + Unpin>;

pub(crate) fn split(transport: impl Transport) -> (BoxedReader, BoxedWriter) {
    let (reader, writer) = tokio::io::split(transport);
    (Box::new(reader), Box::new(writer))
}
