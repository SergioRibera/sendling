//! The sending side of a share.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sendling_connections::{
    Connection, ConnectionEvent, ConnectionHandle, PayloadId, PendingConnection,
};
use sendling_proto::Message;
use sendling_proto::sharing::{
    FileMetadata, Frame, IntroductionFrame, TextMetadata, WifiCredentialsMetadata,
    connection_response_frame, file_metadata, introduction_frame::SharingUseCase, text_metadata,
    v1_frame::FrameType, wifi_credentials_metadata::SecurityType,
};

use crate::{Decline, Progress, ShareError, WifiNetwork, frames, paired_key, pin};

/// How long the receiver has to accept on its screen (Nearby's
/// `kReadResponseFrameTimeout`).
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);
/// After the last byte, the receiver closes; give it this long.
const DISCONNECTION_DELAY: Duration = Duration::from_secs(60);
/// A write that fails because the peer left: how long its reader has to
/// say why (a cancel, a disconnection).
const PEER_REASON_DELAY: Duration = Duration::from_secs(2);
/// Quick Share shows a short preview of a text before it is accepted.
const TEXT_TITLE_CHARS: usize = 64;

/// A local file to offer.
#[derive(Debug, Clone)]
pub struct FileToSend {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub mime_type: String,
    /// Folder the receiver recreates the file in, `/`-separated.
    pub parent_folder: Option<String>,
}

/// Everything one share carries.
#[derive(Debug, Clone, Default)]
pub struct Share {
    pub files: Vec<FileToSend>,
    pub texts: Vec<String>,
    pub wifi: Vec<WifiNetwork>,
}

impl FileToSend {
    /// Describe the regular file at `path`.
    ///
    /// # Errors
    /// The file cannot be inspected.
    pub async fn from_path(path: &Path) -> Result<Self, ShareError> {
        let metadata = tokio::fs::metadata(path)
            .await
            .map_err(|source| ShareError::ReadFile {
                path: path.to_owned(),
                source,
            })?;
        let name = path
            .file_name()
            .map_or_else(|| "file".to_owned(), |n| n.to_string_lossy().into_owned());
        Ok(Self {
            path: path.to_owned(),
            mime_type: mime_type(&name).to_owned(),
            name,
            size: metadata.len(),
            parent_folder: None,
        })
    }
}

impl Share {
    /// Add a file, or every file under a directory with its layout kept
    /// (the directory itself becomes the top folder on the receiver).
    ///
    /// # Errors
    /// A path cannot be read.
    pub async fn add_path(&mut self, path: &Path) -> Result<(), ShareError> {
        let metadata = tokio::fs::metadata(path)
            .await
            .map_err(|source| ShareError::ReadFile {
                path: path.to_owned(),
                source,
            })?;
        if !metadata.is_dir() {
            self.files.push(FileToSend::from_path(path).await?);
            return Ok(());
        }
        let root = path
            .file_name()
            .map_or_else(|| "folder".to_owned(), |n| n.to_string_lossy().into_owned());
        let mut pending = vec![(path.to_owned(), root)];
        while let Some((dir, folder)) = pending.pop() {
            let mut entries =
                tokio::fs::read_dir(&dir)
                    .await
                    .map_err(|source| ShareError::ReadFile {
                        path: dir.clone(),
                        source,
                    })?;
            while let Some(entry) =
                entries
                    .next_entry()
                    .await
                    .map_err(|source| ShareError::ReadFile {
                        path: dir.clone(),
                        source,
                    })?
            {
                let entry_path = entry.path();
                let file_type = entry
                    .file_type()
                    .await
                    .map_err(|source| ShareError::ReadFile {
                        path: entry_path.clone(),
                        source,
                    })?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if file_type.is_dir() {
                    pending.push((entry_path, format!("{folder}/{name}")));
                } else if file_type.is_file() {
                    let mut file = FileToSend::from_path(&entry_path).await?;
                    file.parent_folder = Some(folder.clone());
                    self.files.push(file);
                }
            }
        }
        Ok(())
    }

    fn total_size(&self) -> u64 {
        let files: u64 = self.files.iter().map(|f| f.size).sum();
        let texts: u64 = self.texts.iter().map(|t| t.len() as u64).sum();
        files + texts
    }
}

#[derive(Debug)]
pub enum SendOutcome {
    Delivered,
    Declined(Decline),
    /// `cancel` resolved; the receiver was told.
    Canceled,
}

