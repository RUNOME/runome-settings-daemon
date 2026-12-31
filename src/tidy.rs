//! Deletes old files from the trash and from the list of recent files, if the user wants that.

use std::{io, process::Command, sync::Arc, thread, time::Duration};

use runome_settings_daemon::Settings;
use tracing::warn;

use crate::service::Store;

/// The desktop starts first, so nothing slows the login down.
const FIRST_WAIT: Duration = Duration::from_mins(3);
const WAIT: Duration = Duration::from_hours(12);
/// The file manager knows where the trash of every disk is.
const PROGRAM: &str = "rnautilus";
const TIDY_OPTION: &str = "--tidy";

fn is_wanted(settings: &Settings) -> bool {
    settings.empties_trash || settings.history_days > 0
}

fn tidy() -> io::Result<()> {
    let status = Command::new(PROGRAM).arg(TIDY_OPTION).status()?;
    if status.success() {
        return Ok(());
    }
    Err(io::Error::other(status.to_string()))
}

/// Starts the work beside everything else for as long as this program runs.
pub fn start(store: Arc<Store>) -> io::Result<()> {
    let work = move || {
        thread::sleep(FIRST_WAIT);
        loop {
            if is_wanted(&store.current())
                && let Err(error) = tidy()
            {
                warn!(%error, "Old files stay in the trash or in the list of recent files");
            }
            thread::sleep(WAIT);
        }
    };
    thread::Builder::new().name("tidy".to_owned()).spawn(work).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_deleted_without_a_wish() {
        let mut settings = Settings::default();
        assert!(!is_wanted(&settings));
        settings.empties_trash = true;
        assert!(is_wanted(&settings));
    }
}
