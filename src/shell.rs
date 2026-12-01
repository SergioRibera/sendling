//! The desktop shell around the UI: the window, the tray icon, and the
//! startup task that feeds the engine's events into the state.
//!
//! The state lives in a global radio station, not in the window, so the
//! window can be closed to the tray (the only way to "hide" it on Wayland)
//! and opened again without losing anything.

use freya::prelude::*;
use tokio::sync::mpsc::UnboundedReceiver;

use istmo::StreamItem;
use istmo::plugins::{
    ColorScheme, Documents, LinkKind, NetworkStateClient, ThemePreference, ThemePreferenceClient,
};

use istmo_dnd::{DragAndDropClient, DragState, DropInbox, DropOptions};
use istmo_notifications::NotificationResponses;
use istmo_tray::istmo_menu::{IconImage, ImageData, ItemId, MenuBuilder, MenuNode, RadioGroupId};
use istmo_tray::{PrimaryAction, TrayClient, TrayEvent, TraySpec};

use crate::controller::Controller;
use crate::memory::WindowSize;
use crate::notify::Click;
use crate::service::{Event, Visibility};
use crate::state::Action;

const ICON: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/design/logo/kit/export/app-icon.png"
));
pub(crate) const FIGTREE: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/design/logo/fonts/Figtree.ttf"
));

/// The main window in istmo's window registry (istmo-dnd binds to it).
const WINDOW: istmo_window::WindowId = istmo_window::WindowId(1);

/// The tray icon: the app icon drawn at the size the tray asks for.
const TRAY_ICON: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/design/logo/kit/app-icon.svg"
));

const MENU_OPEN: u32 = 1;
const MENU_VISIBILITY: u32 = 2;
const MENU_EVERYONE: u32 = 3;
const MENU_TEMPORARY: u32 = 4;
const MENU_HIDDEN: u32 = 5;
const MENU_SEPARATOR: u32 = 6;
const MENU_QUIT: u32 = 7;
const VISIBILITY_GROUP: RadioGroupId = RadioGroupId { value: 1 };

/// The main window. Closing it keeps Sendling in the tray unless the user
/// turned that off.
#[must_use]
pub(crate) fn window(controller: Controller) -> WindowConfig {
    let station = controller.station();
    let on_close = controller.clone();
    let (width, height) = station.peek().window.map_or((960., 640.), |size| {
        (f64::from(size.width), f64::from(size.height))
    });
    WindowConfig::new(crate::ui::app)
        .with_title("Sendling")
        .with_app_id(crate::desktop::APP_ID)
        .with_size(width, height)
        .with_min_size(820., 560.)
        .with_icon(LaunchConfig::window_icon(ICON))
        .with_root_context(station)
        .with_root_context(controller)
        .with_window_handle(|window| register_window(window))
        .with_on_close(move |mut renderer, id| {
            istmo_window::WindowRegistry::global().unregister(WINDOW);
            #[expect(
                clippy::redundant_closure_for_method_calls,
                reason = "`AppWindow` lives in a private freya-winit module"
            )]
            let window = renderer.windows().get(&id).map(|app| app.window());
            if let Some(window) = window {
                let scale = window.scale_factor();
                let size = window.surface_size();
                // Logical pixels, so the size survives a scale change.
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "window sizes are small positive numbers"
                )]
                let logical = |physical: u32| (f64::from(physical) / scale).round() as u32;
                on_close.remember_window(WindowSize {
                    width: logical(size.width),
                    height: logical(size.height),
                });
            }
            if !on_close.station().peek().settings.keep_running {
                exit(&mut renderer);
            }
            CloseDecision::Close
        })
}

/// Everything the app starts with.
#[must_use]
pub(crate) fn launch_config(
    controller: Controller,
    events: UnboundedReceiver<Event>,
    start_minimized: bool,
) -> LaunchConfig {
    let startup = controller.clone();
    let config = LaunchConfig::new()
        .with_font(sendling_tokens::font::FAMILY_UI, FIGTREE)
        .with_default_font(sendling_tokens::font::FAMILY_UI)
        // The tray keeps the app alive with no window.
        .with_exit_on_close(false)
        .with_task(move |launcher| startup.run(launcher, events, start_minimized));
    if start_minimized {
        config
    } else {
        config.with_window(window(controller))
    }
}

