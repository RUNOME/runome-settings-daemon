//! The settings of the desktop and the file they are kept in.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::screens::{self, ScreenSettings};

const DEFAULT_LOCK_MINUTES: u32 = 5;
/// The longest time a user can choose, which is one day.
const MAX_MINUTES: u32 = 24 * 60;
/// The slowest and the fastest pointer.
pub const MAX_POINTER_SPEED: i32 = 100;
pub const MIN_SCALE_PERCENT: u32 = 100;
pub const MAX_SCALE_PERCENT: u32 = 300;

/// The smallest and the largest icons in the dock.
pub const MIN_DOCK_ICON_SIZE: u32 = 24;
pub const MAX_DOCK_ICON_SIZE: u32 = 64;
const DEFAULT_DOCK_ICON_SIZE: u32 = 48;

/// The warmest and the coldest color of the screen at night.
pub const MIN_WARMTH_KELVIN: u32 = 1700;
pub const MAX_WARMTH_KELVIN: u32 = 4700;
const DEFAULT_WARMTH_KELVIN: u32 = 2700;
const DEFAULT_NIGHT_START_HOUR: u8 = 20;
const DEFAULT_NIGHT_END_HOUR: u8 = 6;
pub const HOURS_PER_DAY: u8 = 24;

/// Writes a full hour the way the clock does.
pub fn hour_text(hour: u8, is_24h: bool) -> String {
    const NOON: u8 = 12;
    if is_24h {
        return format!("{hour}:00");
    }
    let half = if hour < NOON { "AM" } else { "PM" };
    let shown = if hour.is_multiple_of(NOON) { NOON } else { hour % NOON };
    format!("{shown}:00 {half}")
}

/// Where the bar with the applications is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DockPlace {
    #[default]
    Left,
    Right,
    Bottom,
    /// Only the overview shows it.
    OverviewOnly,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub is_dark: bool,
    /// Minutes without input until the screen locks, or 0 for never.
    pub lock_after_minutes: u32,
    /// Minutes without input until the computer sleeps, or 0 for never.
    pub suspend_after_minutes: u32,
    /// A picture file, or nothing for the plain background.
    pub wallpaper: String,
    /// Whether notifications stay in the list without appearing on the screen.
    pub is_do_not_disturb: bool,
    /// The size of everything on the screen in percent, or 0 for what fits the screen.
    pub scale_percent: u32,
    /// The pointer speed from -100 to 100.
    pub pointer_speed: i32,
    /// Whether content follows the fingers on a touchpad.
    pub has_natural_scrolling: bool,
    pub has_tap_to_click: bool,
    /// A layout such as `de` or `us(intl)`, or nothing for the one of the computer.
    pub keyboard_layout: String,
    /// The name of the desktop entry of the input method, or nothing for none.
    pub input_method: String,
    /// Whether the keyboard on the screen appears for every text, and not only after a touch.
    pub has_screen_keyboard: bool,
    pub dock_place: DockPlace,
    /// The width of the icons in the dock.
    pub dock_icon_size: u32,
    /// Whether the dock fills its side of the screen.
    pub is_dock_full_length: bool,
    /// Whether the dock leaves the screen when a window needs the space.
    pub is_dock_auto_hidden: bool,
    /// Whether every screen has a dock, and not only the main one.
    pub is_dock_on_all_screens: bool,
    /// Whether the user changed which applications are always in the dock.
    pub has_own_pins: bool,
    /// The names of their desktop entries once the user changed them.
    pub pinned_apps: Vec<String>,
    /// The desktop entries of applications whose notifications are not shown.
    pub quiet_apps: Vec<String>,
    /// Whether the overview opens when the pointer touches the top left corner.
    pub has_hot_corner: bool,
    /// Whether windows fill a part of the screen when they are dragged to its edge.
    pub has_active_edges: bool,
    /// Whether things change at once instead of moving.
    pub has_reduced_motion: bool,
    pub is_clock_24h: bool,
    pub has_clock_weekday: bool,
    pub has_clock_seconds: bool,
    /// Whether the screen gets warmer colors in the evening.
    pub has_night_light: bool,
    pub night_light_kelvin: u32,
    pub night_light_start_hour: u8,
    pub night_light_end_hour: u8,
    /// Groups of applications in the grid, which come late because the file format wants tables there.
    pub app_folders: Vec<AppFolder>,
    /// Choices for single screens, which come last because the file format wants tables there.
    pub screens: Vec<ScreenSettings>,
}

