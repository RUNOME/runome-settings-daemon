//! Reads the calendars of the program that GNOME keeps them with, such as those of online accounts.

use std::{collections::HashMap, time::Duration};

use chrono::DateTime;
use tracing::debug;
use zbus::{
    Connection, OwnedObjectPath, OwnedVariant,
    connection::Builder,
    fdo::{DBusProxy, ObjectManagerProxy},
};

use super::reading::Range;

const SOURCES: &str = "org.gnome.evolution.dataserver.Sources5";
const SOURCES_PATH: &str = "/org/gnome/evolution/dataserver/SourceManager";
const SOURCE: &str = "org.gnome.evolution.dataserver.Source";
/// A calendar on the internet may take a while, but nobody waits forever.
const PATIENCE: Duration = Duration::from_secs(20);

#[zbus::proxy(
    interface = "org.gnome.evolution.dataserver.CalendarFactory",
    default_service = "org.gnome.evolution.dataserver.Calendar8",
    default_path = "/org/gnome/evolution/dataserver/CalendarFactory"
)]
trait CalendarFactory {
    fn open_calendar(&self, source: &str) -> zbus::Result<(String, String)>;
}

#[zbus::proxy(interface = "org.gnome.evolution.dataserver.Calendar", assume_defaults = false)]
trait Calendar {
    fn open(&self) -> zbus::Result<Vec<String>>;
    fn get_object_list(&self, query: &str) -> zbus::Result<Vec<String>>;
}

/// Returns whether the description of a source is a calendar that the user wants to see.
fn is_shown_calendar(description: &str) -> bool {
    let mut group = "";
    let (mut is_calendar, mut is_enabled, mut is_selected) = (false, true, true);
    for line in description.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            group = name;
            is_calendar |= name == "Calendar";
        }
        match (group, line) {
            ("Data Source", "Enabled=false") => is_enabled = false,
            ("Calendar", "Selected=false") => is_selected = false,
            _ => {}
        }
    }
    is_calendar && is_enabled && is_selected
}

fn text<'a>(properties: &'a HashMap<String, OwnedVariant>, name: &str) -> Option<&'a str> {
    properties.get(name)?.downcast_ref::<&str>().ok()
}

/// Returns the question for everything that happens in a range.
fn question(range: Range) -> Option<String> {
    let time = |seconds| {
        let time = DateTime::from_timestamp(seconds, 0)?;
        Some(time.format("(make-time \"%Y%m%dT%H%M%SZ\")").to_string())
    };
    Some(format!(
        "(occur-in-time-range? {} {})",
        time(range.from)?,
        time(range.until)?
    ))
}

async fn read_calendar(bus: &Connection, source: &str, question: &str) -> zbus::Result<String> {
    let (path, name) = CalendarFactoryProxy::new(bus).await?.open_calendar(source).await?;
    let calendar = CalendarProxy::builder(bus).destination(name).path(path).build().await?;
    calendar.open().await?;
    let events = calendar.get_object_list(question).await?;
    Ok(format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{}\r\nEND:VCALENDAR\r\n",
        events
            .iter()
            .map(|event| event.trim_end())
            .collect::<Vec<_>>()
            .join("\r\n")
    ))
}

/// Returns the text of every calendar with the events of a range, or nothing without that program.
pub async fn read(range: Range) -> zbus::Result<Vec<String>> {
    let Some(question) = question(range) else {
        return Ok(Vec::new());
    };
    let bus = Builder::session().method_timeout(PATIENCE).build().await?;
    let names = DBusProxy::new(&bus).await?.list_activatable_names().await?;
    if !names.iter().any(|name| name.as_str() == SOURCES) {
        return Ok(Vec::new());
    }
    let manager = ObjectManagerProxy::builder(&bus)
        .destination(SOURCES)
        .path(SOURCES_PATH)
        .build()
        .await?;
    let objects: HashMap<OwnedObjectPath, _> = manager.get_managed_objects().await?;
    let mut calendars = Vec::new();
    for interfaces in objects.values() {
        let Some((_, properties)) = interfaces.iter().find(|(name, _)| name.as_str() == SOURCE) else {
            continue;
        };
        let (Some(source), Some(description)) = (text(properties, "UID"), text(properties, "Data")) else {
            continue;
        };
        if !is_shown_calendar(description) {
            continue;
        }
        match read_calendar(&bus, source, &question).await {
            Ok(calendar) => calendars.push(calendar),
            Err(error) => debug!(%error, source, "A calendar gave no answer"),
        }
    }
    Ok(calendars)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_calendars_in_use_are_read() {
        let calendar =
            "[Data Source]\nDisplayName=Personal\nEnabled=true\n\n[Calendar]\nBackendName=local\nSelected=true\n";
        assert!(is_shown_calendar(calendar));
        assert!(!is_shown_calendar(&calendar.replace("Selected=true", "Selected=false")));
        assert!(!is_shown_calendar(&calendar.replace("Enabled=true", "Enabled=false")));
        assert!(!is_shown_calendar(
            "[Data Source]\nEnabled=true\n\n[Task List]\nSelected=true\n"
        ));
    }

    #[test]
    fn the_question_names_the_range() {
        let range = Range {
            from: 0,
            until: 1_798_761_600,
        };
        assert_eq!(
            question(range).as_deref(),
            Some("(occur-in-time-range? (make-time \"19700101T000000Z\") (make-time \"20270101T000000Z\"))")
        );
    }
}
