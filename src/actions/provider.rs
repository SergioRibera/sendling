//! The D-Bus side: `io.github.app_actions.Provider1`, which only the broker
//! may call.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::Notify;
use tokio::sync::mpsc::{self, UnboundedSender};
use tokio::sync::oneshot;
use zbus::fdo::DBusProxy;
use zbus::message::Header;
use zbus::names::{BusName, WellKnownName};
use zbus::object_server::SignalEmitter;
use zbus::{Connection, DBusError, DeserializeDict, OwnedFd, SerializeDict, Type, interface};

use super::Request;

const BROKER: WellKnownName<'static> =
    WellKnownName::from_static_str_unchecked("io.github.app_actions.Broker");
/// The app id as an object path, as for `DBusActivatable`.
const PATH: &str = "/rs/sergioribera/sendling";
pub(super) const MANIFEST: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/linux/rs.sergioribera.sendling.json"
));

/// Name, media type and descriptor open for reading.
pub(super) type PassedFile = (String, String, OwnedFd);

/// What an action answers when it does not end well. The message is for the
/// client, a person or a program.
#[derive(Debug, DBusError)]
#[zbus(prefix = "io.github.app_actions.Error")]
pub(super) enum Error {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotFound(String),
    InvalidArguments(String),
    Denied(String),
    Cancelled(String),
    Failed(String),
}

#[derive(Debug, Default, DeserializeDict, Type)]
#[zbus(signature = "a{sv}", rename_all = "kebab-case")]
struct Options {
    files: Option<Vec<PassedFile>>,
}

#[derive(Debug, Default, SerializeDict, Type)]
#[zbus(signature = "a{sv}", rename_all = "kebab-case")]
pub(super) struct Reply {
    pub(super) text: Option<String>,
    pub(super) data: Option<String>,
    pub(super) files: Option<Vec<PassedFile>>,
}

/// How far an action is: a fraction, negative while unknown, and what it does.
pub(super) type Progress = (f64, String);

/// An action to run, handed from the bus to the task that owns the state.
#[derive(Debug)]
pub(super) struct Job {
    pub(super) request: Request,
    pub(super) progress: UnboundedSender<Progress>,
    pub(super) cancel: Arc<Notify>,
    pub(super) reply: oneshot::Sender<Result<Reply, Error>>,
}

#[derive(Debug)]
struct Provider {
    jobs: UnboundedSender<Job>,
    running: Mutex<HashMap<String, Arc<Notify>>>,
}

/// Take the app id on the session bus and pass every action to `jobs`, for
/// as long as the connection lives.
pub(super) async fn serve(jobs: UnboundedSender<Job>) -> zbus::Result<Connection> {
    let provider = Provider {
        jobs,
        running: Mutex::default(),
    };
    zbus::connection::Builder::session()
        .serve_at(PATH, provider)
        .name(crate::desktop::APP_ID)
        .build()
        .await
}

impl Provider {
    fn running(&self) -> MutexGuard<'_, HashMap<String, Arc<Notify>>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn run(
        &self,
        emitter: &SignalEmitter<'_>,
        invocation: &str,
        request: Request,
        cancel: Arc<Notify>,
    ) -> Result<Reply, Error> {
        let closing = || Error::Failed("Sendling is closing".to_owned());
        let (progress, mut steps) = mpsc::unbounded_channel();
        let (reply, answer) = oneshot::channel();
        self.jobs
            .send(Job {
                request,
                progress,
                cancel,
                reply,
            })
            .map_err(|_| closing())?;
        // Ends when the job does and drops its sender.
        while let Some((fraction, message)) = steps.recv().await {
            Self::progress(emitter, invocation, fraction, &message).await?;
        }
        answer.await.map_err(|_| closing())?
    }
}

#[interface(name = "io.github.app_actions.Provider1")]
impl Provider {
    #[zbus(out_args("manifest"))]
    async fn get_manifest(
        &self,
        #[zbus(connection)] connection: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<&'static str, Error> {
        require_broker(connection, &header).await?;
        Ok(MANIFEST)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the D-Bus signature plus zbus's own"
    )]
    #[zbus(out_args("result"))]
    async fn invoke(
        &self,
        #[zbus(connection)] connection: &Connection,
        #[zbus(header)] header: Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        invocation: &str,
        action: &str,
        arguments: &str,
        options: Options,
    ) -> Result<Reply, Error> {
        require_broker(connection, &header).await?;
        let request = Request::parse(action, arguments, options.files.unwrap_or_default())?;
        let cancel = Arc::new(Notify::new());
        self.running()
            .insert(invocation.to_owned(), Arc::clone(&cancel));
        let reply = self.run(&emitter, invocation, request, cancel).await;
        self.running().remove(invocation);
        reply
    }

    async fn cancel(
        &self,
        #[zbus(connection)] connection: &Connection,
        #[zbus(header)] header: Header<'_>,
        invocation: &str,
    ) -> Result<(), Error> {
        require_broker(connection, &header).await?;
        self.running()
            .get(invocation)
            .ok_or_else(|| Error::NotFound(format!("“{invocation}” is not running")))?
            .notify_one();
        Ok(())
    }

    #[zbus(signal)]
    async fn progress(
        emitter: &SignalEmitter<'_>,
        invocation: &str,
        fraction: f64,
        message: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn manifest_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// The broker asks the person before it calls; anyone else would skip that.
async fn require_broker(connection: &Connection, header: &Header<'_>) -> Result<(), Error> {
    let owner = DBusProxy::new(connection)
        .await?
        .get_name_owner(BusName::from(BROKER))
        .await;
    match (owner, header.sender()) {
        (Ok(owner), Some(sender)) if owner.as_str() == sender.as_str() => Ok(()),
        _ => Err(Error::Denied(
            "only the App Actions broker may call Sendling".to_owned(),
        )),
    }
}
