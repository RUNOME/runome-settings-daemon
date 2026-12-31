//! Keeps how long the screen was used on each day.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use jiff::{ToSpan, ZonedDateTime, civil::Date};
use serde::{Deserialize, Serialize};

const FILE: &str = "runome/screen-time.toml";
/// Older days are forgotten.
const KEPT_WEEKS: i64 = 8;
pub const DAYS_PER_WEEK: usize = 7;
/// A new day starts after the night, so that a late evening belongs to the day before.
const DAY_START_HOUR: i64 = 3;

/// The seconds of use for each day.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScreenTime {
    days: BTreeMap<Date, u32>,
}

/// What the file holds.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Contents {
    days: BTreeMap<String, u32>,
}

/// Returns the file in the folder for the data of the user.
pub fn screen_time_file(data_folder: &Path) -> PathBuf {
    data_folder.join(FILE)
}

/// Returns the day that a moment belongs to.
pub fn day_of(now: &ZonedDateTime) -> Date {
    now.saturating_sub(DAY_START_HOUR.hours()).date()
}

/// Returns the Sunday of the week that a day belongs to, like in the calendar of the desktop.
pub fn week_start(day: Date) -> Date {
    let since_sunday = i64::from(day.weekday().to_sunday_zero_offset());
    day.saturating_sub(since_sunday.days())
}

impl ScreenTime {
    /// Reads the file, or returns nothing used when there is none yet.
    pub fn load(file: &Path) -> io::Result<Self> {
        let text = match fs::read_to_string(file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            text => text?,
        };
        let contents: Contents = toml::from_str(&text).map_err(io::Error::other)?;
        let days = contents.days.into_iter();
        let days = days.filter_map(|(day, seconds)| Some((day.parse().ok()?, seconds)));
        Ok(Self { days: days.collect() })
    }

    /// Replaces the file in one step, so a crash never leaves half of it.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        let days = self.days.iter().map(|(day, seconds)| (day.to_string(), *seconds));
        let contents = Contents { days: days.collect() };
        let text = toml::to_string(&contents).map_err(io::Error::other)?;
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let new_file = file.with_extension("toml.new");
        fs::write(&new_file, text)?;
        fs::rename(new_file, file)
    }

    /// Adds some use to a day and forgets the days that are too old.
    pub fn add(&mut self, day: Date, seconds: u32) {
        let used = self.days.entry(day).or_default();
        *used = used.saturating_add(seconds);
        let oldest = week_start(day).saturating_sub(KEPT_WEEKS.weeks());
        self.days.retain(|day, _| *day >= oldest);
    }

    pub fn seconds_on(&self, day: Date) -> u32 {
        self.days.get(&day).copied().unwrap_or_default()
    }

    /// Returns the seconds of seven days from the first one on.
    pub fn week(&self, first: Date) -> [u32; DAYS_PER_WEEK] {
        std::array::from_fn(|number| self.seconds_on(first.saturating_add((number as i64).days())))
    }

    /// Returns the usual seconds on the weekday of a day, and in a whole week, from all weeks up to that day.
    pub fn averages(&self, day: Date) -> (u32, u32) {
        let last = week_start(day);
        let mut weeks = Vec::new();
        let mut first = week_start(self.first_day().unwrap_or(day)).min(last);
        while first <= last {
            weeks.push(self.week(first));
            first = first.saturating_add(1.week());
        }
        let count = u32::try_from(weeks.len()).unwrap_or(u32::MAX).max(1);
        let place = day.weekday().to_sunday_zero_offset().unsigned_abs() as usize;
        let on_day: u32 = weeks.iter().map(|week| week[place]).sum();
        let whole: u32 = weeks.iter().flatten().sum();
        (on_day / count, whole / count)
    }

    /// Returns the first day with some use.
    pub fn first_day(&self) -> Option<Date> {
        self.days.keys().next().copied()
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    #[test]
    fn weeks_start_on_sunday() {
        assert_eq!(week_start(date(2026, 12, 30)), date(2026, 12, 27));
        assert_eq!(week_start(date(2026, 12, 27)), date(2026, 12, 27));
        assert_eq!(week_start(date(2027, 1, 2)), date(2026, 12, 27));
    }

    #[test]
    fn a_late_evening_belongs_to_the_day_before() {
        let at = |hour| {
            date(2026, 12, 30)
                .at(hour, 0, 0, 0)
                .in_tz("UTC")
                .expect("the time exists")
        };
        assert_eq!(day_of(&at(2)), date(2026, 12, 29));
        assert_eq!(day_of(&at(3)), date(2026, 12, 30));
    }

    #[test]
    fn averages_count_every_week_since_the_first() {
        let mut time = ScreenTime::default();
        time.add(date(2026, 12, 16), 100);
        time.add(date(2026, 12, 30), 50);
        time.add(date(2026, 12, 31), 150);
        assert_eq!(time.averages(date(2026, 12, 30)), (50, 100));
        assert_eq!(ScreenTime::default().averages(date(2026, 12, 30)), (0, 0));
    }

    #[test]
    fn use_adds_up_and_old_days_are_forgotten() {
        let mut time = ScreenTime::default();
        time.add(date(2026, 10, 1), 5);
        time.add(date(2026, 12, 28), 60);
        time.add(date(2026, 12, 30), 100);
        time.add(date(2026, 12, 30), 20);
        assert_eq!(time.week(date(2026, 12, 27)), [0, 60, 0, 120, 0, 0, 0]);
        assert_eq!(time.first_day(), Some(date(2026, 12, 28)));
    }

    #[test]
    fn the_file_keeps_everything() {
        let folder = std::env::temp_dir().join(format!("runome-screen-time-{}", std::process::id()));
        let file = screen_time_file(&folder);
        let nothing = ScreenTime::load(&file).expect("a missing file means no use");
        assert_eq!(nothing, ScreenTime::default());
        let mut time = ScreenTime::default();
        time.add(date(2026, 12, 30), 42);
        time.save(&file).expect("the folder can be written");
        assert_eq!(ScreenTime::load(&file).expect("the file is whole"), time);
        fs::write(&file, "[days]\nnonsense = 3\n2026-12-30 = 7\n").expect("the folder can be written");
        let time = ScreenTime::load(&file).expect("the file is whole");
        assert_eq!(time.seconds_on(date(2026, 12, 30)), 7);
        fs::write(&file, "days = 3").expect("the folder can be written");
        assert!(ScreenTime::load(&file).is_err());
        fs::remove_dir_all(&folder).expect("the folder is there");
    }
}
