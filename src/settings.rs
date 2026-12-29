//! The settings of the desktop and the file they are kept in.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

const DEFAULT_LOCK_MINUTES: u32 = 5;
/// The longest time a user can choose, which is one day.
pub const MAX_LOCK_MINUTES: u32 = 24 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub is_dark: bool,
    /// Minutes without input until the screen locks, or 0 for never.
    pub lock_after_minutes: u32,
    /// A picture file, or nothing for the plain background.
    pub wallpaper: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            is_dark: true,
            lock_after_minutes: DEFAULT_LOCK_MINUTES,
            wallpaper: String::new(),
        }
    }
}

/// Returns the file for the settings of the user who runs this program.
pub fn settings_file() -> io::Result<PathBuf> {
    let own = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|folder| folder.is_absolute());
    let folder = own.or_else(|| env::home_dir().map(|home| home.join(".config")));
    folder
        .map(|folder| folder.join("rnome/settings.toml"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the user has no home folder"))
}

impl Settings {
    /// Reads the file, or returns the defaults when there is none yet.
    pub fn load(file: &Path) -> io::Result<Self> {
        match fs::read_to_string(file) {
            Ok(text) => toml::from_str(&text).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    /// Replaces the file in one step, so a crash never leaves half of it.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        let text = toml::to_string(self).map_err(io::Error::other)?;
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

    /// A folder that is gone after the test.
    struct TestFolder(PathBuf);

    impl TestFolder {
        fn new(name: &str) -> Self {
            Self(env::temp_dir().join(format!("rnome-settings-{name}-{}", std::process::id())))
        }

        fn file(&self) -> PathBuf {
            self.0.join("rnome/settings.toml")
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
        };
        changed.save(&folder.file()).expect("the folder is writable");
        assert_eq!(Settings::load(&folder.file()).expect("the file is valid"), changed);
    }

    #[test]
    fn a_damaged_file_is_reported() {
        let folder = TestFolder::new("damaged");
        fs::create_dir_all(folder.0.join("rnome")).expect("the folder is writable");
        fs::write(folder.file(), "is_dark = perhaps").expect("the folder is writable");
        assert!(Settings::load(&folder.file()).is_err());
        fs::write(folder.file(), "is_dark = false").expect("the folder is writable");
        let partial = Settings::load(&folder.file()).expect("missing lines get defaults");
        assert_eq!(partial.lock_after_minutes, DEFAULT_LOCK_MINUTES);
    }
}
