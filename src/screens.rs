//! What the user chose for each screen.

use serde::{Deserialize, Serialize};

use crate::settings::{MAX_SCALE_PERCENT, MIN_SCALE_PERCENT, scale_of};

/// Where a screen lies as seen from the main one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Side {
    Left,
    #[default]
    Right,
    Above,
    Below,
}

/// Which way the top of a screen points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Turn {
    #[default]
    None,
    Left,
    Right,
    UpsideDown,
}

/// A picture size with the number of pictures in 1000 seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PictureMode {
    pub width_px: i32,
    pub height_px: i32,
    pub refresh_mhz: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenSettings {
    /// The name of the connector, such as `HDMI-A-1`.
    pub name: String,
    pub is_main: bool,
    pub is_off: bool,
    pub side: Side,
    pub turn: Turn,
    /// Nothing for what the screen prefers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<PictureMode>,
    /// The size of everything on the screen in percent, or 0 for what fits it.
    pub scale_percent: u32,
    /// Whether the screen keeps its pace even for a game that draws at another one.
    pub has_fixed_refresh: bool,
}

impl ScreenSettings {
    /// Returns the chosen size of everything on the screen, or nothing for what fits it.
    pub fn scale(&self) -> Option<f64> {
        scale_of(self.scale_percent)
    }
}

/// Returns what was chosen for a screen, or the defaults.
pub fn screen_named(screens: &[ScreenSettings], name: &str) -> ScreenSettings {
    let known = screens.iter().find(|screen| screen.name == name);
    known.cloned().unwrap_or_else(|| ScreenSettings {
        name: name.to_owned(),
        ..ScreenSettings::default()
    })
}

/// Changes what is chosen for one screen and keeps only one main screen.
pub fn change_screen(screens: &mut Vec<ScreenSettings>, name: &str, change: impl FnOnce(&mut ScreenSettings)) {
    let mut changed = screen_named(screens, name);
    change(&mut changed);
    screens.retain(|screen| screen.name != name);
    if changed.is_main {
        screens.iter_mut().for_each(|screen| screen.is_main = false);
    }
    screens.push(changed);
    screens.sort_by(|one, other| one.name.cmp(&other.name));
}

/// Says what is wrong with the choices.
pub(crate) fn check(screens: &[ScreenSettings]) -> Result<(), String> {
    let is_repeated =
        |(index, screen): (usize, &ScreenSettings)| screens[..index].iter().any(|other| other.name == screen.name);
    let is_mode = |mode: PictureMode| mode.width_px > 0 && mode.height_px > 0 && mode.refresh_mhz >= 0;
    let is_scale = |percent: u32| percent == 0 || (MIN_SCALE_PERCENT..=MAX_SCALE_PERCENT).contains(&percent);
    if screens.iter().any(|screen| screen.name.is_empty()) {
        Err("a screen needs a name".to_owned())
    } else if screens.iter().enumerate().any(is_repeated) {
        Err("a screen can only be listed once".to_owned())
    } else if screens.iter().filter(|screen| screen.is_main).count() > 1 {
        Err("only one screen can be the main one".to_owned())
    } else if !screens.iter().filter_map(|screen| screen.mode).all(is_mode) {
        Err("the picture size of a screen must be larger than zero".to_owned())
    } else if !screens.iter().all(|screen| is_scale(screen.scale_percent)) {
        Err(format!(
            "the scale of a screen must be 0 or from {MIN_SCALE_PERCENT} to {MAX_SCALE_PERCENT}"
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_main_screen_replaces_the_old_one() {
        let mut screens = Vec::new();
        change_screen(&mut screens, "eDP-1", |screen| screen.is_main = true);
        change_screen(&mut screens, "DP-1", |screen| screen.side = Side::Left);
        change_screen(&mut screens, "DP-1", |screen| screen.is_main = true);
        assert!(screen_named(&screens, "DP-1").is_main && !screen_named(&screens, "eDP-1").is_main);
        assert_eq!(screen_named(&screens, "DP-1").side, Side::Left);
        assert!(check(&screens).is_ok());
    }

    #[test]
    fn choices_that_contradict_each_other_are_refused() {
        let screen = |name: &str| ScreenSettings {
            name: name.to_owned(),
            is_main: true,
            ..ScreenSettings::default()
        };
        assert!(check(&[screen("")]).is_err());
        assert!(check(&[screen("DP-1"), screen("DP-1")]).is_err());
        assert!(check(&[screen("DP-1"), screen("DP-2")]).is_err());
        let scaled = |scale_percent| ScreenSettings {
            scale_percent,
            ..screen("DP-1")
        };
        assert!(check(&[scaled(MAX_SCALE_PERCENT)]).is_ok());
        assert!(check(&[scaled(MIN_SCALE_PERCENT - 1)]).is_err());
    }
}