/// Applications that share one place in the grid.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppFolder {
    pub name: String,
    /// The names of their desktop entries.
    pub apps: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            is_dark: true,
            lock_after_minutes: DEFAULT_LOCK_MINUTES,
            suspend_after_minutes: 0,
            wallpaper: String::new(),
            is_do_not_disturb: false,
            scale_percent: 0,
            pointer_speed: 0,
            has_natural_scrolling: true,
            has_tap_to_click: true,
            keyboard_layout: String::new(),
            input_method: String::new(),
            has_screen_keyboard: false,
            dock_place: DockPlace::default(),
            dock_icon_size: DEFAULT_DOCK_ICON_SIZE,
            is_dock_full_length: true,
            is_dock_auto_hidden: false,
            is_dock_on_all_screens: true,
            has_own_pins: false,
            pinned_apps: Vec::new(),
            quiet_apps: Vec::new(),
            has_hot_corner: true,
            has_active_edges: true,
            has_reduced_motion: false,
            is_clock_24h: false,
            has_clock_weekday: false,
            has_clock_seconds: false,
            has_night_light: false,
            night_light_kelvin: DEFAULT_WARMTH_KELVIN,
            night_light_start_hour: DEFAULT_NIGHT_START_HOUR,
            night_light_end_hour: DEFAULT_NIGHT_END_HOUR,
            app_folders: Vec::new(),
            screens: Vec::new(),
        }
    }
}

fn minutes(count: u32) -> Option<Duration> {
    (count > 0).then(|| Duration::from_mins(u64::from(count)))
}

/// Turns a scale in percent into a factor, where 0 stands for no choice.
pub(crate) fn scale_of(percent: u32) -> Option<f64> {
    const WHOLE_PERCENT: f64 = 100.0;
    (percent > 0).then(|| f64::from(percent) / WHOLE_PERCENT)
}

/// Splits a layout such as `us(intl)` into its name and variant.
pub fn layout_parts(layout: &str) -> Option<(&str, &str)> {
    let (name, variant) = match layout.split_once('(') {
        Some((name, rest)) => (name, rest.strip_suffix(')')?),
        None => (layout, ""),
    };
    let is_plain = |text: &str| {
        let mut letters = text.chars();
        letters.all(|letter| letter.is_ascii_alphanumeric() || "_-".contains(letter))
    };
    (is_plain(name) && is_plain(variant)).then_some((name, variant))
}

impl Settings {
    /// Returns how long nobody uses the computer before the screen locks, or nothing for never.
    pub fn lock_after(&self) -> Option<Duration> {
        minutes(self.lock_after_minutes)
    }

    /// Returns how long nobody uses the computer before it sleeps, or nothing for never.
    pub fn suspend_after(&self) -> Option<Duration> {
        minutes(self.suspend_after_minutes)
    }

    pub fn wallpaper_file(&self) -> Option<&Path> {
        (!self.wallpaper.is_empty()).then(|| Path::new(&self.wallpaper))
    }

    /// Returns the color of the screen at an hour, or nothing for the usual one.
    pub fn warmth_at(&self, hour: u8) -> Option<u32> {
        let (start, end) = (self.night_light_start_hour, self.night_light_end_hour);
        let is_night = if start <= end {
            (start..end).contains(&hour)
        } else {
            hour >= start || hour < end
        };
        (self.has_night_light && is_night).then_some(self.night_light_kelvin)
    }

    /// Returns the chosen size of everything on the screen, or nothing for what fits the screen.
    pub fn scale(&self) -> Option<f64> {
        scale_of(self.scale_percent)
    }

