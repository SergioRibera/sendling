//! The sending side of a share.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sendling_connections::{ConnectionEvent, PayloadId, PendingConnection};
use sendling_proto::sharing::{
    FileMetadata, IntroductionFrame, connection_response_frame, file_metadata,
    introduction_frame::SharingUseCase, v1_frame::FrameType,
};

use crate::{ShareError, frames, paired_key, pin};

/// How long the receiver has to accept on its screen (Nearby's
/// `kReadResponseFrameTimeout`).
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);
/// After the last byte, the receiver closes; give it this long.
const DISCONNECTION_DELAY: Duration = Duration::from_secs(60);

/// A local file to offer.
#[derive(Debug, Clone)]
pub struct FileToSend {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub mime_type: String,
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
        })
    }
}

#[derive(Debug)]
pub enum SendOutcome {
    Delivered,
    Declined(String),
}

/// Accept the connection, run the paired-key step, offer `files`, and send
/// them once the receiver accepts. `on_pin` gets the PIN as soon as it is
/// known, to show while the receiver decides.
///
/// # Errors
/// The connection fails, a file cannot be read, or the receiver does not
/// answer in time.
pub async fn send(
    pending: PendingConnection,
    files: &[FileToSend],
    on_pin: impl FnOnce(&str),
) -> Result<SendOutcome, ShareError> {
    on_pin(&pin::four_digit_pin(pending.auth_token()));
    let mut connection = pending.accept().await?;
    let handle = connection.handle();
    paired_key::exchange(&mut connection, &handle).await?;

    let payloads: Vec<PayloadId> = files.iter().map(|_| PayloadId::random()).collect();
    let introduction = frames::v1(FrameType::Introduction, |v1| {
        v1.introduction = Some(IntroductionFrame {
            file_metadata: files
                .iter()
                .zip(&payloads)
                .map(|(file, payload)| FileMetadata {
                    name: Some(file.name.clone()),
                    r#type: Some(file_type(&file.mime_type).into()),
                    payload_id: Some(payload.0),
                    size: Some(i64::try_from(file.size).unwrap_or(i64::MAX)),
                    mime_type: Some(file.mime_type.clone()),
                    id: Some(PayloadId::random().0),
                    ..FileMetadata::default()
                })
                .collect(),
            start_transfer: Some(true),
            use_case: Some(SharingUseCase::NearbyShare.into()),
            ..IntroductionFrame::default()
        });
    });
    frames::write(&handle, &introduction).await?;

    let response = frames::read_kind(
        &mut connection,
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
    if status != connection_response_frame::Status::Accept {
        handle.disconnect().await;
        return Ok(SendOutcome::Declined(format!("{status:?}")));
    }

    for (file, payload) in files.iter().zip(&payloads) {
        let source =
            tokio::fs::File::open(&file.path)
                .await
                .map_err(|source| ShareError::ReadFile {
                    path: file.path.clone(),
                    source,
                })?;
        tracing::info!(name = %file.name, size = file.size, "sending");
        handle
            .send_file(*payload, &file.name, file.size, source)
            .await?;
    }

    // The receiver disconnects once it has everything.
    let wait = async {
        while let Some(event) = connection.next_event().await {
            if matches!(event, ConnectionEvent::Disconnected(_)) {
                break;
            }
        }
    };
    if tokio::time::timeout(DISCONNECTION_DELAY, wait)
        .await
        .is_err()
    {
        handle.disconnect().await;
    }
    Ok(SendOutcome::Delivered)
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