impl Controller {
    /// The startup task: advertise, then apply the engine's events for the
    /// life of the app.
    #[expect(
        clippy::future_not_send,
        reason = "runs on Freya's single-threaded executor, never sent"
    )]
    async fn run(
        self,
        launcher: LaunchHandle,
        mut events: UnboundedReceiver<Event>,
        minimized: bool,
    ) {
        self.set_launcher(launcher);
        self.advertise();
        // The window shows the crash notice; without one, a notification.
        if minimized && let Some(crash) = &self.station().peek().crash {
            self.notifier().crashed(&crash.what);
        }
        let ticker = async {
            loop {
                tokio::time::sleep(crate::state::VISIBILITY_TICK).await;
                self.tick_visibility();
            }
        };
        let pump = async {
            while let Some(event) = events.recv().await {
                self.apply_event(event);
            }
        };
        // One task: tasks started here run outside any component, where
        // Freya's `spawn` is not available.
        tokio::join!(
            ticker,
            pump,
            self.follow_theme(),
            self.follow_network(),
            self.follow_launches(),
            self.follow_drops(),
            self.follow_tray(),
            self.follow_notifications(),
            self.follow_wifi(),
            self.sync_open_at_login()
        );
    }

    /// The Wi-Fi network the computer is on: on every change where the
    /// system signals one (`NetworkManager`), else on a timer. A Wi-Fi
    /// switch behind a wired default route changes no link.
    #[expect(clippy::future_not_send, reason = "joined into the startup task")]
    async fn follow_wifi(&self) {
        self.refresh_wifi().await;
        if let Some(mut changes) = sendling_wifi::watch() {
            while changes.recv().await.is_some() {
                self.refresh_wifi().await;
            }
        } else {
            loop {
                tokio::time::sleep(crate::state::VISIBILITY_TICK).await;
                self.refresh_wifi().await;
            }
        }
    }

    /// The tray icon, for the life of the app. Its visibility radios
    /// follow the setting, whoever changes it.
    #[expect(clippy::future_not_send, reason = "joined into the startup task")]
    async fn follow_tray(&self) {
        let created = async {
            let tray = TrayClient::acquire()?;
            let spec = TraySpec::new(
                "sendling",
                IconImage::new(ImageData::Svg(TRAY_ICON.to_vec()))
                    .or(ImageData::Png(ICON.to_vec())),
            )
            .with_tooltip("Sendling")
            .with_primary(PrimaryAction::Activate)
            .with_menu(tray_menu(self.station().peek().settings.visibility));
            let item = tray.create_owned(spec).await?;
            let events = tray.events(item.tray.id())?;
            Ok::<_, Box<dyn std::error::Error>>((tray, item, events))
        };
        let (tray, item, events) = match created.await {
            Ok(created) => created,
            Err(err) => {
                log::warn!("tray unavailable: {err}");
                return;
            }
        };
        let id = item.tray.id();
        let clicks = async {
            while let Ok(StreamItem::Event(event)) = events.recv_async().await {
                self.on_tray(&event);
            }
        };
        let radios = async {
            let mut shown = self.station().peek().settings.visibility;
            loop {
                self.visibility_changed().await;
                let visibility = self.station().peek().settings.visibility;
                if visibility != shown {
                    shown = visibility;
                    if let Err(err) = tray.set_menu(id, tray_menu(visibility)).await {
                        log::warn!("tray menu: {err}");
                    }
                }
            }
        };
        tokio::join!(clicks, radios);
    }

    /// Clicks on notifications, also the one that started the app; and
    /// the window for requests no notification could show.
    #[expect(clippy::future_not_send, reason = "joined into the startup task")]
    async fn follow_notifications(&self) {
        let raises = async {
            loop {
                self.notifier().unshown().await;
                self.show_window();
            }
        };
        let clicks = async {
            let Ok(responses) = NotificationResponses::acquire() else {
                return;
            };
            let stream = responses.stream();
            while let Ok(response) = stream.recv_async().await {
                if let Some(click) = Click::from_response(&response) {
                    self.on_notification(click);
                }
                self.notifier().complete(response.ack);
            }
        };
        tokio::join!(raises, clicks);
    }

    fn on_notification(&self, click: Click) {
        match click {
            Click::Open => self.show_window(),
            Click::Answer { id, accepted } => self.answer(id, accepted),
            Click::ShowInFolder(folder) => self.open(&folder),
            Click::OpenLink(link) => self.open(&link),
            Click::BeVisible => self.set_visibility(Visibility::Temporary),
            Click::ReportCrash => self.report_crash(),
            Click::ShowCrashFolder => self.show_crash_folder(),
        }
    }

    fn on_tray(&self, event: &TrayEvent) {
        let item = match event {
            TrayEvent::Activate(_) => MENU_OPEN,
            TrayEvent::ItemActivated(ItemId { value }) => *value,
            _ => return,
        };
        match item {
            MENU_OPEN => self.show_window(),
            MENU_EVERYONE => self.set_visibility(Visibility::Everyone),
            MENU_TEMPORARY => self.set_visibility(Visibility::Temporary),
            MENU_HIDDEN => self.set_visibility(Visibility::Hidden),
            MENU_QUIT if self.station().peek().is_transferring() => {
                // Asks first: the window shows the confirmation.
                self.show_window();
                self.dispatch(Action::AskQuit(true));
            }
            MENU_QUIT => self.quit(),
            other => log::debug!("unknown tray menu item {other}"),
        }
    }

    #[expect(clippy::future_not_send, reason = "joined into the startup task")]
    /// The OS light/dark preference, from istmo.
    async fn follow_theme(&self) {
        let Ok(client) = ThemePreferenceClient::acquire() else {
            return;
        };
        let dark = |preference: &ThemePreference| match preference.color_scheme {
            ColorScheme::Light => Some(false),
            ColorScheme::Dark => Some(true),
            ColorScheme::Auto => None,
        };
        if let Ok(Some(preference)) = client.current() {
            self.dispatch(Action::SystemTheme(dark(&preference)));
        }
        let stream = client.stream();
        while let Ok(preference) = stream.recv_async().await {
            self.dispatch(Action::SystemTheme(dark(&preference)));
        }
    }

    #[expect(clippy::future_not_send, reason = "joined into the startup task")]
    /// The network link, from istmo. Advertising restarts when it
    /// changes, so the mDNS record moves to the new interface.
    async fn follow_network(&self) {
        let Ok(client) = NetworkStateClient::acquire() else {
            return;
        };
        if let Ok(Some(state)) = client.current() {
            self.dispatch(Action::Link(state));
        }
        self.refresh_wifi().await;
        let stream = client.stream();
        while let Ok(state) = stream.recv_async().await {
            let changed = self
                .station()
                .peek()
                .link
                .as_ref()
                // The first reading is not a change: advertising already started.
                .is_some_and(|known| known.link != state.link);
            let online = state.link != LinkKind::None;
            self.dispatch(Action::Link(state));
            self.refresh_wifi().await;
            if changed && online {
                self.advertise();
            }
        }
    }

    #[expect(clippy::future_not_send, reason = "joined into the startup task")]
    /// Later launches of Sendling: their files go to the send flow, and
    /// a launch with none just raises the window.
    async fn follow_launches(&self) {
        let Ok(documents) = Documents::acquire() else {
            return;
        };
        let opened = documents.stream();
        let activations = documents.activations();
        let files = async {
            while let Ok(document) = opened.recv_async().await {
                if let Some(path) = document.path() {
                    self.show_window();
                    self.add_paths(vec![path.to_path_buf()]);
                }
            }
        };
        let raises = async {
            while activations.recv_async().await.is_ok() {
                self.show_window();
            }
        };
        tokio::join!(files, raises);
    }

    /// Drops istmo-dnd receives itself: on Wayland, from the compositor.
    /// Elsewhere Freya's drop events deliver them and nothing arrives here.
    #[expect(clippy::future_not_send, reason = "joined into the startup task")]
    async fn follow_drops(&self) {
        let listening = match DragAndDropClient::acquire() {
            Ok(client) => client.listen(DropOptions::any().with_folders()).await,
            Err(err) => Err(err),
        };
        if let Err(err) = listening {
            log::warn!("system drops unavailable: {err}");
            return;
        }
        let Ok(inbox) = DropInbox::acquire() else {
            return;
        };
        let changes = inbox.drag_changes();
        let drops = inbox.stream();
        let hover = async {
            while let Ok(state) = changes.recv_async().await {
                self.dispatch(Action::Dragging(matches!(state, DragState::Over(_))));
            }
        };
        let dropped = async {
            while let Ok(drop) = drops.recv_async().await {
                self.dispatch(Action::Dragging(false));
                self.add_paths(
                    drop.files
                        .into_iter()
                        .map(|file| file.path.into())
                        .collect(),
                );
            }
        };
        tokio::join!(hover, dropped);
    }
}

