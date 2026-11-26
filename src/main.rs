//! Desktop entry point. Mobile targets get an empty `main` so the same
//! manifest builds the `cdylib`, the `staticlib` and this binary.

#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

#[cfg(not(any(
    target_os = "android",
    target_os = "ios",
    target_os = "tvos",
    target_os = "watchos",
    target_os = "visionos",
)))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use sendling::{app::App, desktop};

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "sendling=info,warn".into()),
        )
        .init();

    // Launch at login starts Sendling with `--minimized`: tray only.
    let minimized = std::env::args().any(|arg| arg == "--minimized");
    let Some(desktop) = desktop::start()? else {
        // Already running: that instance took this launch.
        return Ok(());
    };
    App::new(std::sync::Arc::clone(&desktop.runtime)).run_desktop(minimized)?;
    drop(desktop);
    Ok(())
}

#[cfg(any(
    target_os = "android",
    target_os = "ios",
    target_os = "tvos",
    target_os = "watchos",
    target_os = "visionos",
))]
#[allow(
    clippy::missing_const_for_fn,
    reason = "fires only for the test harness build; `main` cannot be `const`"
)]
fn main() {}
