//! What other programs can ask Sendling to do on Linux, through App Actions
//! (<https://github.com/app-actions/app-actions>): a launcher, a script or
//! an assistant calls the broker of the session, which asks the person and
//! then calls [`provider`].
//!
//! The actions run in the startup task, where the state is, and go through
//! [`Controller`] like everything else.

mod provider;

use std::collections::HashSet;
use std::fs::File;
use std::os::fd::AsRawFd as _;
use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::time::Duration;

use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use sendling_share::{Decline, FileToSend};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::sync::{Mutex, Notify};
use tokio::time::Instant;
use zbus::OwnedFd;

use crate::controller::Controller;
use crate::service::{Device, Event, Outcome, TransferUpdate, Visibility};
use crate::state::{RecentEntry, RecentKind, device_label};
use provider::{Error, Job, PassedFile, Progress, Reply};

/// How long `list-devices` looks: phones answer the Bluetooth wake-up
/// within a few seconds.
const LIST_TIME: Duration = Duration::from_secs(8);
/// How long a send looks for its device.
const FIND_TIME: Duration = Duration::from_secs(20);
/// After a name matched, how long a second device with it may show up.
const SETTLE_TIME: Duration = Duration::from_secs(1);
/// Entries of one share land in Recent together.
const SAME_SHARE: Duration = Duration::from_secs(1);
/// Files of one call or one result: `dbus-daemon` disconnects who sends a
/// message with more descriptors.
const MOST_FILES: usize = 16;

#[derive(Debug)]
enum Request {
    ListDevices,
    SendFiles {
        files: Vec<OpenFile>,
        device: String,
    },
    SendText {
        text: String,
        /// Without one the person chooses, in the window.
        device: Option<String>,
    },
    SetVisibility(Visibility),
    LastReceived,
}

