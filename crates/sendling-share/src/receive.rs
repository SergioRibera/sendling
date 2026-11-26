//! The receiving side of a share.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sendling_connections::{
    Connection, ConnectionEvent, ConnectionHandle, IncomingFileChunk, PayloadId, PendingConnection,
};
use sendling_proto::Message;
use sendling_proto::sharing::{
    ConnectionResponseFrame, Frame, IntroductionFrame, connection_response_frame,
    v1_frame::FrameType,
};
use tokio::fs::File;
use tokio::io::AsyncWriteExt;

use crate::{Advertisement, DeviceType, ShareError, frames, paired_key, pin};

/// How long the sender has to introduce what it sends.
const INTRODUCTION_TIMEOUT: Duration = Duration::from_secs(15);
/// Silence tolerated between two payload chunks.
const TRANSFER_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// What the sender offers.
#[derive(Debug, Clone)]
pub struct Offer {
    pub sender_name: Option<String>,
    pub sender_device: DeviceType,
    pub files: Vec<OfferedFile>,
    pub texts: Vec<OfferedText>,
    /// Wi-Fi credentials, apps and streams: listed by the sender, not
    /// supported here.
    pub unsupported: usize,
}

#[derive(Debug, Clone)]
pub struct OfferedFile {
    pub name: String,
    pub size: i64,
    pub mime_type: String,
    payload_id: PayloadId,
}

#[derive(Debug, Clone)]
pub struct OfferedText {
    /// A preview of the text, not the text itself.
    pub title: String,
    pub size: i64,
    payload_id: PayloadId,
}

/// What an accepted share produced.
#[derive(Debug, Default)]
pub struct Received {
    pub files: Vec<PathBuf>,
    pub texts: Vec<String>,
}

/// A share waiting for the user's decision.
#[derive(Debug)]
pub struct IncomingShare {
    connection: Connection,
    handle: ConnectionHandle,
    pin: String,
    offer: Offer,
}

/// Accept the connection, run the paired-key step and read the sender's
/// introduction.
///
/// # Errors
/// The connection fails, or the sender does not follow the protocol in time.
pub async fn receive(pending: PendingConnection) -> Result<IncomingShare, ShareError> {
    let pin = pin::four_digit_pin(pending.auth_token());
    let sender = pending
        .peer()
        .and_then(|peer| Advertisement::parse(&peer.info).ok());
    let mut connection = pending.accept().await?;
    let handle = connection.handle();

    paired_key::exchange(&mut connection, &handle).await?;
    let introduction = frames::read_kind(
        &mut connection,
        FrameType::Introduction,
        INTRODUCTION_TIMEOUT,
        "Introduction",
    )
    .await?
    .introduction
    .unwrap_or_default();

    let offer = Offer::new(sender, introduction);
    Ok(IncomingShare {
        connection,
        handle,
        pin,
        offer,
    })
}

impl Offer {
    fn new(sender: Option<Advertisement>, introduction: IntroductionFrame) -> Self {
        let files = introduction
            .file_metadata
            .into_iter()
            .map(|file| OfferedFile {
                name: file.name.unwrap_or_default(),
                size: file.size.unwrap_or_default(),
                mime_type: file.mime_type.unwrap_or_default(),
                payload_id: PayloadId(file.payload_id.unwrap_or_default()),
            })
            .collect();
        let texts = introduction
            .text_metadata
            .into_iter()
            .map(|text| OfferedText {
                title: text.text_title.unwrap_or_default(),
                size: text.size.unwrap_or_default(),
                payload_id: PayloadId(text.payload_id.unwrap_or_default()),
            })
            .collect();
        let unsupported = introduction.wifi_credentials_metadata.len()
            + introduction.app_metadata.len()
            + introduction.stream_metadata.len();
        Self {
            sender_name: sender.as_ref().and_then(|ad| ad.name.clone()),
            sender_device: sender.map_or(DeviceType::Unknown, |ad| ad.device_type),
            files,
            texts,
            unsupported,
        }
    }
}

enum Target {
    File {
        path: PathBuf,
        file: File,
        written: i64,
    },
    Text,
}

impl IncomingShare {
    /// The PIN to compare with the sender's screen.
    #[must_use]
    pub fn pin(&self) -> &str {
        &self.pin
    }

    #[must_use]
    pub const fn offer(&self) -> &Offer {
        &self.offer
    }

    /// Accept: create every offered file in `directory` (never
    /// overwriting; a numbered name is picked instead), receive them and the
    /// texts, then disconnect.
    ///
    /// # Errors
    /// A file cannot be created or written (partial files are removed), the
    /// sender cancels or disconnects, or stalls for a minute.
    pub async fn accept(mut self, directory: &Path) -> Result<Received, ShareError> {
        let mut targets = HashMap::new();
        for offered in &self.offer.files {
            let path = unique_path(directory, &offered.name).await;
            let file = File::options()
                .write(true)
                .create_new(true)
                .open(&path)
                .await
                .map_err(|source| ShareError::CreateFile {
                    path: path.clone(),
                    source,
                })?;
            targets.insert(
                offered.payload_id,
                Target::File {
                    path,
                    file,
                    written: 0,
                },
            );
        }
        for text in &self.offer.texts {
            targets.insert(text.payload_id, Target::Text);
        }

        self.respond(connection_response_frame::Status::Accept)
            .await?;
        let result = receive_payloads(&mut self.connection, &mut targets).await;
        if result.is_err() {
            for target in targets.into_values() {
                if let Target::File { path, .. } = target {
                    let _ = tokio::fs::remove_file(&path).await;
                }
            }
        }
        self.handle.disconnect().await;
        result
    }

