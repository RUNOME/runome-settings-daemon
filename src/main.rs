//! Keeps the settings and the calendar of the desktop, asks for the weather and watches the battery.

mod agenda;
mod battery;
mod games;
mod privacy;
mod service;
mod tidy;
mod weather;

use std::{env, pin::pin, process::ExitCode, sync::Arc};

use futures::future::{join, select};
use runome_settings_daemon::{SETTINGS_NAME, SETTINGS_PATH, Settings, settings::settings_file, watchdog};
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;
use zbus::connection;

use crate::service::{DesktopInterface, PORTAL_PATH, PortalInterface, Store};

const PORTAL_NAME: &str = "org.freedesktop.impl.portal.desktop.runome";

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let file = settings_file()?;
    // Starting with defaults would later overwrite a file that only has a typing mistake.
    let settings = Settings::load(&file).map_err(|error| format!("could not read {}: {error}", file.display()))?;
    let store = Store::new(file, settings);
    let weather_store = Arc::clone(&store);
    tidy::start(Arc::clone(&store))?;
    let session = connection::Builder::session()
        .serve_at(SETTINGS_PATH, DesktopInterface(store.clone()))
        .serve_at(PORTAL_PATH, PortalInterface(store))
        .name(SETTINGS_NAME)
        .name(PORTAL_NAME)
        .build()
        .await
        .map_err(|error| format!("another copy may be running: {error}"))?;
    if let Err(error) = watchdog::start(SETTINGS_NAME.try_into()?) {
        warn!(%error, "Nothing starts the settings again if they hang");
    }
    info!("The settings are ready");
    let watch = async {
        if let Err(error) = battery::watch(&session).await {
            warn!(%error, "There will be no warning when the battery is low");
        }
        std::future::pending::<()>().await;
    };
    let games = async {
        if let Err(error) = games::serve(&session).await {
            warn!(%error, "The power mode does not follow games");
        }
        std::future::pending::<()>().await;
    };
    if let Err(error) = agenda::serve(&session).await {
        warn!(%error, "There is no calendar");
    }
    if let Err(error) = weather::serve(&session, weather_store).await {
        warn!(%error, "There is no weather");
    }
    // The session is over when its bus is gone.
    let work = join(watch, games);
    select(pin!(session.closed()), pin!(work)).await;
    Ok(())
}

const HELP: &str = "runome-settings-daemon, keeps the settings of the RUNOME desktop

Usage: runome-settings-daemon [--help]

The session starts this program, which runs until the session ends.";

fn main() -> ExitCode {
    if let Some(option) = env::args().nth(1) {
        if option == "--help" {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        eprintln!("Unknown option {option}, see --help");
        return ExitCode::FAILURE;
    }
    let filter = EnvFilter::try_from_env("RUNOME_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    match zbus::block_on(run()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            error!(%error, "The settings are not available");
            ExitCode::FAILURE
        }
    }
}