/// Accept the connection, run the paired-key step, offer `share`, and send
/// it once the receiver accepts.
///
/// `on_pin` gets the PIN as soon as it is known, `on_progress` the bytes
/// sent after each chunk; resolving `cancel` stops the share and tells the
/// receiver.
///
/// # Errors
/// The connection fails, a file cannot be read, the receiver does not
/// answer in time, or it cancels.
pub async fn send(
    pending: PendingConnection,
    share: &Share,
    on_pin: impl FnOnce(&str),
    mut on_progress: impl FnMut(Progress),
    cancel: impl Future<Output = ()>,
) -> Result<SendOutcome, ShareError> {
    on_pin(&pin::four_digit_pin(pending.auth_token()));
    let mut connection = pending.accept().await?;
    let handle = connection.handle();
    let mut cancel = std::pin::pin!(cancel);

    let offered = tokio::select! {
        offered = offer(&mut connection, &handle, share) => Some(offered?),
        () = &mut cancel => None,
    };
    let Some(offered) = offered else {
        frames::cancel(&mut connection, &handle, []).await;
        return Ok(SendOutcome::Canceled);
    };
    let ids = match offered {
        Ok(ids) => ids,
        Err(decline) => {
            handle.disconnect().await;
            return Ok(SendOutcome::Declined(decline));
        }
    };

    let total = share.total_size();
    let transfer = transfer(&handle, share, &ids, total, &mut on_progress);
    let canceled = tokio::select! {
        sent = transfer => {
            if let Err(err) = sent {
                return Err(peer_reason(&mut connection, err).await);
            }
            tracing::info!("every payload sent");
            false
        }
        failed = watch_peer(&mut connection) => return Err(failed),
        () = &mut cancel => true,
    };
    if canceled {
        frames::cancel(&mut connection, &handle, ids).await;
        return Ok(SendOutcome::Canceled);
    }

    // The receiver disconnects once it has everything. Sending ends when
    // the last frame is in the socket, so a cancel can still come after.
    match tokio::time::timeout(DISCONNECTION_DELAY, watch_peer(&mut connection)).await {
        Ok(ShareError::Canceled) => return Err(ShareError::Canceled),
        Ok(_) => {}
        Err(_) => handle.disconnect().await,
    }
    Ok(SendOutcome::Delivered)
}

/// Payload ids, files first, then texts, then Wi-Fi networks, derived once
/// so the introduction and the transfer agree.
fn offered_ids(share: &Share) -> Vec<PayloadId> {
    (0..share.files.len() + share.texts.len() + share.wifi.len())
        .map(|_| PayloadId::random())
        .collect()
}

async fn offer(
    connection: &mut Connection,
    handle: &ConnectionHandle,
    share: &Share,
) -> Result<Result<Vec<PayloadId>, Decline>, ShareError> {
    paired_key::exchange(connection, handle).await?;
    let ids = offered_ids(share);
    let (file_ids, rest) = ids.split_at(share.files.len());
    let (text_ids, wifi_ids) = rest.split_at(share.texts.len());
    let introduction = frames::v1(FrameType::Introduction, |v1| {
        v1.introduction = Some(IntroductionFrame {
            file_metadata: share
                .files
                .iter()
                .zip(file_ids)
                .map(|(file, payload)| FileMetadata {
                    name: Some(file.name.clone()),
                    r#type: Some(file_type(&file.mime_type).into()),
                    payload_id: Some(payload.0),
                    size: Some(i64::try_from(file.size).unwrap_or(i64::MAX)),
                    mime_type: Some(file.mime_type.clone()),
                    id: Some(PayloadId::random().0),
                    parent_folder: file.parent_folder.clone(),
                    ..FileMetadata::default()
                })
                .collect(),
            text_metadata: share
                .texts
                .iter()
                .zip(text_ids)
                .map(|(text, payload)| TextMetadata {
                    text_title: Some(text.chars().take(TEXT_TITLE_CHARS).collect()),
                    r#type: Some(text_type(text).into()),
                    payload_id: Some(payload.0),
                    size: Some(i64::try_from(text.len()).unwrap_or(i64::MAX)),
                    id: Some(PayloadId::random().0),
                    ..TextMetadata::default()
                })
                .collect(),
            wifi_credentials_metadata: share
                .wifi
                .iter()
                .zip(wifi_ids)
                .map(|(network, payload)| WifiCredentialsMetadata {
                    ssid: Some(network.ssid.clone()),
                    security_type: Some(SecurityType::from(network.security).into()),
                    payload_id: Some(payload.0),
                    id: Some(PayloadId::random().0),
                })
                .collect(),
            start_transfer: Some(true),
            use_case: Some(SharingUseCase::NearbyShare.into()),
            ..IntroductionFrame::default()
        });
    });
    frames::write(handle, &introduction).await?;

    let response = frames::read_kind(
        connection,
        FrameType::Response,
        RESPONSE_TIMEOUT,
        "Response",
    )
    .await?
    .connection_response
    .unwrap_or_default();
    let status = response
        .status
        .and_then(|s| connection_response_frame::Status::try_from(s).ok())
        .unwrap_or(connection_response_frame::Status::Unknown);
    Ok(Decline::from_status(status).map_or(Ok(ids), Err))
}