/// A file the client opened: only its descriptor gives access to it.
#[derive(Debug)]
struct OpenFile {
    file: File,
    name: String,
    mime_type: String,
    size: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArguments {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SendFilesArguments {
    files: Vec<String>,
    device: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SendTextArguments {
    text: String,
    device: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VisibilityArguments {
    visibility: VisibilityName,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum VisibilityName {
    Everyone,
    TenMinutes,
    NoOne,
}

impl From<VisibilityName> for Visibility {
    fn from(name: VisibilityName) -> Self {
        match name {
            VisibilityName::Everyone => Self::Everyone,
            VisibilityName::TenMinutes => Self::Temporary,
            VisibilityName::NoOne => Self::Hidden,
        }
    }
}

impl Request {
    fn parse(action: &str, arguments: &str, files: Vec<PassedFile>) -> Result<Self, Error> {
        Ok(match action {
            "list-devices" => {
                parse::<NoArguments>(arguments)?;
                Self::ListDevices
            }
            "send-files" => {
                let SendFilesArguments {
                    files: names,
                    device,
                } = parse(arguments)?;
                Self::SendFiles {
                    files: OpenFile::all(&names, files)?,
                    device,
                }
            }
            "send-text" => {
                let SendTextArguments { text, device } = parse(arguments)?;
                if text.trim().is_empty() {
                    return Err(Error::InvalidArguments("the text is empty".to_owned()));
                }
                Self::SendText { text, device }
            }
            "set-visibility" => {
                let VisibilityArguments { visibility } = parse(arguments)?;
                Self::SetVisibility(visibility.into())
            }
            "last-received" => {
                parse::<NoArguments>(arguments)?;
                Self::LastReceived
            }
            _ => return Err(Error::NotFound(format!("no action “{action}”"))),
        })
    }
}

/// `arguments` is a JSON object; an empty string stands for one without
/// members.
fn parse<T: DeserializeOwned>(arguments: &str) -> Result<T, Error> {
    let arguments = match arguments.trim() {
        "" => "{}",
        arguments => arguments,
    };
    serde_json::from_str(arguments).map_err(|err| Error::InvalidArguments(err.to_string()))
}

impl OpenFile {
    /// The files the argument names, in its order.
    fn all(names: &[String], mut files: Vec<PassedFile>) -> Result<Vec<Self>, Error> {
        if names.is_empty() {
            return Err(Error::InvalidArguments("there are no files".to_owned()));
        }
        names
            .iter()
            .map(|name| {
                let index = files
                    .iter()
                    .position(|(passed, _, _)| passed == name)
                    .ok_or_else(|| Error::InvalidArguments(format!("no file “{name}”")))?;
                Self::new(files.swap_remove(index))
            })
            .collect()
    }

    fn new((name, mime_type, descriptor): PassedFile) -> Result<Self, Error> {
        let file = File::from(std::os::fd::OwnedFd::from(descriptor));
        let metadata = file.metadata().map_err(|err| failed(&err))?;
        if !metadata.is_file() {
            return Err(Error::InvalidArguments(format!("“{name}” is not a file")));
        }
        Ok(Self {
            // A client may send more than a name; the device gets the name.
            name: Path::new(&name)
                .file_name()
                .map_or_else(|| "file".to_owned(), |n| n.to_string_lossy().into_owned()),
            mime_type: if mime_type.is_empty() {
                "application/octet-stream".to_owned()
            } else {
                mime_type
            },
            size: metadata.len(),
            file,
        })
    }

    /// Valid while `self` lives: the path names its descriptor, and opening
    /// it reads from the start.
    fn to_send(&self) -> FileToSend {
        FileToSend {
            path: PathBuf::from(format!("/proc/self/fd/{}", self.file.as_raw_fd())),
            name: self.name.clone(),
            size: self.size,
            mime_type: self.mime_type.clone(),
            parent_folder: None,
        }
    }
}

fn failed(err: &dyn std::error::Error) -> Error {
    Error::Failed(err.to_string())
}

fn said(text: impl Into<String>) -> Reply {
    Reply {
        text: Some(text.into()),
        ..Reply::default()
    }
}

/// The actions on the session bus. The ones that arrive wait in `inbox` until
/// the app can run them.
struct Offer {
    inbox: UnboundedReceiver<Job>,
    /// Dropping it leaves the bus.
    _connection: zbus::Connection,
}

/// From [`offer`] to the startup task.
static OFFER: std::sync::Mutex<Option<Offer>> = std::sync::Mutex::new(None);

/// Offer the actions on the session bus.
///
/// Before the notifications start: with a notification portal, they take the
/// app id on the bus too when it is free, and only its owner gets the calls.
pub(crate) fn offer() {
    let (jobs, inbox) = mpsc::unbounded_channel();
    match zbus::block_on(provider::serve(jobs)) {
        Ok(connection) => {
            *OFFER.lock().unwrap_or_else(PoisonError::into_inner) = Some(Offer {
                inbox,
                _connection: connection,
            });
        }
        Err(err) => log::warn!("actions for other programs unavailable: {err}"),
    }
}

impl Controller {
    /// Run the actions that arrive, for the life of the app.
    #[expect(clippy::future_not_send, reason = "joined into the startup task")]
    pub(crate) async fn follow_actions(&self) {
        let offer = OFFER.lock().unwrap_or_else(PoisonError::into_inner).take();
        let Some(mut offer) = offer else {
            return;
        };
        let runner = Runner {
            controller: self,
            looking: Mutex::new(()),
        };
        let mut running = FuturesUnordered::new();
        loop {
            tokio::select! {
                Some(job) = offer.inbox.recv() => running.push(runner.run(job)),
                Some(()) = running.next() => {}
                else => break,
            }
        }
    }
}

struct Runner<'a> {
    controller: &'a Controller,
    /// One search at a time: each one restarts the discovery.
    looking: Mutex<()>,
}

#[expect(
    clippy::future_not_send,
    reason = "runs in the startup task, where the state is"
)]
impl Runner<'_> {
    async fn run(&self, job: Job) {
        let reply = match job.request {
            Request::ListDevices => self.list(&job.cancel).await,
            Request::SendFiles { files, device } => {
                self.send(&device, &files, Vec::new(), &job.progress, &job.cancel)
                    .await
            }
            Request::SendText {
                text,
                device: Some(device),
            } => {
                self.send(&device, &[], vec![text], &job.progress, &job.cancel)
                    .await
            }
            Request::SendText { text, device: None } => {
                self.controller.add_text(&text);
                self.controller.show_window();
                Ok(said(
                    "Nothing was sent yet: choose the device in the window of Sendling",
                ))
            }
            Request::SetVisibility(visibility) => {
                self.controller.set_visibility(visibility);
                Ok(said(match visibility {
                    Visibility::Everyone => "Everyone nearby can find this computer",
                    Visibility::Temporary => {
                        "Everyone nearby can find this computer for 10 minutes"
                    }
                    Visibility::Hidden => "No one can find this computer",
                }))
            }
            Request::LastReceived => {
                let entries = last_received(&self.controller.station().peek().recent);
                received(entries).await
            }
        };
        if job.reply.send(reply).is_err() {
            tracing::debug!("nobody waits for the result of the action");
        }
    }

    async fn list(&self, cancel: &Notify) -> Result<Reply, Error> {
        let devices = self.look(None, cancel).await?;
        let text = if devices.is_empty() {
            "No devices nearby".to_owned()
        } else {
            devices
                .iter()
                .map(|device| format!("{} ({})", device.name, device_label(device.kind)))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let devices: Vec<_> = devices
            .iter()
            .map(|device| {
                json!({
                    "id": device.id,
                    "name": device.name,
                    "kind": device_label(device.kind),
                })
            })
            .collect();
        Ok(Reply {
            data: Some(json!({ "devices": devices }).to_string()),
            ..said(text)
        })
    }

    /// The devices in reach. With `wanted`, only those it names, as soon as
    /// there is one.
    async fn look(&self, wanted: Option<&str>, cancel: &Notify) -> Result<Vec<Device>, Error> {
        let _turn = self.looking.lock().await;
        let mut events = self.controller.watch();
        self.controller.start_looking();
        let until = Instant::now() + wanted.map_or(LIST_TIME, |_| FIND_TIME);
        let deadline = tokio::time::sleep_until(until);
        tokio::pin!(deadline);
        // The state also keeps devices of earlier searches.
        let mut seen = HashSet::new();
        let mut settling = false;
        let canceled = loop {
            tokio::select! {
                () = cancel.notified() => break true,
                () = &mut deadline => break false,
                event = events.recv() => match event {
                    Some(Event::DeviceFound(device)) => {
                        seen.insert(device.id);
                    }
                    Some(Event::DeviceLost(id)) => {
                        seen.remove(&id);
                    }
                    Some(_) => continue,
                    None => break false,
                },
            }
            if !settling && wanted.is_some() && !self.in_reach(&seen, wanted).is_empty() {
                settling = true;
                deadline.as_mut().reset(Instant::now() + SETTLE_TIME);
            }
        };
        self.controller.stop_looking();
        if canceled {
            return Err(Error::Cancelled("the search stopped".to_owned()));
        }
        Ok(self.in_reach(&seen, wanted))
    }

    fn in_reach(&self, seen: &HashSet<String>, wanted: Option<&str>) -> Vec<Device> {
        self.controller
            .station()
            .peek()
            .devices
            .iter()
            .filter(|device| seen.contains(&device.id) && device.is_reachable())
            .filter(|device| wanted.is_none_or(|wanted| is_named(device, wanted)))
            .cloned()
            .collect()
    }

    async fn send(
        &self,
        device: &str,
        files: &[OpenFile],
        texts: Vec<String>,
        progress: &UnboundedSender<Progress>,
        cancel: &Notify,
    ) -> Result<Reply, Error> {
        let report = |fraction, message: String| {
            // Without a listener the action goes on.
            let _ = progress.send((fraction, message));
        };
        report(-1.0, format!("Looking for {device}"));
        let device = only(device, self.look(Some(device), cancel).await?)?;
        let name = device.name.clone();
        report(-1.0, format!("Connecting to {name}"));

        let mut events = self.controller.watch();
        let files = files.iter().map(OpenFile::to_send).collect();
        let id = self.controller.send_in_background(device, files, texts);
        let mut canceling = false;
        let outcome = loop {
            let event = tokio::select! {
                () = cancel.notified(), if !canceling => {
                    canceling = true;
                    // The transfer still says how it ended.
                    self.controller.cancel(id);
                    continue;
                }
                event = events.recv() => event,
            };
            match event {
                Some(Event::Transfer { id: of, update }) if of == id => match update {
                    TransferUpdate::Waiting { pin } => {
                        report(-1.0, format!("Waiting for {name} to accept, PIN {pin}"));
                    }
                    TransferUpdate::Progress(progress) => {
                        report(progress.fraction(), format!("Sending to {name}"));
                    }
                    TransferUpdate::Done(outcome) => break outcome,
                },
                Some(_) => {}
                None => return Err(Error::Failed("Sendling is closing".to_owned())),
            }
        };
        sent(&name, outcome)
    }
}

/// A device is named by its id, or by its name in any case.
fn is_named(device: &Device, wanted: &str) -> bool {
    device.id == wanted || device.name.to_lowercase() == wanted.trim().to_lowercase()
}

/// The one device that `wanted` names.
fn only(wanted: &str, mut found: Vec<Device>) -> Result<Device, Error> {
    if let Some(index) = found.iter().position(|device| device.id == wanted) {
        return Ok(found.swap_remove(index));
    }
    match found.len() {
        0 => Err(Error::NotFound(format!(
            "“{wanted}” is not nearby, or is not visible to this computer"
        ))),
        1 => Ok(found.swap_remove(0)),
        _ => {
            let ids: Vec<_> = found.iter().map(|device| device.id.as_str()).collect();
            Err(Error::InvalidArguments(format!(
                "several devices are named “{wanted}”; use one of these ids: {}",
                ids.join(", ")
            )))
        }
    }
}

fn sent(device: &str, outcome: Outcome) -> Result<Reply, Error> {
    Err(match outcome {
        Outcome::Delivered => return Ok(said(format!("Sent to {device}"))),
        Outcome::Declined(why) => Error::Failed(match why {
            Decline::Rejected | Decline::Other => format!("{device} declined"),
            Decline::NotEnoughSpace => format!("{device} has not enough space"),
            Decline::UnsupportedAttachmentType => {
                format!("{device} does not accept this kind of content")
            }
            Decline::TimedOut => format!("nobody accepted on {device} in time"),
        }),
        Outcome::Canceled => Error::Cancelled("the send was canceled".to_owned()),
        Outcome::CanceledByPeer => Error::Failed(format!("{device} canceled")),
        Outcome::NotEnoughSpace { .. } => Error::Failed(format!("{device} has not enough space")),
        Outcome::Unreachable => Error::Failed(format!("{device} does not answer")),
        Outcome::Failed(why) => Error::Failed(why),
        Outcome::Received { .. } => Error::Failed("the send ended as a receive".to_owned()),
    })
}

/// The entries of the last share that arrived, from Recent (newest first).
fn last_received(recent: &[RecentEntry]) -> Vec<RecentEntry> {
    let mut received = recent
        .iter()
        .filter(|entry| match entry.kind {
            RecentKind::Received { .. } | RecentKind::Text(_) | RecentKind::Wifi { .. } => true,
            RecentKind::Sent | RecentKind::WifiSent { .. } => false,
        })
        .peekable();
    let Some((peer, at)) = received.peek().map(|last| (last.peer.clone(), last.at)) else {
        return Vec::new();
    };
    received
        .take_while(|entry| {
            entry.peer == peer
                && at
                    .duration_since(entry.at)
                    .is_ok_and(|earlier| earlier <= SAME_SHARE)
        })
        .cloned()
        .collect()
}

async fn received(entries: Vec<RecentEntry>) -> Result<Reply, Error> {
    let Some(first) = entries.first() else {
        return Err(Error::NotFound("nothing was received yet".to_owned()));
    };
    let mut lines = vec![format!("From {}", first.peer)];
    let mut files = Vec::new();
    let mut missing = 0;
    let mut left_out = 0;
    for entry in entries {
        match entry.kind {
            RecentKind::Received { files: paths } => {
                for path in paths {
                    if files.len() == MOST_FILES {
                        left_out += 1;
                    } else if let Some(file) = open(&path).await {
                        files.push(file);
                    } else {
                        missing += 1;
                    }
                }
            }
            RecentKind::Text(text) => lines.push(text),
            RecentKind::Wifi { ssid } => lines.push(format!("The Wi-Fi network {ssid}")),
            RecentKind::Sent | RecentKind::WifiSent { .. } => {}
        }
    }
    lines.extend(files.iter().map(|(name, _, _)| name.clone()));
    if missing > 0 {
        lines.push(format!(
            "{missing} files are no longer where they were saved"
        ));
    }
    if left_out > 0 {
        lines.push(format!("{left_out} more files are left out"));
    }
    Ok(Reply {
        files: (!files.is_empty()).then_some(files),
        ..said(lines.join("\n"))
    })
}

/// A received file, unless the person moved or deleted it.
async fn open(path: &Path) -> Option<PassedFile> {
    let described = FileToSend::from_path(path).await.ok()?;
    let file = tokio::fs::File::open(path).await.ok()?.into_std().await;
    file.metadata().ok()?.is_file().then(|| {
        (
            described.name,
            described.mime_type,
            OwnedFd::from(std::os::fd::OwnedFd::from(file)),
        )
    })
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;
    use std::time::SystemTime;

    use sendling_share::DeviceType;

    use super::*;
    use crate::service::Service;

    fn device(id: &str, name: &str) -> Device {
        Device {
            id: id.to_owned(),
            name: name.to_owned(),
            kind: DeviceType::Phone,
            addresses: Vec::new(),
            bluetooth: None,
        }
    }

    fn entry(peer: &str, seconds_ago: u64, kind: RecentKind) -> RecentEntry {
        RecentEntry {
            id: Service::new_transfer_id(),
            title: String::new(),
            peer: peer.to_owned(),
            size: 0,
            kind,
            at: SystemTime::UNIX_EPOCH + Duration::from_secs(1000 - seconds_ago),
        }
    }

    fn passed(name: &str) -> PassedFile {
        let file = File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))
            .expect("the manifest exists");
        (
            name.to_owned(),
            String::new(),
            OwnedFd::from(std::os::fd::OwnedFd::from(file)),
        )
    }

