//! Shows programs what is in the calendars of the user, and lets them add events of their own.

mod evolution;
mod own;
mod reading;

use std::{
    fs, io,
    path::PathBuf,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    thread,
    time::Duration,
};

use chrono_tz::Tz;
use runome_settings_daemon::events::{CALENDAR_PATH, CalendarEvent, EventParts};
use tracing::{debug, warn};
use zbus::{Connection, fdo};

use self::reading::{Range, events_in};

/// How often calendars on the internet are looked at again.
const REFRESH_INTERVAL: Duration = Duration::from_mins(5);
/// Longer ranges would take too much time to read.
const MAX_RANGE_SECONDS: i64 = 400 * 24 * 60 * 60;

/// What a program wants from the thread that reads the calendars.
enum Ask {
    Show(Range),
    Again,
}

pub struct CalendarInterface {
    /// The calendar of this desktop.
    file: Option<PathBuf>,
    events: Vec<CalendarEvent>,
    asks: Sender<Ask>,
}

impl CalendarInterface {
    fn file(&self) -> fdo::Result<&PathBuf> {
        let missing = || fdo::Error::FileNotFound("the user has no home folder".to_owned());
        self.file.as_ref().ok_or_else(missing)
    }

    fn ask(&self, ask: Ask) -> fdo::Result<()> {
        let ended = |_| fdo::Error::Failed("the calendars are not read any more".to_owned());
        self.asks.send(ask).map_err(ended)
    }
}

fn refusal(error: io::Error) -> fdo::Error {
    fdo::Error::IOError(format!("could not change the calendar: {error}"))
}

#[zbus::interface(name = "org.runome.Calendar")]
impl CalendarInterface {
    /// Everything that happens in the range that was asked for last.
    #[zbus(property)]
    fn events(&self) -> Vec<EventParts> {
        self.events.iter().cloned().map(EventParts::from).collect()
    }

    /// Chooses the range of the events in seconds since 1970.
    fn show(&self, from: i64, until: i64) -> fdo::Result<()> {
        let is_valid = until
            .checked_sub(from)
            .is_some_and(|length| (1..=MAX_RANGE_SECONDS).contains(&length));
        if !is_valid {
            return Err(fdo::Error::InvalidArgs(
                "the range has to end after its start, within a year".to_owned(),
            ));
        }
        self.ask(Ask::Show(Range { from, until }))
    }

    /// Adds an event to the calendar of this desktop and returns its name.
    fn add(&self, event: EventParts) -> fdo::Result<String> {
        let id = own::add(self.file()?, &event.into()).map_err(refusal)?;
        self.ask(Ask::Again)?;
        Ok(id)
    }

    /// Removes an event of the calendar of this desktop.
    fn remove(&self, id: &str) -> fdo::Result<()> {
        own::remove(self.file()?, id).map_err(refusal)?;
        self.ask(Ask::Again)
    }
}

/// Returns the time zone of the computer, which may change while this program runs.
fn home_zone() -> Tz {
    let zone = jiff::tz::TimeZone::try_system().ok();
    let name = zone.as_ref().and_then(|zone| zone.iana_name());
    name.and_then(|name| name.parse().ok()).unwrap_or(Tz::UTC)
}

/// Reads the events of a range from all calendars.
fn read(file: Option<&PathBuf>, range: Range) -> Vec<CalendarEvent> {
    let home = home_zone();
    let own = file.and_then(|file| fs::read_to_string(file).ok()).unwrap_or_default();
    let mut events = if own.is_empty() {
        Vec::new()
    } else {
        events_in(&own, range, home, true)
    };
    match zbus::block_on(evolution::read(range)) {
        Ok(calendars) => events.extend(calendars.iter().flat_map(|text| events_in(text, range, home, false))),
        Err(error) => debug!(%error, "The calendars of other programs are not known"),
    }
    events.sort();
    events
}

async fn publish(bus: &Connection, events: Vec<CalendarEvent>) -> zbus::Result<()> {
    let interface = bus
        .object_server()
        .interface::<_, CalendarInterface>(CALENDAR_PATH)
        .await?;
    let mut calendar = interface.get_mut().await;
    calendar.events = events;
    calendar.events_changed(interface.signal_emitter()).await
}

/// Reads the calendars whenever somebody asks and from time to time, until nobody can ask any more.
fn follow(bus: &Connection, file: Option<PathBuf>, asks: &Receiver<Ask>) {
    let mut range = None;
    let mut last = Vec::new();
    loop {
        // Without somebody who looks at the calendar there is nothing to read.
        let ask = match range {
            None => asks.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(_) => asks.recv_timeout(REFRESH_INTERVAL),
        };
        let waiting = asks.try_iter();
        match ask {
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
            Ok(first) => {
                // Only the last range matters when somebody goes through the months quickly.
                for ask in std::iter::once(first).chain(waiting) {
                    if let Ask::Show(wanted) = ask {
                        range = Some(wanted);
                    }
                }
            }
        }
        let Some(range) = range else {
            continue;
        };
        let events = read(file.as_ref(), range);
        if events != last {
            last.clone_from(&events);
            if let Err(error) = zbus::block_on(publish(bus, events)) {
                warn!(%error, "Nobody hears about the events");
            }
        }
    }
}

/// Offers the calendar for as long as the bus is there.
pub async fn serve(bus: &Connection) -> zbus::Result<()> {
    let (asks, asked) = channel();
    let file = own::calendar_file();
    let interface = CalendarInterface {
        file: file.clone(),
        events: Vec::new(),
        asks,
    };
    bus.object_server().at(CALENDAR_PATH, interface).await?;
    let bus = bus.clone();
    thread::Builder::new()
        .name("calendar".to_owned())
        .spawn(move || follow(&bus, file, &asked))?;
    Ok(())
}