async fn transfer(
    handle: &ConnectionHandle,
    share: &Share,
    ids: &[PayloadId],
    total: u64,
    on_progress: &mut impl FnMut(Progress),
) -> Result<(), ShareError> {
    let (file_ids, rest) = ids.split_at(share.files.len());
    let (text_ids, wifi_ids) = rest.split_at(share.texts.len());
    let mut done = 0;
    for (file, payload) in share.files.iter().zip(file_ids) {
        let source =
            tokio::fs::File::open(&file.path)
                .await
                .map_err(|source| ShareError::ReadFile {
                    path: file.path.clone(),
                    source,
                })?;
        tracing::info!(size = file.size, "sending a file");
        tracing::debug!(name = %file.name, "sending");
        handle
            .send_file(*payload, &file.name, file.size, source, |sent| {
                on_progress(Progress {
                    transferred: done + sent,
                    total,
                });
            })
            .await?;
        done += file.size;
    }
    for (text, payload) in share.texts.iter().zip(text_ids) {
        handle
            .send_bytes_as(*payload, text.as_bytes().to_vec())
            .await?;
        done += text.len() as u64;
        on_progress(Progress {
            transferred: done,
            total,
        });
    }
    for (network, payload) in share.wifi.iter().zip(wifi_ids) {
        handle
            .send_bytes_as(*payload, network.credentials().encode_to_vec())
            .await?;
    }
    Ok(())
}

/// What a failed write means: the peer's cancel or departure when its
/// reader reports one, else the write's own error.
async fn peer_reason(connection: &mut Connection, error: ShareError) -> ShareError {
    if !matches!(error, ShareError::Connection(_)) {
        return error;
    }
    tokio::time::timeout(PEER_REASON_DELAY, watch_peer(connection))
        .await
        .unwrap_or(error)
}

/// Resolves when the receiver cancels or goes away mid-transfer.
async fn watch_peer(connection: &mut Connection) -> ShareError {
    loop {
        match connection.next_event().await {
            Some(ConnectionEvent::Bytes { data, .. }) => {
                let kind = Frame::decode(data.as_slice())
                    .ok()
                    .and_then(|frame| frame.v1)
                    .and_then(|v1| frames::kind(&v1));
                if kind == Some(FrameType::Cancel) {
                    return ShareError::Canceled;
                }
            }
            Some(ConnectionEvent::PayloadCanceled(_)) => return ShareError::Canceled,
            Some(ConnectionEvent::Disconnected(_)) | None => return ShareError::Disconnected,
            Some(ConnectionEvent::FileChunk(_)) => {}
        }
    }
}

fn text_type(text: &str) -> text_metadata::Type {
    let trimmed = text.trim();
    let is_url = (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        && !trimmed.contains(char::is_whitespace);
    if is_url {
        text_metadata::Type::Url
    } else {
        text_metadata::Type::Text
    }
}

fn file_type(mime: &str) -> file_metadata::Type {
    match mime.split('/').next() {
        Some("image") => file_metadata::Type::Image,
        Some("video") => file_metadata::Type::Video,
        Some("audio") => file_metadata::Type::Audio,
        _ if mime == "application/vnd.android.package-archive" => file_metadata::Type::AndroidApp,
        _ => file_metadata::Type::Unknown,
    }
}

/// Enough types for the receiver to pick an app; everything else is
/// `application/octet-stream`.
fn mime_type(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match extension.as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("heic") => "image/heic",
        Some("mp4") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("mkv") => "video/x-matroska",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("wav") => "audio/wav",
        Some("pdf") => "application/pdf",
        Some("txt") => "text/plain",
        Some("zip") => "application/zip",
        Some("apk") => "application/vnd.android.package-archive",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_urls_and_prose_is_text() {
        assert_eq!(
            text_type("https://sergioribera.rs"),
            text_metadata::Type::Url
        );
        assert_eq!(text_type(" http://a.b/c "), text_metadata::Type::Url);
        assert_eq!(text_type("see https://a.b"), text_metadata::Type::Text);
        assert_eq!(text_type("hola"), text_metadata::Type::Text);
    }
}
