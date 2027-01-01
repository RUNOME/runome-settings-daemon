//! The settings of the desktop and the file they are kept in.

use std::{
    env, fs, io,
    ops::RangeInclusive,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{
    places::Place,
    screens::{self, ScreenSettings},
    shortcuts::{self, ChangedShortcut, OwnShortcut},
};

const DEFAULT_LOCK_MINUTES: u32 = 5;
const DEFAULT_SCREEN_LIMIT_MINUTES: u32 = 8 * 60;
const DEFAULT_TRASH_DAYS: u32 = 30;
/// The longest time something is kept before it is deleted, which is ten years.
const MAX_DAYS: u32 = 3650;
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
/// How many commands can have keys.
pub const MAX_OWN_SHORTCUTS: usize = 100;
pub const HOURS_PER_DAY: u8 = 24;

/// Writes a time the way people say it, such as `1 hour 30 minutes`.
pub fn length_text(minutes: u32) -> String {
    const MINUTES_PER_HOUR: u32 = 60;
    let count = |number: u32, unit: &str| match number {
        0 => None,
        1 => Some(format!("1 {unit}")),
        _ => Some(format!("{number} {unit}s")),
    };
    let parts = [
        count(minutes / MINUTES_PER_HOUR, "hour"),
        count(minutes % MINUTES_PER_HOUR, "minute"),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
}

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

/// The time a key is held before it repeats, and the time between two repeats.
pub const KEY_DELAY_RANGE_MS: RangeInclusive<u32> = 100..=2000;
pub const KEY_INTERVAL_RANGE_MS: RangeInclusive<u32> = 10..=250;
const DEFAULT_KEY_DELAY_MS: u32 = 500;
const DEFAULT_KEY_INTERVAL_MS: u32 = 33;

/// The color that marks what is selected or switched on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccentColor {
    #[default]
    Rust,
    Orange,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
    Pink,
    Red,
    Slate,
}

impl AccentColor {
    pub const ALL: [Self; 10] = [
        Self::Rust,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Teal,
        Self::Blue,
        Self::Purple,
        Self::Pink,
        Self::Red,
        Self::Slate,
    ];

    /// Returns red, green and blue.
    pub fn channels(self) -> [u8; 3] {
        match self {
            Self::Rust => [0xc4, 0x54, 0x1a],
            Self::Orange => [0xed, 0x5b, 0x00],
            Self::Yellow => [0xc8, 0x88, 0x00],
            Self::Green => [0x3a, 0x94, 0x4a],
            Self::Teal => [0x21, 0x90, 0xa4],
            Self::Blue => [0x35, 0x84, 0xe4],
            Self::Purple => [0x91, 0x41, 0xac],
            Self::Pink => [0xd5, 0x61, 0x99],
            Self::Red => [0xe6, 0x2d, 0x42],
            Self::Slate => [0x6f, 0x83, 0x96],
        }
    }
}

/// How often the user is reminded to move, and for how long.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MoveSchedule {
    Often,
    #[default]
    Usual,
    Seldom,
}

impl MoveSchedule {
    pub const ALL: [Self; 3] = [Self::Often, Self::Usual, Self::Seldom];

