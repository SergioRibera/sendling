//! Shared app shell: the same entry for desktop and (later) mobile.
//!
//! [`App`] owns the istmo runtime the plugin clients are acquired from.

use std::sync::Arc;

use istmo::Runtime;

/// Application state shared by every shell.
#[derive(Debug)]
pub struct App {
    runtime: Arc<Runtime>,
}

/// Why the desktop app could not start.
#[cfg(not(any(
    target_os = "android",
    target_os = "ios",
    target_os = "tvos",
    target_os = "watchos",
    target_os = "visionos",
)))]
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("cannot start the async runtime")]
    Tokio(#[source] std::io::Error),
    #[error("an istmo plugin is not available")]
    Plugin(#[from] istmo::IstmoError),
}

impl App {
    #[must_use]
    pub const fn new(runtime: Arc<Runtime>) -> Self {
        Self { runtime }
    }

    /// Runtime the plugin clients are acquired from.
    #[must_use]
    pub const fn runtime(&self) -> &Arc<Runtime> {
        &self.runtime
    }

    /// Desktop entry point: load the settings, start the protocol engine
    /// and run the window and the tray until the user quits.
    ///
    /// `minimized` opens to the tray only (launch at login passes it).
    ///
    /// # Errors
    /// The tokio runtime or a plugin client cannot be created.
    #[cfg(not(any(
        target_os = "android",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "visionos",
    )))]
    pub fn run_desktop(self, minimized: bool) -> Result<(), StartError> {
        use freya::radio::RadioStation;
        use istmo_file_picker::FilePickerClient;
        use istmo_opener::OpenerClient;

        use crate::controller::Controller;
        use crate::memory::Memory;
        use crate::service::Service;
        use crate::settings::SettingsStore;
        use crate::state::AppState;

        let tokio = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("sendling-tokio")
            .build()
            .map_err(StartError::Tokio)?;
        // Freya runs on this thread; the engine and the plugin calls run on
        // tokio, which stays entered for the whole app.
        let _tokio = tokio.enter();

        let store = tokio.block_on(SettingsStore::open(&self.runtime))?;
        let settings = tokio.block_on(store.load());
        // Before anything else runs, so a crash from here on is recorded.
        crate::crashes::set_enabled(settings.crash_reports);
        let memory = tokio.block_on(Memory::open(&self.runtime))?;
        let remembered = tokio.block_on(memory.load_all());
        let start_minimized = minimized || settings.start_minimized;
        let picker = FilePickerClient::from_runtime(&self.runtime)?;
        let opener = OpenerClient::from_runtime(&self.runtime)?;

        let crash = crate::crashes::Crash::newest_after(remembered.crashes_seen);
        let mut state = AppState::new(settings, remembered);
        state.crash = crash;
        let station = RadioStation::create_global(state);
        let (service, events) = Service::start();
        let controller = Controller::new(station, service, store, memory, picker, opener);

        freya::prelude::launch(crate::shell::launch_config(
            controller,
            events,
            start_minimized,
        ));
        Ok(())
    }

    /// Mobile entry point; the mobile UI comes later.
    pub fn run_mobile(self) {
        log::info!("sendling mobile shell started: {self:?}");
    }
}
