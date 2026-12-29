//! Keeps the settings of the desktop, tells programs about them and watches the battery.

mod battery;
mod service;
mod settings;

use std::{pin::pin, process::ExitCode};

use futures::future::select;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;
use zbus::connection;

use crate::{
    service::{DesktopInterface, OBJECT_PATH, PORTAL_PATH, PortalInterface, Store},
    settings::{Settings, settings_file},
};

const SETTINGS_NAME: &str = "org.rnome.Settings";
const PORTAL_NAME: &str = "org.freedesktop.impl.portal.desktop.rnome";

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let file = settings_file()?;
    // Starting with defaults would later overwrite a file that only has a typing mistake.
    let settings = Settings::load(&file).map_err(|error| format!("could not read {}: {error}", file.display()))?;
    let store = Store::new(file, settings);
    let session = connection::Builder::session()
        .serve_at(OBJECT_PATH, DesktopInterface(store.clone()))
        .serve_at(PORTAL_PATH, PortalInterface(store))
        .name(SETTINGS_NAME)
        .name(PORTAL_NAME)
        .build()
        .await
        .map_err(|error| format!("another copy may be running: {error}"))?;
    info!("The settings are ready");
    let watch = async {
        if let Err(error) = battery::watch(&session).await {
            warn!(%error, "There will be no warning when the battery is low");
        }
        std::future::pending::<()>().await;
    };
    // The session is over when its bus is gone.
    select(pin!(session.closed()), pin!(watch)).await;
    Ok(())
}

fn main() -> ExitCode {
    let filter = EnvFilter::try_from_env("RNOME_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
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
