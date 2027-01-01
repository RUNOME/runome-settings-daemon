//! What is in the calendar, in the form that programs pass to each other.

/// Where the events are found on the session bus, next to the settings.
pub const CALENDAR_PATH: &str = "/org/runome/Calendar";

/// Something that happens at a time or on whole days.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct CalendarEvent {
    /// Seconds since 1970, which is the start of a day in universal time for events on whole days.
    pub start: i64,
    /// The first second after the event.
    pub end: i64,
    pub is_all_day: bool,
    pub title: String,
    pub location: String,
    /// The name in the calendar of this desktop, or nothing for events of other programs.
    pub id: String,
}

/// An event with its parts in the order above.
pub type EventParts = (i64, i64, bool, String, String, String);

impl From<CalendarEvent> for EventParts {
    fn from(event: CalendarEvent) -> Self {
        (
            event.start,
            event.end,
            event.is_all_day,
            event.title,
            event.location,
            event.id,
        )
    }
}

impl From<EventParts> for CalendarEvent {
    fn from((start, end, is_all_day, title, location, id): EventParts) -> Self {
        Self {
            start,
            end,
            is_all_day,
            title,
            location,
            id,
        }
    }
}
