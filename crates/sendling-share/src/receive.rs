//! The receiving side of a share.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sendling_connections::{
    Connection, ConnectionEvent, ConnectionHandle, IncomingFileChunk, PayloadId, PendingConnection,
};
use sendling_proto::Message;
use sendling_proto::sharing::{
    ConnectionResponseFrame, Frame, IntroductionFrame, WifiCredentials, connection_response_frame,
    v1_frame::FrameType,
};
use tokio::fs::File;
use tokio::io::AsyncWriteExt;

use crate::{
    Advertisement, Decline, DeviceType, Progress, ShareError, WifiNetwork, WifiSecurity, frames,
    paired_key, pin,
};

/// How long the sender has to introduce what it sends.
const INTRODUCTION_TIMEOUT: Duration = Duration::from_secs(15);
/// Silence tolerated between two payload chunks.
const TRANSFER_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Below this, a share is quicker over Bluetooth than the time a hotspot
/// takes to set up (Quick Share uses the same mark).
const HOTSPOT_THRESHOLD: u64 = 1_000_000;

/// What the sender offers.
#[derive(Debug, Clone)]
pub struct Offer {
    pub sender_name: Option<String>,
    pub sender_device: DeviceType,
    pub files: Vec<OfferedFile>,
    pub texts: Vec<OfferedText>,
    /// Wi-Fi networks; the password comes with the payload.
    pub wifi: Vec<OfferedWifi>,
    /// Apps and streams: listed by the sender, not supported here.
    pub unsupported: usize,
}

#[derive(Debug, Clone)]
pub struct OfferedFile {
    pub name: String,
    pub size: i64,
    pub mime_type: String,
    /// `/`-separated folder the sender keeps the file in, as sent.
    pub parent_folder: Option<String>,
    payload_id: PayloadId,
}

#[derive(Debug, Clone)]
pub struct OfferedText {
    /// A preview of the text, not the text itself.
    pub title: String,
    pub size: i64,
    payload_id: PayloadId,
}

#[derive(Debug, Clone)]
pub struct OfferedWifi {
    pub ssid: String,
    pub security: WifiSecurity,
    payload_id: PayloadId,
}

/// What an accepted share produced.
#[derive(Debug, Default)]
pub struct Received {
    pub files: Vec<PathBuf>,
    pub texts: Vec<String>,
    pub wifi: Vec<WifiNetwork>,
}

/// A share waiting for the user's decision.
#[derive(Debug)]
pub struct IncomingShare {
    connection: Connection,
    handle: ConnectionHandle,
    pin: String,
    offer: Offer,
    wants_hotspot: bool,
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
        wants_hotspot: false,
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
                parent_folder: file.parent_folder.filter(|folder| !folder.is_empty()),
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
        let wifi = introduction
            .wifi_credentials_metadata
            .into_iter()
            .map(|network| OfferedWifi {
                ssid: network.ssid.unwrap_or_default(),
                security: network.security_type.unwrap_or_default().into(),
                payload_id: PayloadId(network.payload_id.unwrap_or_default()),
            })
            .collect();
        let unsupported = introduction.app_metadata.len() + introduction.stream_metadata.len();
        Self {
            sender_name: sender.as_ref().and_then(|ad| ad.name.clone()),
            sender_device: sender.map_or(DeviceType::Unknown, |ad| ad.device_type),
            files,
            texts,
            wifi,
            unsupported,
        }
    }

    /// True when nothing offered can be received here.
    #[must_use]
    pub const fn is_unsupported(&self) -> bool {
        self.files.is_empty() && self.texts.is_empty() && self.wifi.is_empty()
    }

    /// Bytes of every file and text offered.
    #[must_use]
    pub fn total_size(&self) -> u64 {
        let files = self.files.iter().map(|f| f.size);
        let texts = self.texts.iter().map(|t| t.size);
        files
            .chain(texts)
            .map(|size| u64::try_from(size).unwrap_or_default())
            .sum()
    }
}

enum Target {
    File {
        path: PathBuf,
        file: File,
        written: i64,
    },
    Text,
    Wifi {
        ssid: String,
        security: WifiSecurity,
    },
}

impl IncomingShare {
    /// Ask the sender for its Wi-Fi hotspot once accepted, for shares
    /// large enough to be worth it. For connections over Bluetooth; the
    /// connection needs an upgrader to take the offer.
    pub const fn prefer_hotspot(&mut self) {
        self.wants_hotspot = true;
    }

    /// The PIN to compare with the sender's screen.
    #[must_use]
    pub fn pin(&self) -> &str {
        &self.pin
    }

    #[must_use]
    pub const fn offer(&self) -> &Offer {
        &self.offer
    }

    /// What the share needs and what the disk holding `directory` has free,
    /// to warn before asking the user.
    ///
    /// # Errors
    /// The free space cannot be read.
    pub async fn space(&self, directory: &Path) -> Result<Space, ShareError> {
        Ok(Space {
            needed: self.offer.total_size(),
            available: available_space(directory).await?,
        })
    }

