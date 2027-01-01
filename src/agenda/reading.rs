//! Finds out what happens in a range of time from the text that calendar programs share.

use std::collections::BTreeSet;

use chrono::{DateTime, NaiveDateTime, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use icalendar::{Calendar, CalendarDateTime, Component, DatePerhapsTime, Event, EventLike, EventStatus, Property};
use jiff::{SignedDuration, Span, SpanRelativeTo};
use rrule::RRuleSet;
use runome_settings_daemon::events::CalendarEvent;
use tracing::debug;

/// How often one event can happen in the range that a program shows.
const MAX_REPEATS: u16 = 500;
const DATE_FORMAT: &str = "%Y%m%d";
const TIME_FORMAT: &str = "%Y%m%dT%H%M%S";

/// A range of time in seconds since 1970, without its end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Range {
    pub from: i64,
    pub until: i64,
}

impl Range {
    fn overlaps(self, start: i64, end: i64) -> bool {
        // An event without a length still happens.
        start < self.until && end.max(start + 1) > self.from
    }
}

/// Finds a time zone, whose name some programs put behind their own name.
fn zone_named(name: &str) -> Option<Tz> {
    let starts = std::iter::once(0).chain(name.match_indices('/').map(|(place, _)| place + 1));
    starts.into_iter().find_map(|start| name[start..].parse().ok())
}

/// A start or end with everything that is needed to repeat it.
#[derive(Clone, Copy, Debug)]
struct Moment {
    local: NaiveDateTime,
    zone: Tz,
    is_all_day: bool,
}

impl Moment {
    /// Reads a date, which has no time zone, or a time, which has the one of the computer if it names none.
    fn new(value: DatePerhapsTime, home: Tz) -> Self {
        let (local, zone, is_all_day) = match value {
            DatePerhapsTime::Date(date) => (date.and_time(NaiveTime::MIN), Tz::UTC, true),
            DatePerhapsTime::DateTime(CalendarDateTime::Floating(local)) => (local, home, false),
            DatePerhapsTime::DateTime(CalendarDateTime::Utc(time)) => (time.naive_utc(), Tz::UTC, false),
            DatePerhapsTime::DateTime(CalendarDateTime::WithTimezone { date_time, tzid }) => {
                (date_time, zone_named(&tzid).unwrap_or(home), false)
            }
        };
        Self {
            local,
            zone,
            is_all_day,
        }
    }

    /// Returns the seconds since 1970, also for a time that the clock skips or repeats when summer begins or ends.
    fn seconds(self) -> i64 {
        let time = self.zone.from_local_datetime(&self.local);
        time.earliest()
            .map_or_else(|| self.local.and_utc().timestamp(), |time| time.timestamp())
    }

    /// Writes the time for the library that repeats it.
    fn text(self) -> String {
        let local = self.local.format(TIME_FORMAT);
        if self.zone == Tz::UTC {
            format!(":{local}Z")
        } else {
            format!(";TZID={}:{local}", self.zone)
        }
    }
}

/// Returns how long an event takes in seconds.
fn length(event: &Event, start: Moment, home: Tz) -> i64 {
    const DAY: SignedDuration = SignedDuration::from_hours(24);
    if let Some(end) = event.get_end() {
        return (Moment::new(end, home).seconds() - start.seconds()).max(0);
    }
    let span: Option<Span> = event.property_value("DURATION").and_then(|text| text.parse().ok());
    let duration = span.and_then(|span| span.to_duration(SpanRelativeTo::days_are_24_hours()).ok());
    let usual = if start.is_all_day { DAY } else { SignedDuration::ZERO };
    duration.unwrap_or(usual).as_secs().max(0)
}

/// Returns whether a rule repeats an event on other days, since shorter steps would take forever to count.
fn is_sensible(rule: &str) -> bool {
    const SHORT_STEPS: [&str; 3] = ["FREQ=SECONDLY", "FREQ=MINUTELY", "FREQ=HOURLY"];
    !rule.split(';').any(|part| SHORT_STEPS.contains(&part))
}

/// Returns a rule whose last day has the form that the library expects next to the start.
fn complete_rule(rule: &str) -> String {
    const LAST_DAY: &str = "UNTIL=";
    let complete = |part: &str| match part.strip_prefix(LAST_DAY) {
        Some(day) if !day.contains('T') => format!("{LAST_DAY}{day}T235959Z"),
        Some(time) if !time.ends_with('Z') => format!("{LAST_DAY}{time}Z"),
        _ => part.to_owned(),
    };
    rule.split(';').map(complete).collect::<Vec<_>>().join(";")
}

