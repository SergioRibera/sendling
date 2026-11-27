//! The desktop shell around the UI: the window, the tray icon, and the
//! startup task that feeds the engine's events into the state.
//!
//! The state lives in a global radio station, not in the window, so the
//! window can be closed to the tray (the only way to "hide" it on Wayland)
//! and opened again without losing anything.

use freya::prelude::*;
use freya::tray::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use freya::tray::{TrayEvent, TrayIconBuilder};
use tokio::sync::mpsc::UnboundedReceiver;

use istmo::plugins::{
    ColorScheme, Documents, LinkKind, NetworkStateClient, ThemePreference, ThemePreferenceClient,
};

use istmo_dnd::{DragAndDropClient, DragState, DropInbox, DropOptions};

use crate::controller::Controller;
use crate::memory::WindowSize;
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

const MENU_OPEN: &str = "open";
const MENU_EVERYONE: &str = "visibility-everyone";
const MENU_TEMPORARY: &str = "visibility-temporary";
const MENU_HIDDEN: &str = "visibility-hidden";
const MENU_QUIT: &str = "quit";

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
        .with_app_id("rs.sergioribera.sendling")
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
                renderer.exit();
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
    let tray = controller.clone();
    let config = LaunchConfig::new()
        .with_font(sendling_tokens::font::FAMILY_UI, FIGTREE)
        .with_default_font(sendling_tokens::font::FAMILY_UI)
        // The tray keeps the app alive with no window.
        .with_exit_on_close(false)
        .with_task(move |launcher| startup.run(launcher, events))
        .with_tray(tray_icon, move |event, mut renderer| {
            on_tray(&tray, &event, &mut renderer);
        });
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
    async fn run(self, launcher: LaunchHandle, mut events: UnboundedReceiver<Event>) {
        self.set_launcher(launcher);
        self.advertise();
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
            self.sync_open_at_login()
        );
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

fn tray_icon() -> freya::tray::TrayIcon {
    let menu = Menu::new();
    let visibility = Submenu::new("Visible to", true);
    let items = [
        (MENU_EVERYONE, "Everyone"),
        (MENU_TEMPORARY, "Everyone for 10 minutes"),
        (MENU_HIDDEN, "No one"),
    ];
    for (id, label) in items {
        if let Err(err) = visibility.append(&MenuItem::with_id(id, label, true, None)) {
            log::warn!("tray menu: {err}");
        }
    }
    let open = MenuItem::with_id(MENU_OPEN, "Open Sendling", true, None);
    let separator = PredefinedMenuItem::separator();
    let quit = MenuItem::with_id(MENU_QUIT, "Quit", true, None);
    if let Err(err) = menu.append_items(&[&open, &visibility, &separator, &quit]) {
        log::warn!("tray menu: {err}");
    }
    TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Sendling")
        .with_icon(LaunchConfig::tray_icon(ICON))
        .build()
        .expect("invariant: the tray icon is built from a valid embedded PNG")
}

fn on_tray(controller: &Controller, event: &TrayEvent, renderer: &mut RendererContext) {
    let TrayEvent::Menu(MenuEvent { id }) = event else {
        return;
    };
    match id.as_ref() {
        MENU_OPEN => controller.show_window_in(renderer),
        MENU_EVERYONE => controller.set_visibility(Visibility::Everyone),
        MENU_TEMPORARY => controller.set_visibility(Visibility::Temporary),
        MENU_HIDDEN => controller.set_visibility(Visibility::Hidden),
        MENU_QUIT => {
            if controller.station().peek().is_transferring() {
                // Asks first: the window shows the confirmation.
                controller.show_window_in(renderer);
                controller.dispatch(crate::state::Action::AskQuit(true));
            } else {
                renderer.exit();
            }
        }
        other => log::debug!("unknown tray menu item {other}"),
    }
}