    #[test]
    fn every_action_of_the_manifest_is_known() {
        let manifest: serde_json::Value =
            serde_json::from_str(provider::MANIFEST).expect("valid JSON");
        let actions = manifest["actions"].as_array().expect("a list");
        assert_eq!(actions.len(), 5);
        for action in actions {
            let id = action["id"].as_str().expect("an id");
            let known = Request::parse(id, "{}", Vec::new());
            assert!(!matches!(known, Err(Error::NotFound(_))), "{id}");
        }
    }

    #[test]
    fn arguments_outside_the_schema_are_refused() {
        for (action, arguments) in [
            ("list-devices", r#"{"extra":1}"#),
            ("send-text", r#"{"text":" "}"#),
            ("send-text", "[]"),
            ("set-visibility", r#"{"visibility":"friends"}"#),
            (
                "send-files",
                r#"{"files":["/etc/passwd"],"device":"Phone"}"#,
            ),
            ("send-files", r#"{"files":[],"device":"Phone"}"#),
        ] {
            let parsed = Request::parse(action, arguments, Vec::new());
            assert!(
                matches!(parsed, Err(Error::InvalidArguments(_))),
                "{action} {arguments}"
            );
        }
        assert!(Request::parse("list-devices", "", Vec::new()).is_ok());
    }

    #[test]
    fn passed_files_are_read_through_their_descriptors() {
        let request = Request::parse(
            "send-files",
            r#"{"files":["../a/notes.txt","other"],"device":"Phone"}"#,
            vec![passed("other"), passed("../a/notes.txt")],
        );
        let Ok(Request::SendFiles { files, .. }) = request else {
            panic!("not files to send: {request:?}");
        };
        let [to_send, other] = [files[0].to_send(), files[1].to_send()];
        assert_eq!(other.name, "other");
        assert_eq!(to_send.name, "notes.txt");
        let mut content = String::new();
        File::open(&to_send.path)
            .expect("the descriptor opens")
            .read_to_string(&mut content)
            .expect("text");
        assert_eq!(content.len() as u64, to_send.size);
    }

    #[test]
    fn a_name_shared_by_two_devices_is_not_guessed() {
        let two = || vec![device("AAAA", "Phone"), device("BBBB", "phone")];
        assert!(two().iter().all(|device| is_named(device, "PHONE ")));
        assert!(matches!(
            only("Phone", two()),
            Err(Error::InvalidArguments(_))
        ));
        assert_eq!(only("BBBB", two()).expect("by id").id, "BBBB");
        assert!(matches!(only("Phone", Vec::new()), Err(Error::NotFound(_))));
    }

    #[tokio::test]
    async fn received_files_come_back_as_descriptors() {
        let here = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));
        let files = std::iter::once(here.with_file_name("moved-away.txt"))
            .chain(std::iter::repeat_n(here.clone(), MOST_FILES + 3))
            .collect();
        let reply = received(vec![entry("Phone", 0, RecentKind::Received { files })])
            .await
            .expect("something was received");
        let text = reply.text.expect("a summary");
        assert!(text.contains("1 files are no longer") && text.contains("3 more files"));
        let mut files = reply.files.expect("files");
        assert_eq!(files.len(), MOST_FILES);
        let (name, _, descriptor) = files.remove(0);
        assert_eq!(name, "Cargo.toml");
        let size = File::from(std::os::fd::OwnedFd::from(descriptor))
            .metadata()
            .expect("open")
            .len();
        assert_eq!(size, here.metadata().expect("exists").len());

        assert!(matches!(
            received(Vec::new()).await,
            Err(Error::NotFound(_))
        ));
    }

    #[test]
    fn the_last_received_share_keeps_its_parts_together() {
        let text = |text: &str| RecentKind::Text(text.to_owned());
        let recent = [
            entry("Tablet", 0, RecentKind::Sent),
            entry("Phone", 10, text("b")),
            entry("Phone", 10, RecentKind::Received { files: Vec::new() }),
            entry("Phone", 60, text("a")),
        ];
        assert_eq!(last_received(&recent), recent[1..3]);
        assert!(last_received(&recent[..1]).is_empty());
    }
}
