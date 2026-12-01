//! System notifications, through istmo-notifications: a request waiting
//! for an answer, a finished receive, and a device sharing nearby while
//! this computer is hidden. A request that cannot be notified (no
//! notification server, macOS outside an app bundle) raises the window
//! instead.

use std::path::Path;
use std::sync::Arc;

use istmo_notifications::{
    AckToken, Action, Category, Interruption, Notification, NotificationError,
    NotificationResponse, NotificationsClient, Response,
};
use tokio::sync::Notify;

use crate::service::{IncomingRequest, TransferId};
use crate::ui::format;
use crate::ui::receive::offer_summary;

const INCOMING: &str = "incoming:";
const RECEIVED: &str = "received:";
const NEARBY: &str = "nearby";
const CRASHED: &str = "crashed";

const ACCEPT: &str = "accept";
const DECLINE: &str = "decline";
const SHOW_IN_FOLDER: &str = "show-in-folder";
const OPEN_LINK: &str = "open-link";
const BE_VISIBLE: &str = "be-visible";
const REPORT_CRASH: &str = "report-crash";
const SHOW_CRASH_FOLDER: &str = "show-crash-folder";

/// What a click on a notification asks of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Click {
    /// The notification itself: bring the window up.
    Open,
    Answer {
        id: TransferId,
        accepted: bool,
    },
    ShowInFolder(String),
    OpenLink(String),
    BeVisible,
    ReportCrash,
    ShowCrashFolder,
}

impl Click {
    /// The click behind `response`; `None` for a dismissal or an
    /// action this app never sets.
    pub(crate) fn from_response(response: &NotificationResponse) -> Option<Self> {
        let data = || response.user_data.clone().unwrap_or_default();
        match response.kind() {
            Response::Open | Response::More => Some(Self::Open),
            Response::Action(ACCEPT | DECLINE) => {
                let id = response.id.as_str().strip_prefix(INCOMING)?.parse().ok()?;
                let accepted = matches!(response.kind(), Response::Action(ACCEPT));
                Some(Self::Answer { id, accepted })
            }
            Response::Action(SHOW_IN_FOLDER) => Some(Self::ShowInFolder(data())),
            Response::Action(OPEN_LINK) => Some(Self::OpenLink(data())),
            Response::Action(BE_VISIBLE) => Some(Self::BeVisible),
            Response::Action(REPORT_CRASH) => Some(Self::ReportCrash),
            Response::Action(SHOW_CRASH_FOLDER) => Some(Self::ShowCrashFolder),
            // Dismissals, replies (none are offered) and responses newer
            // than this app ask nothing.
            _ => None,
        }
    }
}

/// Shows and withdraws Sendling's notifications. Cheap to clone; calls
/// never block the caller.
#[derive(Clone)]
pub(crate) struct Notifier {
    client: Option<Arc<NotificationsClient>>,
    /// A request could not be notified: the window has to ask instead.
    unshown: Arc<Notify>,
}