    /// Accept: create every offered file under `directory`, inside the
    /// sender's folders (never overwriting; a numbered name is picked
    /// instead), receive them and the texts, then disconnect.
    ///
    /// When the share does not fit on the disk it is declined with
    /// `NOT_ENOUGH_SPACE` instead, as Quick Share does.
    ///
    /// `on_progress` gets the bytes received after each chunk; resolving
    /// `cancel` stops the transfer and tells the sender.
    ///
    /// # Errors
    /// The share does not fit ([`ShareError::NotEnoughSpace`]), a file
    /// cannot be created or written, the sender cancels or disconnects,
    /// stalls for a minute, or `cancel` resolves. Partial files are removed
    /// in every case.
    pub async fn accept(
        mut self,
        directory: &Path,
        mut on_progress: impl FnMut(Progress),
        cancel: impl Future<Output = ()>,
    ) -> Result<Received, ShareError> {
        let space = self.space(directory).await?;
        if !space.fits() {
            self.decline(Decline::NotEnoughSpace).await?;
            return Err(ShareError::NotEnoughSpace {
                needed: space.needed,
                available: space.available,
            });
        }

        let mut targets = HashMap::new();
        for offered in &self.offer.files {
            let folder = target_folder(directory, offered.parent_folder.as_deref());
            tokio::fs::create_dir_all(&folder)
                .await
                .map_err(|source| ShareError::CreateFile {
                    path: folder.clone(),
                    source,
                })?;
            let path = unique_path(&folder, &offered.name).await;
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
        for network in &self.offer.wifi {
            targets.insert(
                network.payload_id,
                Target::Wifi {
                    ssid: network.ssid.clone(),
                    security: network.security,
                },
            );
        }

        self.respond(connection_response_frame::Status::Accept)
            .await?;
        let total = self.offer.total_size();
        if self.wants_hotspot
            && total >= HOTSPOT_THRESHOLD
            && self
                .connection
                .peer()
                .is_some_and(|peer| peer.hosts_hotspot)
        {
            // The sender started the connection, so only it may host: ask.
            if let Err(err) = self.handle.request_hotspot(true).await {
                tracing::debug!("asking for the sender's hotspot: {err}");
            }
        }
        let received = tokio::select! {
            received = receive_payloads(&mut self.connection, &mut targets, total, &mut on_progress) => Some(received),
            () = cancel => None,
        };
        let result = if let Some(received) = received {
            received
        } else {
            // The payloads still pending are the ones being canceled.
            let pending: Vec<PayloadId> = targets.keys().copied().collect();
            frames::cancel(&mut self.connection, &self.handle, pending).await;
            Err(ShareError::CanceledLocally)
        };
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

    /// Decline (the user said no).
    ///
    /// # Errors
    /// The response cannot be sent.
    pub async fn reject(self) -> Result<(), ShareError> {
        self.decline(Decline::Rejected).await
    }

    /// Resolves once the sender gives up while this side is still
    /// deciding: it cancels ([`ShareError::Canceled`]) or goes away
    /// ([`ShareError::Disconnected`]). The sender sends nothing else
    /// before the answer, so whatever arrives meanwhile is dropped.
    /// Cancel-safe: drop it when the answer comes first.
    pub async fn sender_left(&mut self) -> ShareError {
        loop {
            match self.connection.next_event().await {
                Some(ConnectionEvent::Bytes { data, .. }) => {
                    let v1 = Frame::decode(data.as_slice())
                        .ok()
                        .and_then(|frame| frame.v1)
                        .unwrap_or_default();
                    if frames::kind(&v1) == Some(FrameType::Cancel) {
                        return ShareError::Canceled;
                    }
                }
                Some(ConnectionEvent::PayloadCanceled(_)) => return ShareError::Canceled,
                Some(ConnectionEvent::FileChunk(_)) => {
                    tracing::debug!("file data before the answer; ignoring");
                }
                Some(ConnectionEvent::Disconnected(_)) | None => return ShareError::Disconnected,
            }
        }
    }

    /// Decline with `reason` and disconnect.
    ///
    /// # Errors
    /// The response cannot be sent.
    pub async fn decline(self, reason: Decline) -> Result<(), ShareError> {
        let sent = self.respond(reason.to_status()).await;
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
    total: u64,
    on_progress: &mut impl FnMut(Progress),
) -> Result<Received, ShareError> {
    let mut received = Received::default();
    let mut remaining = targets.len();
    let mut transferred: u64 = 0;
    while remaining > 0 {
        let event = tokio::time::timeout(TRANSFER_IDLE_TIMEOUT, connection.next_event())
            .await
            .map_err(|_| ShareError::Timeout("payload data"))?;
        match event {
            Some(ConnectionEvent::FileChunk(chunk)) => {
                transferred += chunk.data.len() as u64;
                if write_chunk(targets, chunk, &mut received).await? {
                    remaining -= 1;
                }
                on_progress(Progress { transferred, total });
            }
            Some(ConnectionEvent::Bytes { id, data }) => match targets.remove(&id) {
                Some(Target::Text) => {
                    transferred += data.len() as u64;
                    received
                        .texts
                        .push(String::from_utf8_lossy(&data).into_owned());
                    remaining -= 1;
                    on_progress(Progress { transferred, total });
                }
                Some(Target::Wifi { ssid, security }) => {
                    let credentials =
                        WifiCredentials::decode(data.as_slice()).map_err(ShareError::Decode)?;
                    received.wifi.push(WifiNetwork {
                        ssid,
                        security,
                        password: credentials.password.unwrap_or_default(),
                        hidden: credentials.hidden_ssid.unwrap_or_default(),
                    });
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

/// Bytes a share needs against bytes free where it would be saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    pub needed: u64,
    pub available: u64,
}

impl Space {
    #[must_use]
    pub const fn fits(self) -> bool {
        self.needed <= self.available
    }
}

/// Free space for an unprivileged user on the disk holding `directory`.
/// The directory may not exist yet: its closest existing ancestor is on
/// the same disk.
async fn available_space(directory: &Path) -> Result<u64, ShareError> {
    let mut probe = directory.to_owned();
    while !tokio::fs::try_exists(&probe).await.unwrap_or(false) {
        if !probe.pop() {
            probe = PathBuf::from(".");
            break;
        }
    }
    let path = probe.clone();
    tokio::task::spawn_blocking(move || fs4::available_space(&path))
        .await
        .map_err(|join| std::io::Error::other(join.to_string()))
        .and_then(|space| space)
        .map_err(|source| ShareError::FreeSpace {
            path: probe,
            source,
        })
}

/// `directory` joined with every safe component of the sender's folder.
fn target_folder(directory: &Path, parent_folder: Option<&str>) -> PathBuf {
    let mut folder = directory.to_owned();
    for component in parent_folder.into_iter().flat_map(|f| f.split(['/', '\\'])) {
        let safe = sanitize(component);
        if let Some(safe) = safe {
            folder.push(safe);
        }
    }
    folder
}

/// `directory/name`, with the name reduced to a single safe component and
/// ` (n)` added before the extension when the file exists.
async fn unique_path(directory: &Path, offered: &str) -> PathBuf {
    let last = offered.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = sanitize(last).unwrap_or_else(|| "received-file".to_owned());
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

/// One path component from a peer, without control characters, characters
/// Windows forbids, or a leading dot run that could hide or escape. `None`
/// when nothing usable is left.
fn sanitize(component: &str) -> Option<String> {
    let cleaned: String = component
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').trim();
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File { path, written, .. } => write!(f, "File({}, {written})", path.display()),
            Self::Text => f.write_str("Text"),
            Self::Wifi { ssid, .. } => write!(f, "Wifi({ssid})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sendling_proto::sharing::wifi_credentials_metadata::SecurityType;

    fn name(offered: &str) -> String {
        let last = offered.rsplit(['/', '\\']).next().unwrap_or_default();
        sanitize(last).unwrap_or_else(|| "received-file".to_owned())
    }

    #[test]
    fn wifi_networks_are_offered_and_their_password_stays_out_of_logs() {
        let introduction = IntroductionFrame {
            wifi_credentials_metadata: vec![sendling_proto::sharing::WifiCredentialsMetadata {
                ssid: Some("Home".to_owned()),
                security_type: Some(SecurityType::Sae.into()),
                payload_id: Some(7),
                ..Default::default()
            }],
            ..IntroductionFrame::default()
        };
        let offer = Offer::new(None, introduction);
        assert!(!offer.is_unsupported());
        assert_eq!(offer.unsupported, 0);
        let [network] = offer.wifi.as_slice() else {
            panic!("one network expected");
        };
        assert_eq!(network.ssid, "Home");
        assert_eq!(network.security, WifiSecurity::Sae);
        assert_eq!(network.payload_id, PayloadId(7));
        assert_eq!(WifiSecurity::from(42), WifiSecurity::Unknown);

        let received = WifiNetwork {
            ssid: "Home".to_owned(),
            security: WifiSecurity::Sae,
            password: "hunter2".to_owned(),
            hidden: false,
        };
        assert!(!format!("{received:?}").contains("hunter2"));
    }

    #[test]
    fn names_cannot_escape_the_directory() {
        assert_eq!(name("../../etc/passwd"), "passwd");
        assert_eq!(name("..\\..\\boot.ini"), "boot.ini");
        assert_eq!(name(".."), "received-file");
        assert_eq!(name("..hidden"), "hidden");
        assert_eq!(name("photo:1?.jpg"), "photo1.jpg");
        assert_eq!(name("IMG_0001.HEIC"), "IMG_0001.HEIC");
    }

    #[test]
    fn folders_stay_inside_the_directory() {
        let root = Path::new("/inbox");
        assert_eq!(target_folder(root, None), root);
        assert_eq!(
            target_folder(root, Some("Trip/Day 1")),
            root.join("Trip").join("Day 1")
        );
        assert_eq!(target_folder(root, Some("../../etc")), root.join("etc"));
        assert_eq!(
            target_folder(root, Some("/abs/./x")),
            root.join("abs").join("x")
        );
        assert_eq!(
            target_folder(root, Some("C:\\Windows")),
            root.join("C").join("Windows")
        );
    }
}