    /// Returns the minutes of work before a break and the minutes of the break.
    pub fn minutes(self) -> (u32, u32) {
        match self {
            Self::Often => (20, 2),
            Self::Usual => (30, 5),
            Self::Seldom => (60, 10),
        }
    }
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
    pub accent: AccentColor,
    /// Minutes without input until the screen locks, or 0 for never.
    pub lock_after_minutes: u32,
    /// Minutes without input until the computer sleeps, or 0 for never.
    pub suspend_after_minutes: u32,
    /// The same while the computer runs on its battery.
    pub suspend_on_battery_minutes: u32,
    /// Whether the top bar shows the charge as a number.
    pub has_battery_percentage: bool,
    /// A picture file, or nothing for the background that comes with the desktop.
    pub wallpaper: String,
    /// Whether a color is used in place of the standard background, where a picture wins over both.
    pub has_plain_background: bool,
    /// Whether notifications stay in the list without appearing on the screen.
    pub is_do_not_disturb: bool,
    /// The size of everything on the screen in percent, or 0 for what fits the screen.
    pub scale_percent: u32,
    /// The speed of the pointer with a mouse, from -100 to 100.
    pub pointer_speed: i32,
    /// Whether the pointer goes further when the mouse moves faster.
    pub has_mouse_acceleration: bool,
    /// Whether content follows the wheel of a mouse.
    pub has_mouse_natural_scrolling: bool,
    /// Whether the right button is the main one.
    pub is_left_handed: bool,
    pub is_touchpad_on: bool,
    /// Whether the touchpad rests while a mouse is connected.
    pub is_touchpad_off_with_mouse: bool,
    pub is_touchpad_off_while_typing: bool,
    /// The speed of the pointer with a touchpad, from -100 to 100.
    pub touchpad_speed: i32,
    /// Whether content follows the fingers on a touchpad.
    pub has_natural_scrolling: bool,
    /// Whether one finger at the edge of a touchpad scrolls instead of two anywhere.
    pub has_edge_scrolling: bool,
    /// Whether two fingers that move sideways turn the pages in the overview, where three always do.
    pub has_two_finger_pages: bool,
    pub has_tap_to_click: bool,
    /// Whether the lower right corner of a touchpad is the right button, instead of a press with two fingers.
    pub has_corner_click: bool,
    pub has_key_repeat: bool,
    pub key_repeat_delay_ms: u32,
    pub key_repeat_interval_ms: u32,
    /// A layout such as `de` or `us(intl)`, or nothing for the one of the computer.
    pub keyboard_layout: String,
    /// The layouts that a shortcut goes through, which is empty while there is only one.
    pub keyboard_layouts: Vec<String>,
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
    /// Whether the search of the overview also asks applications for results.
    pub has_app_search: bool,
    /// Folders in which files are looked for, where none means the home folder.
    pub search_folders: Vec<String>,
    /// Whether the overview opens when the pointer touches the top left corner.
    pub has_hot_corner: bool,
    /// Whether windows fill a part of the screen when they are dragged to its edge.
    pub has_active_edges: bool,
    /// Whether several windows stand side by side on their own.
    pub tiles_windows: bool,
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
    /// Whether the time at the screen is counted for each day.
    pub counts_screen_time: bool,
    /// Whether the user is told when the screen was used for long enough today.
    pub has_screen_limit: bool,
    pub screen_limit_minutes: u32,
    /// Whether the screen loses its colors after the limit.
    pub is_gray_after_limit: bool,
    /// Whether the user is reminded to look away from the screen.
    pub has_eye_breaks: bool,
    /// Whether the user is reminded to move.
    pub has_move_breaks: bool,
    pub move_schedule: MoveSchedule,
    /// Whether a sound tells when a break ends.
    pub has_break_sounds: bool,
    /// The language of programs, such as `de_DE.UTF-8`, or nothing for the one of the computer.
    pub language: String,
    /// The language whose dates and numbers are used, or nothing for the one above.
    pub formats: String,
    /// Whether programs may list the files that were used last.
    pub remembers_files: bool,
    /// Days until a used file is forgotten, or 0 for never.
    pub history_days: u32,
    /// Whether files in the trash are deleted after a while.
    pub empties_trash: bool,
    /// Days until a file in the trash is deleted.
    pub trash_days: u32,
    /// Whether all screens show the same.
    pub is_mirroring: bool,
    /// Whether the screen stays as it is when the computer is turned.
    pub is_rotation_locked: bool,
    pub temperature_scale: TemperatureScale,
    /// Cities whose time is in the menu of the clock, which come late because the file format wants tables there.
    pub clock_places: Vec<Place>,
    /// Cities whose weather is in the menu of the clock.
    pub weather_places: Vec<Place>,
    /// Applications in the order of their search results, which come late because the file format wants tables there.
    pub search_apps: Vec<SearchApp>,
    /// Shortcuts with other keys than usual, which come late because the file format wants tables there.
    pub changed_shortcuts: Vec<ChangedShortcut>,
    pub own_shortcuts: Vec<OwnShortcut>,
    /// Groups of applications in the grid, which come late because the file format wants tables there.
    pub app_folders: Vec<AppFolder>,
    /// Choices for single screens, which come last because the file format wants tables there.
    pub screens: Vec<ScreenSettings>,
}

/// How temperatures are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemperatureScale {
    /// The way it is usual in the country of the user.
    #[default]
    Automatic,
    Celsius,
    Fahrenheit,
}

impl TemperatureScale {
    pub const ALL: [Self; 3] = [Self::Automatic, Self::Celsius, Self::Fahrenheit];

    pub fn name(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic",
            Self::Celsius => "Celsius",
            Self::Fahrenheit => "Fahrenheit",
        }
    }

    /// Decides with a locale such as `en_US.UTF-8`.
    pub fn is_fahrenheit(self, locale: &str) -> bool {
        const COUNTRIES: [&str; 8] = ["US", "BS", "BZ", "FM", "KY", "LR", "MH", "PW"];
        let country = || {
            let name = locale.split(['.', '@']).next()?;
            name.split_once('_').map(|(_, country)| country)
        };
        match self {
            Self::Automatic => country().is_some_and(|country| COUNTRIES.contains(&country)),
            Self::Celsius => false,
            Self::Fahrenheit => true,
        }
    }
}