impl std::fmt::Debug for Notifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Notifier")
            .field("available", &self.client.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for Notifier {
    fn default() -> Self {
        let client = NotificationsClient::acquire()
            .inspect_err(|err| log::warn!("notifications unavailable: {err}"))
            .ok()
            .map(Arc::new);
        Self {
            client,
            unshown: Arc::new(Notify::new()),
        }
    }
}

impl Notifier {
    /// Returns once a request could not be notified since the last call.
    pub(crate) async fn unshown(&self) {
        self.unshown.notified().await;
    }

    /// Someone wants to send something: who, what, the PIN, and the
    /// answer buttons.
    pub(crate) fn incoming(&self, id: TransferId, request: &IncomingRequest) {
        let mut body = offer_summary(request);
        if request.total > 0 {
            body = format!("{body} · {}", format::bytes(request.total));
        }
        let notification = || {
            Ok(Notification::new(
                &format!("{INCOMING}{id}"),
                format!("{} wants to share", request.sender),
            )?
            .with_body(format!("{body}\nPIN {}", request.pin))
            .with_category(Category::Transfer)
            .with_interruption(Interruption::High)
            .with_action(Action::button(ACCEPT, "Accept")?.background())
            .with_action(
                Action::button(DECLINE, "Decline")?
                    .background()
                    .destructive(),
            ))
        };
        self.show(notification(), true);
    }

    /// The request was answered or ended; its notification goes away.
    pub(crate) fn answered(&self, id: TransferId) {
        self.cancel(format!("{INCOMING}{id}"));
    }

    /// What arrived: the files (with a way to their folder), a link to
    /// open, or the name of a Wi-Fi network (never its password).
    pub(crate) fn received(
        &self,
        id: TransferId,
        sender: &str,
        files: &[std::path::PathBuf],
        texts: &[String],
        networks: &[String],
    ) {
        let link = texts.iter().find(|text| format::is_link(text));
        let body = match (files, texts, networks) {
            ([file], [], []) => file_name(file),
            ([first, rest @ ..], [], []) => format!("{} and {} more", file_name(first), rest.len()),
            ([], [text], []) => text.clone(),
            ([], [], [ssid]) => format!("Wi-Fi network {ssid}"),
            _ => {
                let parts = [
                    (files.len(), "file"),
                    (texts.len(), "text"),
                    (networks.len(), "Wi-Fi network"),
                ];
                parts
                    .iter()
                    .filter(|(count, _)| *count > 0)
                    .map(|(count, what)| match count {
                        1 => format!("1 {what}"),
                        n => format!("{n} {what}s"),
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        };
        let folder = files.first().and_then(|file| file.parent());
        let notification = || {
            let mut notification = Notification::new(
                &format!("{RECEIVED}{id}"),
                format!("Received from {sender}"),
            )?
            .with_body(body)
            .with_category(Category::Transfer);
            if let Some(folder) = folder {
                notification = notification
                    .with_action(Action::button(SHOW_IN_FOLDER, "Show in folder")?)
                    .with_user_data(folder.to_string_lossy());
            } else if let Some(link) = link {
                notification = notification
                    .with_action(Action::button(OPEN_LINK, "Open link")?)
                    .with_user_data(link.clone());
            }
            Ok(notification)
        };
        self.show(notification(), false);
    }

    /// A device nearby opened its share sheet while this computer is
    /// hidden.
    pub(crate) fn nearby_sharing(&self) {
        let notification = || {
            Ok(Notification::new(NEARBY, "A device nearby is sharing")?
                .with_body("This computer is hidden. Be visible to everyone for 10 minutes?")
                .with_category(Category::Status)
                .with_action(Action::button(BE_VISIBLE, "Be visible")?.background()))
        };
        self.show(notification(), false);
    }

    /// The last run crashed and Sendling started in the tray: the
    /// window's notice would wait unseen.
    pub(crate) fn crashed(&self, what: &str) {
        let notification = || {
            Ok(
                Notification::new(CRASHED, "Sendling closed unexpectedly")?
                    .with_body(format!("Last time it stopped because of {what}. A crash report is saved on this computer; nothing was sent."))
                    .with_category(Category::Error)
                    .with_action(Action::button(REPORT_CRASH, "Report on GitHub")?)
                    .with_action(Action::button(SHOW_CRASH_FOLDER, "Show folder")?),
            )
        };
        self.show(notification(), false);
    }

    pub(crate) fn crash_answered(&self) {
        self.cancel(CRASHED.to_owned());
    }

    /// This computer became visible; the nudge to be visible goes away.
    pub(crate) fn visible(&self) {
        self.cancel(NEARBY.to_owned());
    }

    fn show(&self, notification: Result<Notification, NotificationError>, raise_instead: bool) {
        let unshown = Arc::clone(&self.unshown);
        let fail = move |err: &dyn std::fmt::Display| {
            log::warn!("notification not shown: {err}");
            if raise_instead {
                unshown.notify_one();
            }
        };
        let Some(client) = self.client.clone() else {
            fail(&"no notification backend");
            return;
        };
        tokio::spawn(async move {
            let shown = match notification {
                Ok(notification) => client.show_checked(notification).await,
                Err(err) => Err(err),
            };
            if let Err(err) = shown {
                fail(&err);
            }
        });
    }

    fn cancel(&self, id: String) {
        let Some(client) = self.client.clone() else {
            return;
        };
        tokio::spawn(async move {
            let Ok(id) = id.as_str().try_into() else {
                return;
            };
            // Gone already (dismissed, never shown) is fine.
            if let Err(err) = client.cancel(id).await {
                log::debug!("notification not withdrawn: {err}");
            }
        });
    }

    /// A background action was handled.
    pub(crate) fn complete(&self, ack: Option<AckToken>) {
        let (Some(client), Some(ack)) = (self.client.clone(), ack) else {
            return;
        };
        tokio::spawn(async move {
            if let Err(err) = client.complete(ack).await {
                log::debug!("notification action not acknowledged: {err}");
            }
        });
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use istmo_notifications::{ActionId, NotificationId, ResponseAction};

    use super::*;

    fn response(id: &str, action: Option<&str>, data: Option<&str>) -> NotificationResponse {
        NotificationResponse {
            id: NotificationId::try_from(id).unwrap(),
            action: action.map_or(ResponseAction::Open, |action| {
                ResponseAction::Button(ActionId::try_from(action).unwrap())
            }),
            reply: None,
            input_requested: false,
            user_data: data.map(str::to_owned),
            url: None,
            launched_app: false,
            overflow_actions: Vec::new(),
            ack: None,
        }
    }

    #[test]
    fn clicks_map_to_what_they_ask() {
        let id: TransferId = "7".parse().unwrap();
        let click = |id, action, data| Click::from_response(&response(id, action, data));
        assert_eq!(
            click("incoming:7", Some(ACCEPT), None),
            Some(Click::Answer { id, accepted: true })
        );
        assert_eq!(
            click("incoming:7", Some(DECLINE), None),
            Some(Click::Answer {
                id,
                accepted: false
            })
        );
        assert_eq!(click("incoming:x", Some(ACCEPT), None), None);
        assert_eq!(click("incoming:7", None, None), Some(Click::Open));
        assert_eq!(
            click(
                "received:7",
                Some(SHOW_IN_FOLDER),
                Some("/home/me/Downloads")
            ),
            Some(Click::ShowInFolder("/home/me/Downloads".to_owned()))
        );
        assert_eq!(
            click(NEARBY, Some(BE_VISIBLE), None),
            Some(Click::BeVisible)
        );
        assert_eq!(click(NEARBY, Some("unknown"), None), None);
    }
}
