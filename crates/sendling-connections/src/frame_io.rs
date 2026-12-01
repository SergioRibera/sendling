//! Length-prefixed framing: every frame on the socket is a big-endian
//! `int32` length followed by that many bytes. After the handshake the bytes
//! are a `SecureMessage`; before it, a plain `OfflineFrame` or UKEY2 message.

use sendling_proto::Message;
use sendling_proto::connections::{OfflineFrame, V1Frame, v1_frame::FrameType};
use sendling_ukey2::{D2dOpener, D2dSealer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::ConnectionError;
use crate::transport::{BoxedReader, BoxedWriter};

/// Largest frame accepted from a peer. File chunks are well under 1 MiB;
/// the cap only bounds what a hostile length prefix can make us allocate.
const MAX_FRAME_LEN: u32 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Encryption {
    /// Frames before encryption is enabled, and `KEEP_ALIVE` / `DISCONNECTION`
    /// frames a peer sends in clear on an encrypted channel.
    Plain,
    Sealed,
}

pub(crate) struct FrameReader {
    inner: BoxedReader,
    opener: Option<D2dOpener>,
}

pub(crate) struct FrameWriter {
    inner: BoxedWriter,
    sealer: Option<D2dSealer>,
}

impl FrameReader {
    pub(crate) fn new(inner: BoxedReader) -> Self {
        Self {
            inner,
            opener: None,
        }
    }

    pub(crate) const fn enable_encryption(&mut self, opener: D2dOpener) {
        self.opener = Some(opener);
    }

    /// Read from `inner` from now on, with the same decryption state (a
    /// bandwidth upgrade keeps the keys and sequence numbers).
    /// Read frames in clear from now on.
    pub(crate) const fn disable_encryption(&mut self) {
        self.opener = None;
    }

    pub(crate) fn replace_transport(&mut self, inner: BoxedReader) -> BoxedReader {
        std::mem::replace(&mut self.inner, inner)
    }

    pub(crate) fn into_inner(self) -> BoxedReader {
        self.inner
    }

    pub(crate) async fn read_raw(&mut self) -> Result<Vec<u8>, ConnectionError> {
        let len = self
            .inner
            .read_u32()
            .await
            .map_err(ConnectionError::io("reading a frame length"))?;
        if len > MAX_FRAME_LEN {
            return Err(ConnectionError::FrameTooLarge {
                len,
                max: MAX_FRAME_LEN,
            });
        }
        let mut buf = vec![0; len as usize];
        self.inner
            .read_exact(&mut buf)
            .await
            .map_err(ConnectionError::io("reading a frame"))?;
        Ok(buf)
    }

    pub(crate) async fn read_frame(
        &mut self,
    ) -> Result<(OfflineFrame, Encryption), ConnectionError> {
        let raw = self.read_raw().await?;
        let Some(opener) = self.opener.as_mut() else {
            let frame = OfflineFrame::decode(raw.as_slice())
                .inspect_err(|_| {
                    tracing::debug!(len = raw.len(), bytes = %Hex(&raw), "undecodable plain frame");
                })
                .map_err(ConnectionError::decode("OfflineFrame"))?;
            return Ok((frame, Encryption::Plain));
        };
        match opener.open(&raw) {
            Ok(plain) => {
                let frame = OfflineFrame::decode(plain.as_slice())
                    .map_err(ConnectionError::decode("OfflineFrame"))?;
                Ok((frame, Encryption::Sealed))
            }
            Err(err) => {
                // Nearby lets KEEP_ALIVE and DISCONNECTION through in clear
                // even after encryption is on; anything else is an attack
                // or a desync.
                match OfflineFrame::decode(raw.as_slice()) {
                    Ok(frame)
                        if matches!(
                            frame_type(&frame),
                            Some(FrameType::KeepAlive | FrameType::Disconnection)
                        ) =>
                    {
                        Ok((frame, Encryption::Plain))
                    }
                    _ => Err(err.into()),
                }
            }
        }
    }
}

impl FrameWriter {
    pub(crate) fn new(inner: BoxedWriter) -> Self {
        Self {
            inner,
            sealer: None,
        }
    }

    pub(crate) const fn enable_encryption(&mut self, sealer: D2dSealer) {
        self.sealer = Some(sealer);
    }

    /// Write to `inner` from now on, with the same encryption state.
    /// Write frames in clear from now on.
    pub(crate) const fn disable_encryption(&mut self) {
        self.sealer = None;
    }

    pub(crate) fn replace_transport(&mut self, inner: BoxedWriter) -> BoxedWriter {
        std::mem::replace(&mut self.inner, inner)
    }

    pub(crate) fn into_inner(self) -> BoxedWriter {
        self.inner
    }

    /// Write `frame` unencrypted even on an encrypted channel: the closing
    /// DISCONNECTION of a channel being replaced goes out in clear.
    pub(crate) async fn write_plain_frame(
        &mut self,
        frame: &OfflineFrame,
    ) -> Result<(), ConnectionError> {
        self.write_raw(&frame.encode_to_vec()).await
    }

    pub(crate) async fn write_raw(&mut self, data: &[u8]) -> Result<(), ConnectionError> {
        let len = u32::try_from(data.len()).map_err(|_| ConnectionError::FrameTooLarge {
            len: u32::MAX,
            max: MAX_FRAME_LEN,
        })?;
        self.inner
            .write_u32(len)
            .await
            .map_err(ConnectionError::io("writing a frame length"))?;
        self.inner
            .write_all(data)
            .await
            .map_err(ConnectionError::io("writing a frame"))?;
        self.inner
            .flush()
            .await
            .map_err(ConnectionError::io("flushing a frame"))
    }

    pub(crate) async fn write_frame(
        &mut self,
        frame: &OfflineFrame,
    ) -> Result<(), ConnectionError> {
        let plain = frame.encode_to_vec();
        match self.sealer.as_mut() {
            Some(sealer) => {
                let message = sealer.seal(&plain);
                self.write_raw(&message).await
            }
            None => self.write_raw(&plain).await,
        }
    }

    pub(crate) async fn shutdown(&mut self) {
        if let Err(err) = self.inner.shutdown().await {
            tracing::debug!("socket shutdown: {err}");
        }
    }
}

pub(crate) fn frame_type(frame: &OfflineFrame) -> Option<FrameType> {
    frame
        .v1
        .as_ref()
        .and_then(|v1| v1.r#type)
        .and_then(|t| FrameType::try_from(t).ok())
}

pub(crate) fn v1(frame: OfflineFrame) -> V1Frame {
    frame.v1.unwrap_or_default()
}

impl std::fmt::Debug for FrameReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameReader")
            .field("encrypted", &self.opener.is_some())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for FrameWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameWriter")
            .field("encrypted", &self.sealer.is_some())
            .finish_non_exhaustive()
    }
}

/// The first bytes of a frame in hex, for logs.
struct Hex<'a>(&'a [u8]);

impl std::fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const SHOWN: usize = 512;
        for byte in self.0.iter().take(SHOWN) {
            write!(f, "{byte:02x}")?;
        }
        if self.0.len() > SHOWN {
            f.write_str("…")?;
        }
        Ok(())
    }
}