/// Quit the app. The window leaves istmo's registry first, while its
/// Wayland connection is alive: istmo-dnd releases its hold on that
/// connection on unregister, and releasing it after winit closed the
/// display crashes the process on the way out.
pub(crate) fn exit(renderer: &mut RendererContext) {
    istmo_window::WindowRegistry::global().unregister(WINDOW);
    renderer.exit();
}

/// Register the window with istmo, so istmo-dnd can take drops for it on
/// Wayland. Freya hands a `dyn Window`, so the handles are resolved here.
fn register_window(window: &dyn freya::winit::window::Window) {
    use freya::winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
    let native = window
        .window_handle()
        .and_then(|handle| Ok((handle.as_raw(), window.display_handle()?.as_raw())))
        .map_err(|err| err.to_string())
        .and_then(|raw| istmo_window::NativeWindow::try_from(raw).map_err(|err| err.to_string()))
        .and_then(|native| {
            istmo_window::WindowRegistry::global()
                .register_native(WINDOW, native)
                .map_err(|err| err.to_string())
        });
    if let Err(err) = native {
        log::warn!("window registration failed: {err}");
    }
}

/// Open, the visibility radios with `visibility` selected, and Quit.
fn tray_menu(visibility: Visibility) -> Vec<MenuNode> {
    MenuBuilder::default()
        .action(MENU_OPEN, "&Open Sendling")
        .default_item()
        .submenu(MENU_VISIBILITY, "&Visible to", |menu| {
            menu.radio(
                MENU_EVERYONE,
                "&Everyone",
                VISIBILITY_GROUP,
                visibility == Visibility::Everyone,
            )
            .radio(
                MENU_TEMPORARY,
                "Everyone for &10 minutes",
                VISIBILITY_GROUP,
                visibility == Visibility::Temporary,
            )
            .radio(
                MENU_HIDDEN,
                "&No one",
                VISIBILITY_GROUP,
                visibility == Visibility::Hidden,
            )
        })
        .separator(MENU_SEPARATOR)
        .action(MENU_QUIT, "&Quit")
        .into_nodes()
}