    /// Decline and disconnect.
    ///
    /// # Errors
    /// The response cannot be sent.
    pub async fn reject(self) -> Result<(), ShareError> {
        let sent = self
            .respond(connection_response_frame::Status::Reject)
            .await;
        self.handle.disconnect().await;
        sent
    }

    async fn respond(&self, status: connection_response_frame::Status) -> Result<(), ShareError> {
        let frame = frames::v1(FrameType::Response, |v1| {
            v1.connection_response = Some(ConnectionResponseFrame {
                status: Some(status.into()),
                ..ConnectionResponseFrame::default()
            });
        });
        frames::write(&self.handle, &frame).await
    }
}

async fn receive_payloads(
    connection: &mut Connection,
    targets: &mut HashMap<PayloadId, Target>,
) -> Result<Received, ShareError> {
    let mut received = Received::default();
    let mut remaining = targets.len();
    while remaining > 0 {
        let event = tokio::time::timeout(TRANSFER_IDLE_TIMEOUT, connection.next_event())
            .await
            .map_err(|_| ShareError::Timeout("payload data"))?;
        match event {
            Some(ConnectionEvent::FileChunk(chunk)) => {
                if write_chunk(targets, chunk, &mut received).await? {
                    remaining -= 1;
                }
            }
            Some(ConnectionEvent::Bytes { id, data }) => match targets.remove(&id) {
                Some(Target::Text) => {
                    received
                        .texts
                        .push(String::from_utf8_lossy(&data).into_owned());
                    remaining -= 1;
                }
                Some(other) => {
                    targets.insert(id, other);
                    tracing::warn!(?id, "BYTES for a file payload; ignoring");
                }
                None => {
                    let frame = Frame::decode(data.as_slice()).map_err(ShareError::Decode)?;
                    let v1 = frame.v1.unwrap_or_default();
                    if frames::kind(&v1) == Some(FrameType::Cancel) {
                        return Err(ShareError::Canceled);
                    }
                    tracing::debug!(
                        "ignoring sharing frame {:?} during transfer",
                        frames::kind(&v1)
                    );
                }
            },
            Some(ConnectionEvent::PayloadCanceled(_)) => return Err(ShareError::Canceled),
            Some(ConnectionEvent::Disconnected(_)) | None => return Err(ShareError::Disconnected),
        }
    }
    Ok(received)
}

/// Write one chunk; `true` when it completed its file.
async fn write_chunk(
    targets: &mut HashMap<PayloadId, Target>,
    chunk: IncomingFileChunk,
    received: &mut Received,
) -> Result<bool, ShareError> {
    let Some(Target::File {
        path,
        file,
        written,
    }) = targets.get_mut(&chunk.id)
    else {
        tracing::warn!(id = ?chunk.id, "chunk for a payload that was not offered");
        return Ok(false);
    };
    if chunk.offset != *written {
        tracing::warn!(id = ?chunk.id, offset = chunk.offset, written = *written, "out-of-order chunk");
        return Err(ShareError::Canceled);
    }
    file.write_all(&chunk.data)
        .await
        .map_err(|source| ShareError::WriteFile {
            path: path.clone(),
            source,
        })?;
    *written += i64::try_from(chunk.data.len()).unwrap_or(i64::MAX);
    if !chunk.last {
        return Ok(false);
    }
    file.flush().await.map_err(|source| ShareError::WriteFile {
        path: path.clone(),
        source,
    })?;
    if let Some(Target::File { path, .. }) = targets.remove(&chunk.id) {
        received.files.push(path);
    }
    Ok(true)
}

/// `directory/name`, with the name reduced to a single safe component and
/// ` (n)` added before the extension when the file exists.
async fn unique_path(directory: &Path, offered: &str) -> PathBuf {
    let name = sanitize(offered);
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem.to_owned(), format!(".{ext}")),
        _ => (name.clone(), String::new()),
    };
    let mut candidate = directory.join(&name);
    let mut n = 1;
    while tokio::fs::try_exists(&candidate).await.unwrap_or(true) {
        candidate = directory.join(format!("{stem} ({n}){extension}"));
        n += 1;
    }
    candidate
}

/// The last path component of a peer-supplied name, without separators,
/// control characters or a leading dot run that could hide or escape.
fn sanitize(offered: &str) -> String {
    let last = offered.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = last
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').to_owned();
    if cleaned.is_empty() {
        "received-file".to_owned()
    } else {
        cleaned
    }
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File { path, written, .. } => write!(f, "File({}, {written})", path.display()),
            Self::Text => f.write_str("Text"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_escape_the_directory() {
        assert_eq!(sanitize("../../etc/passwd"), "passwd");
        assert_eq!(sanitize("..\\..\\boot.ini"), "boot.ini");
        assert_eq!(sanitize(".."), "received-file");
        assert_eq!(sanitize("..hidden"), "hidden");
        assert_eq!(sanitize("photo:1?.jpg"), "photo1.jpg");
        assert_eq!(sanitize("IMG_0001.HEIC"), "IMG_0001.HEIC");
    }
}
