//! The calendar of this desktop, which is a file that other calendar programs can open too.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};
use icalendar::{Calendar, Component, Event, EventLike};
use runome_settings_daemon::events::CalendarEvent;

const FILE: &str = "runome/calendar.ics";

/// Returns where the calendar of the user is.
pub fn calendar_file() -> Option<PathBuf> {
    Some(rtk::folders::data_home()?.join(FILE))
}

fn read(file: &Path) -> io::Result<Calendar> {
    match fs::read_to_string(file) {
        Ok(text) => text.parse().map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Calendar::new()),
        Err(error) => Err(error),
    }
}

/// Replaces the file in one step, so a crash never leaves half of it.
fn write(file: &Path, calendar: &Calendar) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let new_file = file.with_extension("ics.new");
    fs::write(&new_file, calendar.to_string())?;
    fs::rename(new_file, file)
}

/// Adds an event and returns the name it got.
pub fn add(file: &Path, event: &CalendarEvent) -> io::Result<String> {
    let time = |seconds: i64| {
        DateTime::<Utc>::from_timestamp(seconds, 0)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the time is not valid"))
    };
    let (start, end) = (time(event.start)?, time(event.end)?);
    if end < start {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the event ends before it starts",
        ));
    }
    let mut calendar = read(file)?;
    let id = format!(
        "{}-{}@runome",
        jiff::Timestamp::now().as_nanosecond(),
        std::process::id()
    );
    let mut entry = Event::with_uid(&id);
    entry.summary(&event.title);
    if !event.location.is_empty() {
        entry.location(&event.location);
    }
    if event.is_all_day {
        entry.starts(start.date_naive()).ends(end.date_naive());
    } else {
        entry.starts(start).ends(end);
    }
    calendar.push(entry.done());
    write(file, &calendar)?;
    Ok(id)
}

/// Removes an event, with all its days if it repeats.
pub fn remove(file: &Path, id: &str) -> io::Result<()> {
    let mut calendar = read(file)?;
    let is_removed = |component: &icalendar::CalendarComponent| {
        component.as_event().is_some_and(|event| event.get_uid() == Some(id))
    };
    let count = calendar.components.len();
    calendar.components.retain(|component| !is_removed(component));
    if calendar.components.len() == count {
        return Err(io::Error::new(io::ErrorKind::NotFound, "there is no such event"));
    }
    write(file, &calendar)
}

#[cfg(test)]
mod tests {
    use std::env;

    use chrono_tz::Tz;

    use super::*;
    use crate::agenda::reading::{Range, events_in};

    const DAY: i64 = 24 * 60 * 60;

    #[test]
    fn events_stay_until_they_are_removed() {
        let folder = env::temp_dir().join(format!("runome-calendar-{}", std::process::id()));
        let file = folder.join(FILE);
        let party = CalendarEvent {
            start: 1_800_000_000,
            end: 1_800_003_600,
            title: "Party, with; signs\nand lines".to_owned(),
            location: "Home".to_owned(),
            ..CalendarEvent::default()
        };
        let trip = CalendarEvent {
            start: 20_833 * DAY,
            end: 20_835 * DAY,
            is_all_day: true,
            title: "Trip".to_owned(),
            ..CalendarEvent::default()
        };
        let party_id = add(&file, &party).expect("the folder can be written");
        add(&file, &trip).expect("the folder can be written");
        let range = Range {
            from: 20_800 * DAY,
            until: 20_900 * DAY,
        };
        let events = || {
            events_in(
                &fs::read_to_string(&file).expect("the file exists"),
                range,
                Tz::UTC,
                true,
            )
        };
        let found = events();
        assert_eq!(found.len(), 2);
        assert_eq!(found[1].id, party_id);
        let without_id = |event: &CalendarEvent| CalendarEvent {
            id: String::new(),
            ..event.clone()
        };
        assert_eq!(found.iter().map(without_id).collect::<Vec<_>>(), [trip, party]);
        remove(&file, &party_id).expect("the event exists");
        assert!(remove(&file, &party_id).is_err());
        assert_eq!(events().len(), 1);
        fs::remove_dir_all(folder).expect("the folder is ours");
    }

    #[test]
    fn an_event_cannot_end_before_it_starts() {
        let event = CalendarEvent {
            start: 1,
            ..CalendarEvent::default()
        };
        assert!(add(Path::new("/dev/null/calendar.ics"), &event).is_err());
    }
}