/// Lists dates that a property names, which can be many in one line.
fn listed_dates(event: &Event, name: &str, home: Tz) -> Vec<Moment> {
    let several = event.multi_properties().get(name).into_iter().flatten();
    let all = event.properties().get(name).into_iter().chain(several);
    let dates = |property: &Property| {
        let zone = property.params().get("TZID").and_then(|zone| zone_named(zone.value()));
        let values: Vec<String> = property.value().split(',').map(str::to_owned).collect();
        values
            .into_iter()
            .filter_map(move |value| read_date(&value, zone.unwrap_or(home)))
    };
    all.flat_map(dates).collect()
}

fn read_date(text: &str, zone: Tz) -> Option<Moment> {
    if let Ok(date) = chrono::NaiveDate::parse_from_str(text, DATE_FORMAT) {
        return Some(Moment::new(DatePerhapsTime::Date(date), zone));
    }
    let (time, zone) = match text.strip_suffix('Z') {
        Some(time) => (time, Tz::UTC),
        None => (text, zone),
    };
    Some(Moment {
        local: NaiveDateTime::parse_from_str(time, TIME_FORMAT).ok()?,
        zone,
        is_all_day: false,
    })
}

/// Returns when an event begins within a range, where its length counts too.
fn starts(event: &Event, start: Moment, length: i64, range: Range, home: Tz) -> Vec<i64> {
    let Some(rule) = event.property_value("RRULE").filter(|rule| is_sensible(rule)) else {
        return Vec::from([start.seconds()]);
    };
    let mut text = format!("DTSTART{}\nRRULE:{}", start.text(), complete_rule(rule));
    for (name, dates) in ["RDATE", "EXDATE"].map(|name| (name, listed_dates(event, name, home))) {
        for date in dates {
            text.push_str(&format!("\n{name}{}", date.text()));
        }
    }
    let rules: RRuleSet = match text.parse() {
        Ok(rules) => rules,
        Err(error) => {
            debug!(%error, "An event does not repeat, because its rule is not understood");
            return Vec::from([start.seconds()]);
        }
    };
    let time = |seconds: i64| {
        DateTime::from_timestamp(seconds, 0).map(|time: DateTime<Utc>| time.with_timezone(&rrule::Tz::UTC))
    };
    let (Some(from), Some(until)) = (time(range.from - length), time(range.until)) else {
        return Vec::new();
    };
    // The limit ends the search for rules that never fit, such as a 30th of February.
    let found = rules.limit().after(from).before(until).all(MAX_REPEATS);
    found.dates.iter().map(DateTime::timestamp).collect()
}