/// What the user decided about the search results of an application.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchApp {
    /// The name of its desktop entry.
    pub app: String,
    pub is_on: bool,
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
            accent: AccentColor::default(),
            lock_after_minutes: DEFAULT_LOCK_MINUTES,
            suspend_after_minutes: 0,
            suspend_on_battery_minutes: 0,
            has_battery_percentage: false,
            wallpaper: String::new(),
            has_plain_background: false,
            is_do_not_disturb: false,
            scale_percent: 0,
            pointer_speed: 0,
            has_mouse_acceleration: true,
            has_mouse_natural_scrolling: false,
            is_left_handed: false,
            is_touchpad_on: true,
            is_touchpad_off_with_mouse: false,
            is_touchpad_off_while_typing: true,
            touchpad_speed: 0,
            has_natural_scrolling: true,
            has_edge_scrolling: false,
            has_two_finger_pages: true,
            has_tap_to_click: true,
            has_corner_click: false,
            has_key_repeat: true,
            key_repeat_delay_ms: DEFAULT_KEY_DELAY_MS,
            key_repeat_interval_ms: DEFAULT_KEY_INTERVAL_MS,
            keyboard_layout: String::new(),
            keyboard_layouts: Vec::new(),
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
            has_app_search: true,
            search_folders: Vec::new(),
            has_hot_corner: true,
            has_active_edges: true,
            tiles_windows: true,
            has_reduced_motion: false,
            is_clock_24h: false,
            has_clock_weekday: false,
            has_clock_seconds: false,
            has_night_light: false,
            night_light_kelvin: DEFAULT_WARMTH_KELVIN,
            night_light_start_hour: DEFAULT_NIGHT_START_HOUR,
            night_light_end_hour: DEFAULT_NIGHT_END_HOUR,
            counts_screen_time: true,
            has_screen_limit: false,
            screen_limit_minutes: DEFAULT_SCREEN_LIMIT_MINUTES,
            is_gray_after_limit: false,
            has_eye_breaks: false,
            has_move_breaks: false,
            move_schedule: MoveSchedule::default(),
            has_break_sounds: true,
            app_folders: Vec::new(),
            language: String::new(),
            formats: String::new(),
            remembers_files: true,
            history_days: 0,
            empties_trash: false,
            trash_days: DEFAULT_TRASH_DAYS,
            is_mirroring: false,
            is_rotation_locked: false,
            temperature_scale: TemperatureScale::default(),
            clock_places: Vec::new(),
            weather_places: Vec::new(),
            search_apps: Vec::new(),
            changed_shortcuts: Vec::new(),
            own_shortcuts: Vec::new(),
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

/// What is behind the windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background<'a> {
    /// The drawing that comes with the desktop.
    Standard,
    /// Only a color.
    Plain,
    Picture(&'a Path),
}

