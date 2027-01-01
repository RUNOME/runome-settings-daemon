//! Tells programs made for GNOME whether they may remember the files that were used.

use std::{process::Command, thread, time::Duration};

use rtk::programs::output_within;
use runome_settings_daemon::Settings;
use tracing::warn;

const SCHEMA: &str = "org.gnome.desktop.privacy";
/// The age that means files are never forgotten.
const FOREVER: i64 = -1;

/// Returns what the programs look for, with its value.
fn values(settings: &Settings) -> [(&'static str, String); 2] {
    let days = match settings.history_days {
        0 => FOREVER,
        days => i64::from(days),
    };
    [
        ("remember-recent-files", settings.remembers_files.to_string()),
        ("recent-files-max-age", days.to_string()),
    ]
}

/// Passes a change on, without waiting for it.
pub fn follow_change(before: &Settings, now: &Settings) {
    const LIMIT: Duration = Duration::from_secs(5);
    let (known, wanted) = (values(before), values(now));
    if known == wanted {
        return;
    }
    let write = move || {
        for (key, value) in wanted {
            let written = output_within(Command::new("gsettings").args(["set", SCHEMA, key, &value]), "", LIMIT);
            match written {
                Ok(output) if output.status.success() => {}
                Ok(output) => {
                    warn!(status = %output.status, key, "Other programs did not learn about the file history")
                }
                Err(error) => warn!(%error, "Other programs did not learn about the file history"),
            }
        }
    };
    if let Err(error) = thread::Builder::new().name("privacy".to_owned()).spawn(write) {
        warn!(%error, "Other programs did not learn about the file history");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_limit_is_written_as_programs_expect_it() {
        let mut settings = Settings::default();
        assert_eq!(values(&settings).map(|(_, value)| value), ["true", "-1"]);
        settings.remembers_files = false;
        settings.history_days = 7;
        assert_eq!(values(&settings).map(|(_, value)| value), ["false", "7"]);
    }
}