    /// Says which value cannot be used.
    fn check(&self) -> Result<(), String> {
        let is_scale = |percent| (MIN_SCALE_PERCENT..=MAX_SCALE_PERCENT).contains(&percent);
        if self.lock_after_minutes > MAX_MINUTES || self.suspend_after_minutes > MAX_MINUTES {
            Err(format!("a time must be from 0 to {MAX_MINUTES} minutes"))
        } else if !self.wallpaper.is_empty() && !self.wallpaper.starts_with('/') {
            Err("the wallpaper needs a full path".to_owned())
        } else if self.scale_percent != 0 && !is_scale(self.scale_percent) {
            Err(format!(
                "the scale must be 0 or from {MIN_SCALE_PERCENT} to {MAX_SCALE_PERCENT}"
            ))
        } else if !(-MAX_POINTER_SPEED..=MAX_POINTER_SPEED).contains(&self.pointer_speed) {
            Err(format!(
                "the pointer speed must be from -{MAX_POINTER_SPEED} to {MAX_POINTER_SPEED}"
            ))
        } else if layout_parts(&self.keyboard_layout).is_none() {
            Err("the keyboard layout must look like de or us(intl)".to_owned())
        } else if !(MIN_DOCK_ICON_SIZE..=MAX_DOCK_ICON_SIZE).contains(&self.dock_icon_size) {
            Err(format!(
                "the dock icons must be from {MIN_DOCK_ICON_SIZE} to {MAX_DOCK_ICON_SIZE}"
            ))
        } else if !(MIN_WARMTH_KELVIN..=MAX_WARMTH_KELVIN).contains(&self.night_light_kelvin) {
            Err(format!(
                "the night light must be from {MIN_WARMTH_KELVIN} to {MAX_WARMTH_KELVIN} kelvin"
            ))
        } else if self.night_light_start_hour.max(self.night_light_end_hour) >= HOURS_PER_DAY {
            Err("the night light must start and end at an hour from 0 to 23".to_owned())
        } else if self.input_method.contains('/') {
            Err("the input method must be the name of a desktop entry, not a path".to_owned())
        } else {
            screens::check(&self.screens)
        }
    }

    /// Reads settings, where missing lines have their defaults.
    pub fn from_text(text: &str) -> Result<Self, String> {
        let settings: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        settings.check().map(|()| settings)
    }

    pub fn to_text(&self) -> Result<String, String> {
        toml::to_string(self).map_err(|error| error.to_string())
    }

    /// Returns the lines that differ from older settings.
    pub fn changes_since(&self, before: &Self) -> Option<String> {
        let table = |settings: &Self| toml::Table::try_from(settings).ok();
        let (mut changed, before) = (table(self)?, table(before)?);
        changed.retain(|name, value| before.get(name) != Some(value));
        (!changed.is_empty()).then(|| changed.to_string())
    }

    /// Returns the settings with some lines replaced.
    pub fn with_changes(&self, lines: &str) -> Result<Self, String> {
        let changes: toml::Table = lines.parse().map_err(|error: toml::de::Error| error.to_string())?;
        let mut table = toml::Table::try_from(self).map_err(|error| error.to_string())?;
        if let Some(name) = changes.keys().find(|name| !table.contains_key(*name)) {
            return Err(format!("there is no setting called {name}"));
        }
        table.extend(changes);
        Self::from_text(&table.to_string())
    }
}