/// Returns whether a language can be told to programs, where no text means no choice.
fn is_locale(name: &str) -> bool {
    let is_plain = |letter: char| letter.is_ascii_alphanumeric() || "_.@-".contains(letter);
    name.chars().all(is_plain)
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
    /// Returns every keyboard layout to choose from, with the one in use.
    pub fn layouts(&self) -> Vec<String> {
        let mut layouts = self.keyboard_layouts.clone();
        if !layouts.contains(&self.keyboard_layout) {
            layouts.insert(0, self.keyboard_layout.clone());
        }
        layouts
    }

    /// Adds a keyboard layout to the ones to choose from.
    pub fn add_layout(&mut self, layout: &str) {
        let mut layouts = self.layouts();
        if !layouts.iter().any(|known| known == layout) {
            layouts.push(layout.to_owned());
            self.keyboard_layouts = layouts;
        }
    }

    /// Takes a keyboard layout away, unless it is the last one.
    pub fn remove_layout(&mut self, layout: &str) {
        let mut layouts = self.layouts();
        layouts.retain(|known| known != layout);
        let Some(first) = layouts.first() else {
            return;
        };
        if self.keyboard_layout == layout {
            self.keyboard_layout.clone_from(first);
        }
        self.keyboard_layouts = if layouts.len() > 1 { layouts } else { Vec::new() };
    }

    /// Returns how long nobody uses the computer before the screen locks, or nothing for never.
    pub fn lock_after(&self) -> Option<Duration> {
        minutes(self.lock_after_minutes)
    }

    /// Returns how long nobody uses the computer before it sleeps, or nothing for never.
    pub fn suspend_after(&self, is_on_battery: bool) -> Option<Duration> {
        minutes(if is_on_battery {
            self.suspend_on_battery_minutes
        } else {
            self.suspend_after_minutes
        })
    }

    pub fn background(&self) -> Background<'_> {
        if !self.wallpaper.is_empty() {
            Background::Picture(Path::new(&self.wallpaper))
        } else if self.has_plain_background {
            Background::Plain
        } else {
            Background::Standard
        }
    }

    pub fn set_background(&mut self, background: Background) {
        self.has_plain_background = background == Background::Plain;
        self.wallpaper = match background {
            Background::Picture(file) => file.to_string_lossy().into_owned(),
            Background::Standard | Background::Plain => String::new(),
        };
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
        let is_speed = |speed| (-MAX_POINTER_SPEED..=MAX_POINTER_SPEED).contains(&speed);
        let longest_minutes = self
            .lock_after_minutes
            .max(self.suspend_after_minutes)
            .max(self.suspend_on_battery_minutes);
        if longest_minutes > MAX_MINUTES {
            Err(format!("a time must be from 0 to {MAX_MINUTES} minutes"))
        } else if !(1..=MAX_MINUTES).contains(&self.screen_limit_minutes) {
            Err(format!("the screen time limit must be from 1 to {MAX_MINUTES} minutes"))
        } else if !self.wallpaper.is_empty() && !self.wallpaper.starts_with('/') {
            Err("the wallpaper needs a full path".to_owned())
        } else if self.scale_percent != 0 && !is_scale(self.scale_percent) {
            Err(format!(
                "the scale must be 0 or from {MIN_SCALE_PERCENT} to {MAX_SCALE_PERCENT}"
            ))
        } else if !is_speed(self.pointer_speed) || !is_speed(self.touchpad_speed) {
            Err(format!(
                "the pointer speed must be from -{MAX_POINTER_SPEED} to {MAX_POINTER_SPEED}"
            ))
        } else if !KEY_DELAY_RANGE_MS.contains(&self.key_repeat_delay_ms)
            || !KEY_INTERVAL_RANGE_MS.contains(&self.key_repeat_interval_ms)
        {
            Err(format!(
                "keys must repeat after {KEY_DELAY_RANGE_MS:?} and every {KEY_INTERVAL_RANGE_MS:?} milliseconds"
            ))
        } else if self.layouts().iter().any(|layout| layout_parts(layout).is_none()) {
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
        } else if !is_locale(&self.language) || !is_locale(&self.formats) {
            Err("a language must look like de_DE.UTF-8".to_owned())
        } else if self.history_days > MAX_DAYS || !(1..=MAX_DAYS).contains(&self.trash_days) {
            Err(format!("files must be kept from 1 to {MAX_DAYS} days"))
        } else if self.input_method.contains('/') {
            Err("the input method must be the name of a desktop entry, not a path".to_owned())
        } else {
            shortcuts::check(self)?;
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

/// Returns whether programs may remember the files that the user opened.
pub fn may_remember_files() -> bool {
    let settings = settings_file().and_then(|file| Settings::load(&file));
    settings.is_ok_and(|settings| settings.remembers_files)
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
    fn keyboard_layouts_come_and_go_with_one_always_left() {
        let mut settings = Settings::default();
        assert_eq!(settings.layouts(), [""]);
        settings.add_layout("de");
        settings.add_layout("us(intl)");
        settings.add_layout("de");
        assert_eq!(settings.layouts(), ["", "de", "us(intl)"]);
        settings.keyboard_layout = "de".to_owned();
        assert_eq!(settings.layouts(), ["", "de", "us(intl)"], "the order stays");
        settings.remove_layout("de");
        assert_eq!(settings.keyboard_layout, "", "the first one replaces the one in use");
        settings.remove_layout("us(intl)");
        assert!(settings.keyboard_layouts.is_empty());
        settings.remove_layout("");
        assert_eq!(settings.layouts(), [""]);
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
    fn a_background_is_kept_as_it_was_chosen() {
        let mut settings = Settings::default();
        assert_eq!(settings.background(), Background::Standard);
        for background in [
            Background::Picture(Path::new("/a.png")),
            Background::Plain,
            Background::Standard,
        ] {
            settings.set_background(background);
            assert_eq!(settings.background(), background);
        }
    }

    #[test]
    fn values_that_would_harm_programs_are_refused() {
        let settings = Settings::default();
        assert!(settings.with_changes("language = \"de_DE.UTF-8\"").is_ok());
        assert!(settings.with_changes("language = \"a b\"").is_err());
        assert!(settings.with_changes("formats = \"x=y\"").is_err());
        assert!(settings.with_changes("trash_days = 0").is_err());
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
            "screen_limit_minutes = 0",
            "scale_percent = 20",
            "pointer_speed = 101",
            "touchpad_speed = -101",
            "key_repeat_interval_ms = 0",
            "accent = \"beige\"",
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