/// Returns everything that happens in a range according to the text of a calendar.
///
/// Only events of the calendar of this desktop keep their names, because others cannot be changed here.
pub fn events_in(text: &str, range: Range, home: Tz, is_own: bool) -> Vec<CalendarEvent> {
    let calendar: Calendar = match text.parse() {
        Ok(calendar) => calendar,
        Err(error) => {
            debug!(%error, "A calendar cannot be read");
            return Vec::new();
        }
    };
    // Single days of a repeated event can be moved or called off, which other entries with the same name say.
    let moved: BTreeSet<(String, i64)> = calendar
        .events()
        .filter_map(|event| {
            let day = event.get_recurrence_id()?;
            Some((event.get_uid()?.to_owned(), Moment::new(day, home).seconds()))
        })
        .collect();
    let mut found = Vec::new();
    for event in calendar.events() {
        let Some(start) = event.get_start().map(|start| Moment::new(start, home)) else {
            continue;
        };
        if event.get_status() == Some(EventStatus::Cancelled) {
            continue;
        }
        let uid = event.get_uid().unwrap_or_default();
        let is_moved_day = event.get_recurrence_id().is_some();
        let length = length(event, start, home);
        for begin in starts(event, start, length, range, home) {
            let was_moved = !is_moved_day && moved.contains(&(uid.to_owned(), begin));
            if was_moved || !range.overlaps(begin, begin + length) {
                continue;
            }
            found.push(CalendarEvent {
                start: begin,
                end: begin + length,
                is_all_day: start.is_all_day,
                title: event.get_summary().unwrap_or("Event").to_owned(),
                location: event.get_location().unwrap_or_default().to_owned(),
                id: if is_own { uid.to_owned() } else { String::new() },
            });
        }
    }
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    const HOME: Tz = Tz::America__New_York;
    const HOUR: i64 = 3600;
    const DAY: i64 = 24 * HOUR;

    fn seconds(text: &str) -> i64 {
        text.parse::<jiff::Timestamp>().expect("the time is valid").as_second()
    }

    fn january() -> Range {
        Range {
            from: seconds("2027-01-01T00:00:00Z"),
            until: seconds("2027-02-01T00:00:00Z"),
        }
    }

    fn found(events: &str) -> Vec<CalendarEvent> {
        let text = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{events}END:VCALENDAR\r\n").replace('\n', "\r\n");
        events_in(&text.replace("\r\r", "\r"), january(), HOME, true)
    }

    fn event(lines: &str) -> String {
        format!("BEGIN:VEVENT\nUID:one\nSUMMARY:Dentist\n{lines}END:VEVENT\n")
    }

    fn starts(lines: &str) -> Vec<String> {
        let found = found(&event(lines));
        let time = |event: &CalendarEvent| jiff::Timestamp::from_second(event.start).expect("the time is valid");
        found.iter().map(|event| time(event).to_string()).collect()
    }

    #[test]
    fn times_follow_their_zone() {
        assert_eq!(starts("DTSTART:20270105T090000Z\n"), ["2027-01-05T09:00:00Z"]);
        assert_eq!(starts("DTSTART:20270105T090000\n"), ["2027-01-05T14:00:00Z"]);
        let zone = "DTSTART;TZID=/freeassociation.sourceforge.net/Europe/Berlin:20270105T090000\n";
        assert_eq!(starts(zone), ["2027-01-05T08:00:00Z"]);
        assert_eq!(
            starts("DTSTART;TZID=My Zone:20270105T090000\n"),
            ["2027-01-05T14:00:00Z"]
        );
    }

    #[test]
    fn events_have_a_length() {
        let with_end = &found(&event(
            "DTSTART:20270105T090000Z\nDTEND:20270105T103000Z\nLOCATION:Main Street\n",
        ))[0];
        assert_eq!(with_end.end - with_end.start, HOUR + HOUR / 2);
        assert_eq!(
            (with_end.title.as_str(), with_end.location.as_str()),
            ("Dentist", "Main Street")
        );
        let with_duration = &found(&event("DTSTART:20270105T090000Z\nDURATION:PT2H\n"))[0];
        assert_eq!(with_duration.end - with_duration.start, 2 * HOUR);
        let whole_day = &found(&event("DTSTART;VALUE=DATE:20270105\n"))[0];
        assert!(whole_day.is_all_day);
        assert_eq!(whole_day.start, seconds("2027-01-05T00:00:00Z"));
        assert_eq!(whole_day.end - whole_day.start, DAY);
    }

    #[test]
    fn events_around_the_range_are_left_out() {
        assert!(starts("DTSTART:20261231T090000Z\nDTEND:20261231T100000Z\n").is_empty());
        assert!(starts("DTSTART:20270201T000000Z\n").is_empty());
        // This one goes on into the range.
        assert_eq!(starts("DTSTART:20261231T090000Z\nDTEND:20270102T100000Z\n").len(), 1);
    }

    #[test]
    fn events_repeat_at_the_same_time_of_day() {
        let weekly = "DTSTART;TZID=Europe/Berlin:20261006T090000\nRRULE:FREQ=WEEKLY;BYDAY=TU;UNTIL=20270112\n\
            EXDATE;TZID=Europe/Berlin:20270105T090000\n";
        assert_eq!(starts(weekly), ["2027-01-12T08:00:00Z"]);
        let daily = "DTSTART;VALUE=DATE:20200101\nRRULE:FREQ=YEARLY\n";
        assert_eq!(starts(daily), ["2027-01-01T00:00:00Z"]);
    }

    #[test]
    fn a_moved_day_replaces_the_usual_one() {
        let usual = event("DTSTART:20270104T090000Z\nRRULE:FREQ=DAILY;COUNT=3\n");
        let moved = event("RECURRENCE-ID:20270105T090000Z\nDTSTART:20270105T150000Z\n");
        let found = found(&format!("{usual}{moved}"));
        let hours: Vec<i64> = found.iter().map(|event| event.start % DAY / HOUR).collect();
        assert_eq!(hours, [9, 15, 9]);
    }

    #[test]
    fn strange_rules_end_in_time() {
        const PATIENCE: Duration = Duration::from_secs(5);
        let begin = Instant::now();
        let never = "DTSTART:19700101T090000Z\nRRULE:FREQ=DAILY;BYMONTH=2;BYMONTHDAY=30\n";
        assert!(starts(never).is_empty());
        let often = "DTSTART:20270105T090000Z\nRRULE:FREQ=SECONDLY\n";
        assert_eq!(starts(often).len(), 1);
        let old = "DTSTART:19700101T090000Z\nRRULE:FREQ=DAILY;BYHOUR=1,2,3,4,5,6,7,8,9,10\n";
        assert!(starts(old).len() <= usize::from(MAX_REPEATS));
        assert!(begin.elapsed() < PATIENCE);
        assert_eq!(starts("DTSTART:20270105T090000Z\nRRULE:FREQ=SOMETIMES\n").len(), 1);
    }

    #[test]
    fn called_off_events_and_broken_text_are_left_out() {
        assert!(starts("DTSTART:20270105T090000Z\nSTATUS:CANCELLED\n").is_empty());
        assert!(events_in("nonsense", january(), HOME, true).is_empty());
    }
}