/// Returns the file for the settings of the user who runs this program.
pub fn settings_file() -> io::Result<PathBuf> {
    let own = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|folder| folder.is_absolute());
    let folder = own.or_else(|| env::home_dir().map(|home| home.join(".config")));
    folder
        .map(|folder| folder.join("runome/settings.toml"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the user has no home folder"))
}

impl Settings {
    /// Reads the file, or returns the defaults when there is none yet.
    pub fn load(file: &Path) -> io::Result<Self> {
        match fs::read_to_string(file) {
            Ok(text) => Self::from_text(&text).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    /// Replaces the file in one step, so a crash never leaves half of it.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        let text = self.to_text().map_err(io::Error::other)?;
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let new_file = file.with_extension("toml.new");
        fs::write(&new_file, text)?;
        fs::rename(new_file, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::{PictureMode, Side, Turn};

    /// A folder that is gone after the test.
    struct TestFolder(PathBuf);

    impl TestFolder {
        fn new(name: &str) -> Self {
            Self(env::temp_dir().join(format!("runome-settings-{name}-{}", std::process::id())))
        }

        fn file(&self) -> PathBuf {
            self.0.join("runome/settings.toml")
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!("The test folder stays: {error}");
            }
        }
    }

    #[test]
    fn settings_come_back_after_a_restart() {
        let folder = TestFolder::new("restart");
        assert_eq!(
            Settings::load(&folder.file()).expect("no file is fine"),
            Settings::default()
        );
        let changed = Settings {
            is_dark: false,
            lock_after_minutes: 0,
            wallpaper: "/home/ada/Pictures/\"Sea\".jpg".to_owned(),
            keyboard_layout: "us(intl)".to_owned(),
            input_method: "org.example.Input".to_owned(),
            screens: vec![ScreenSettings {
                name: "HDMI-A-1".to_owned(),
                side: Side::Above,
                turn: Turn::UpsideDown,
                mode: Some(PictureMode {
                    width_px: 1920,
                    height_px: 1080,
                    refresh_mhz: 59_940,
                }),
                ..ScreenSettings::default()
            }],
            ..Settings::default()
        };
        changed.save(&folder.file()).expect("the folder is writable");
        assert_eq!(Settings::load(&folder.file()).expect("the file is valid"), changed);
    }

    #[test]
    fn a_change_leaves_other_settings_alone() {
        let before = Settings::default();
        let mut after = before.clone();
        after.pointer_speed = -30;
        let lines = after.changes_since(&before).expect("one setting changed");
        assert_eq!(lines.trim(), "pointer_speed = -30");
        assert_eq!(after.changes_since(&after), None);
        // Another program changed something else in the meantime.
        let elsewhere = Settings {
            is_dark: false,
            ..before
        };
        let both = elsewhere.with_changes(&lines).expect("the change is valid");
        assert!(!both.is_dark && both.pointer_speed == -30);
        let mut with_screen = both.clone();
        screens::change_screen(&mut with_screen.screens, "DP-1", |screen| screen.is_off = true);
        let lines = with_screen.changes_since(&both).expect("a screen changed");
        assert_eq!(both.with_changes(&lines).expect("the change is valid"), with_screen);
    }

    #[test]
    fn changes_that_make_no_sense_are_refused() {
        let refused = [
            "no_such_setting = 1",
            "is_dark = 3",
            "lock_after_minutes = 100000",
            "scale_percent = 20",
            "pointer_speed = 101",
            "wallpaper = \"sea.jpg\"",
            "night_light_kelvin = 100",
            "night_light_end_hour = 24",
            "keyboard_layout = \"us;rm\"",
            "keyboard_layout = \"us(intl\"",
            "input_method = \"/tmp/evil\"",
            "screens = [{ name = \"\" }]",
            "screens = [{ name = \"DP-1\", side = \"inside\" }]",
        ];
        for lines in refused {
            assert!(Settings::default().with_changes(lines).is_err(), "{lines}");
        }
    }

    #[test]
    fn nights_go_past_midnight() {
        let mut settings = Settings {
            has_night_light: true,
            ..Settings::default()
        };
        let warm_hours = |settings: &Settings| {
            (0..HOURS_PER_DAY)
                .filter(|hour| settings.warmth_at(*hour).is_some())
                .count()
        };
        assert_eq!(warm_hours(&settings), 10);
        assert!(settings.warmth_at(23).is_some() && settings.warmth_at(6).is_none());
        settings.night_light_start_hour = 1;
        assert_eq!(warm_hours(&settings), 5);
        settings.has_night_light = false;
        assert_eq!(warm_hours(&settings), 0);
        assert_eq!(
            [0, 9, 12, 20].map(|hour| hour_text(hour, false)),
            ["12:00 AM", "9:00 AM", "12:00 PM", "8:00 PM"]
        );
        assert_eq!(hour_text(20, true), "20:00");
    }

    #[test]
    fn zero_minutes_means_never() {
        let settings = |lock_after_minutes| Settings {
            lock_after_minutes,
            ..Settings::default()
        };
        assert_eq!(settings(0).lock_after(), None);
        assert_eq!(settings(2).lock_after(), Some(Duration::from_mins(2)));
    }

    #[test]
    fn layouts_have_a_name_and_a_variant() {
        assert_eq!(layout_parts("de"), Some(("de", "")));
        assert_eq!(layout_parts("us(altgr-intl)"), Some(("us", "altgr-intl")));
        assert_eq!(layout_parts(""), Some(("", "")));
    }

    #[test]
    fn a_damaged_file_is_reported() {
        let folder = TestFolder::new("damaged");
        fs::create_dir_all(folder.0.join("runome")).expect("the folder is writable");
        fs::write(folder.file(), "is_dark = perhaps").expect("the folder is writable");
        assert!(Settings::load(&folder.file()).is_err());
        fs::write(folder.file(), "is_dark = false").expect("the folder is writable");
        let partial = Settings::load(&folder.file()).expect("missing lines get defaults");
        assert_eq!(partial.lock_after_minutes, DEFAULT_LOCK_MINUTES);
    }
}
