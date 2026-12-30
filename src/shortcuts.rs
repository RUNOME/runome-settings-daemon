//! The shortcuts of the desktop with their usual keys, and what the user changed about them.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::settings::Settings;

const SUPER: &str = "Super";
const CTRL: &str = "Ctrl";
const ALT: &str = "Alt";
const SHIFT: &str = "Shift";

/// Keys that are pressed together, written like `Ctrl+Alt+Delete`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Combination {
    pub has_super: bool,
    pub has_ctrl: bool,
    pub has_alt: bool,
    pub has_shift: bool,
    /// The name of the key, such as `F5`, `Left` or `comma`.
    pub key: String,
}

impl FromStr for Combination {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let mut combination = Self::default();
        let mut parts: Vec<&str> = text.split('+').collect();
        let key = parts.pop().unwrap_or_default();
        for part in parts {
            let modifier = match part {
                SUPER => &mut combination.has_super,
                CTRL => &mut combination.has_ctrl,
                ALT => &mut combination.has_alt,
                SHIFT => &mut combination.has_shift,
                _ => return Err(format!("the shortcut {text} must look like Ctrl+Alt+Delete")),
            };
            *modifier = true;
        }
        let is_name = |letter: char| letter.is_ascii_alphanumeric() || letter == '_';
        if key.is_empty() || !key.chars().all(is_name) {
            return Err(format!("the shortcut {text} needs the name of a key at its end"));
        }
        combination.key = key.to_owned();
        Ok(combination)
    }
}

impl fmt::Display for Combination {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        let modifiers = [
            (self.has_super, SUPER),
            (self.has_ctrl, CTRL),
            (self.has_alt, ALT),
            (self.has_shift, SHIFT),
        ];
        for (_, name) in modifiers.iter().filter(|(is_held, _)| *is_held) {
            write!(output, "{name}+")?;
        }
        output.write_str(&self.key)
    }
}

impl Combination {
    /// Returns whether the keys can be a shortcut without being missed while typing.
    pub fn is_usable(&self) -> bool {
        let is_function = self
            .key
            .strip_prefix('F')
            .is_some_and(|number| number.parse::<u8>().is_ok());
        let is_special = ["Print", "Pause", "Scroll_Lock", "Menu"].contains(&self.key.as_str());
        let is_never_typed = is_function || is_special || self.key.starts_with("XF86");
        self.has_super || self.has_ctrl || self.has_alt || is_never_typed
    }
}

/// Something the desktop does when keys are pressed.
#[derive(Clone, Copy, Debug)]
pub struct Action {
    /// The name in the settings file.
    pub id: &'static str,
    pub title: &'static str,
    pub keys: &'static [&'static str],
}

const fn action(id: &'static str, title: &'static str, keys: &'static [&'static str]) -> Action {
    Action { id, title, keys }
}

/// Every action that can have other keys, by group.
pub const GROUPS: [(&str, &[Action]); 7] = [
    (
        "Shortcuts for the Desktop",
        &[
            action("all-apps", "All Apps", &["Super+a"]),
            action("view-up", "One View Up", &["Super+Alt+Up"]),
            action("view-down", "One View Down", &["Super+Alt+Down"]),
            action("run-command", "Run a Command", &["Alt+F2"]),
            action("messages", "Notifications and Calendar", &["Super+v", "Super+m"]),
            action("newest-message", "Newest Notification", &["Super+n"]),
            action("system-menu", "System Menu", &["Super+s"]),
            action(
                "switch-part",
                "Use the Top Bar or Dock with the Keyboard",
                &["Ctrl+Alt+Tab", "Ctrl+Alt+Escape"],
            ),
            action("show-desktop", "Show the Desktop", &["Super+d"]),
            action("next-layout", "Next Keyboard Layout", &["Super+space"]),
            action("switch-screens", "Change How the Screens Are Used", &["Super+p"]),
            action("rotation-lock", "Keep the Screen From Turning", &["Super+o"]),
            action("lock", "Lock the Screen", &["Super+l"]),
            action("log-out", "Log Out", &["Ctrl+Alt+Delete"]),
            action("help", "This List", &["Super+F1"]),
        ],
    ),
    (
        "Shortcuts for Apps",
        &[
            action("files", "Files", &["Super+e"]),
            action("terminal", "Terminal", &["Ctrl+Alt+t"]),
            action("settings", "Settings", &["Super+i", "Super+comma"]),
            action("browser", "Browser", &[]),
            action("mail", "Mail", &[]),
            action("calculator", "Calculator", &[]),
        ],
    ),
    (
        "Shortcuts for Windows",
        &[
            action("switch-windows", "Switch Windows", &["Alt+Tab", "Super+Tab"]),
            action(
                "switch-app-windows",
                "Switch Windows of the App",
                &["Alt+grave", "Super+grave", "Alt+F6"],
            ),
            action("cycle-windows", "Go Through the Windows at Once", &["Alt+Escape"]),
            action("close", "Close", &["Alt+F4"]),
            action("minimize", "Minimize", &["Super+h"]),
            action("maximize", "Maximize", &["Super+Up"]),
            action("restore", "Restore", &["Super+Down", "Alt+F5"]),
            action("toggle-maximized", "Maximize or Restore", &["Alt+F10"]),
            action("move", "Move with the Arrow Keys", &["Alt+F7"]),
            action("resize", "Resize with the Arrow Keys", &["Alt+F8"]),
            action("left-half", "Fill the Left Half", &["Super+Left"]),
            action("right-half", "Fill the Right Half", &["Super+Right"]),
            action("tile-windows", "Put Windows Side by Side or Stop That", &["Super+y"]),
            action("screen-left", "Move to the Screen on the Left", &["Super+Shift+Left"]),
            action(
                "screen-right",
                "Move to the Screen on the Right",
                &["Super+Shift+Right"],
            ),
            action("screen-up", "Move to the Screen Above", &["Super+Shift+Up"]),
            action("screen-down", "Move to the Screen Below", &["Super+Shift+Down"]),
            action("window-menu", "Window Menu", &["Alt+space"]),
        ],
    ),
    (
        "Shortcuts for Workspaces",
        &[
            action(
                "workspace-next",
                "Next Workspace",
                &["Ctrl+Alt+Right", "Super+Alt+Right", "Super+Page_Down"],
            ),
            action(
                "workspace-previous",
                "Previous Workspace",
                &["Ctrl+Alt+Left", "Super+Alt+Left", "Super+Page_Up"],
            ),
            action("workspace-first", "First Workspace", &["Super+Home"]),
            action("workspace-last", "Last Workspace", &["Super+End"]),
            action(
                "move-next",
                "Move the Window to the Next Workspace",
                &["Ctrl+Alt+Shift+Right", "Super+Alt+Shift+Right", "Super+Shift+Page_Down"],
            ),
            action(
                "move-previous",
                "Move the Window to the Previous Workspace",
                &["Ctrl+Alt+Shift+Left", "Super+Alt+Shift+Left", "Super+Shift+Page_Up"],
            ),
            action(
                "move-first",
                "Move the Window to the First Workspace",
                &["Super+Shift+Home"],
            ),
            action(
                "move-last",
                "Move the Window to the Last Workspace",
                &["Super+Shift+End"],
            ),
        ],
    ),
    (
        "Shortcuts for Pictures",
        &[
            action("picture-chosen", "Choose What to Photograph", &["Print"]),
            action("picture-screen", "Photograph the Screen", &["Shift+Print"]),
            action("picture-window", "Photograph the Window", &["Alt+Print"]),
            action("record", "Record a Video", &["Ctrl+Alt+Shift+r"]),
        ],
    ),
    (
        "Shortcuts for Sound and Brightness",
        &[
            action("volume-up", "Louder", &[]),
            action("volume-down", "Quieter", &[]),
            action("mute", "Sound Off or On", &[]),
            action("microphone-mute", "Microphone Off or On", &[]),
            action("play-pause", "Play or Pause", &[]),
            action("next-track", "Next Track", &[]),
            action("previous-track", "Previous Track", &[]),
            action("brightness-up", "Brighter Screen", &[]),
            action("brightness-down", "Darker Screen", &[]),
        ],
    ),
    (
        "Shortcuts for Accessibility",
        &[
            action("magnifier", "Magnifier", &["Super+Alt+8"]),
            action("magnify-in", "Magnify More", &["Super+Alt+equal"]),
            action("magnify-out", "Magnify Less", &["Super+Alt+minus"]),
            action("screen-reader", "Screen Reader", &["Super+Alt+s"]),
            action(
                "take-shortcuts-back",
                "Give the Shortcuts Back to the Desktop",
                &["Super+Escape"],
            ),
        ],
    ),
];

/// Other keys for an action, where no keys switch it off.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChangedShortcut {
    pub action: String,
    pub keys: Vec<String>,
}

/// A command the user gave keys to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OwnShortcut {
    pub name: String,
    pub command: String,
    /// The keys, or nothing as long as none were chosen.
    pub keys: String,
}

/// What a shortcut belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Owner {
    Action(&'static str),
    /// One of the own commands, counted from zero.
    Command(usize),
}

pub fn actions() -> impl Iterator<Item = &'static Action> {
    GROUPS.iter().flat_map(|(_, actions)| actions.iter())
}

fn find_action(id: &str) -> Option<&'static Action> {
    actions().find(|action| action.id == id)
}

/// Says which shortcut cannot be used.
pub(crate) fn check(settings: &Settings) -> Result<(), String> {
    let changed = settings.changed_shortcuts.iter().flat_map(|changed| &changed.keys);
    let own = settings.own_shortcuts.iter().map(|own| &own.keys);
    for keys in changed.chain(own.filter(|keys| !keys.is_empty())) {
        if !keys.parse::<Combination>()?.is_usable() {
            return Err(format!("the shortcut {keys} needs Super, Ctrl or Alt"));
        }
    }
    let mut unknown = settings
        .changed_shortcuts
        .iter()
        .filter(|changed| find_action(&changed.action).is_none());
    unknown.next().map_or(Ok(()), |changed| {
        Err(format!("there is no shortcut named {}", changed.action))
    })
}

impl Settings {
    /// Returns the keys an action has now.
    pub fn keys_of(&self, action: &Action) -> Vec<String> {
        let changed = self
            .changed_shortcuts
            .iter()
            .find(|changed| changed.action == action.id);
        let usual = || action.keys.iter().map(|keys| (*keys).to_owned()).collect();
        changed.map_or_else(usual, |changed| changed.keys.clone())
    }

    /// Returns what some keys do now.
    pub fn owner_of(&self, keys: &str) -> Option<Owner> {
        let own = self.own_shortcuts.iter().position(|own| own.keys == keys);
        let uses_keys = |action: &&Action| self.keys_of(action).iter().any(|used| used == keys);
        let named = || actions().find(uses_keys).map(|action| Owner::Action(action.id));
        own.map(Owner::Command).or_else(named)
    }

    fn change_keys(&mut self, id: &str, keys: Vec<String>) {
        self.changed_shortcuts.retain(|changed| changed.action != id);
        if find_action(id).is_some_and(|action| action.keys != keys.as_slice()) {
            self.changed_shortcuts.push(ChangedShortcut {
                action: id.to_owned(),
                keys,
            });
        }
    }

    /// Takes keys away from whatever has them.
    fn free_keys(&mut self, keys: &str) {
        for own in &mut self.own_shortcuts {
            if own.keys == keys {
                own.keys.clear();
            }
        }
        for action in actions() {
            let mut used = self.keys_of(action);
            let count = used.len();
            used.retain(|other| other != keys);
            if used.len() < count {
                self.change_keys(action.id, used);
            }
        }
    }

    /// Gives something other keys, or none, and takes them away from whatever had them.
    pub fn set_shortcut(&mut self, owner: &Owner, keys: &str) {
        if !keys.is_empty() {
            self.free_keys(keys);
        }
        match owner {
            Owner::Action(id) => {
                let wanted = Some(keys.to_owned()).filter(|keys| !keys.is_empty());
                self.change_keys(id, wanted.into_iter().collect());
            }
            Owner::Command(place) => {
                if let Some(own) = self.own_shortcuts.get_mut(*place) {
                    keys.clone_into(&mut own.keys);
                }
            }
        }
    }

    /// Gives all actions their usual keys, except those the own commands use.
    pub fn reset_all_shortcuts(&mut self) {
        self.changed_shortcuts.clear();
        for keys in self.own_shortcuts.clone().iter().map(|own| own.keys.as_str()) {
            for action in actions() {
                let mut used = self.keys_of(action);
                let count = used.len();
                used.retain(|other| other != keys);
                if used.len() < count {
                    self.change_keys(action.id, used);
                }
            }
        }
    }

    /// Gives an action its usual keys, as far as nothing else uses them now.
    pub fn reset_shortcut(&mut self, action: &Action) {
        self.change_keys(action.id, Vec::new());
        let is_free = |keys: &&&str| self.owner_of(keys).is_none();
        let free: Vec<String> = action
            .keys
            .iter()
            .filter(is_free)
            .map(|keys| (*keys).to_owned())
            .collect();
        self.change_keys(action.id, free);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESKTOP: &str = "show-desktop";

    fn named(id: &str) -> &'static Action {
        find_action(id).expect("the action exists")
    }

    #[test]
    fn all_usual_keys_are_well_formed_and_used_once() {
        let settings = Settings::default();
        for action in actions() {
            for keys in action.keys {
                let combination: Combination = keys.parse().expect("the keys can be read");
                assert_eq!(combination.to_string(), *keys);
                assert!(combination.is_usable() || *keys == "Shift+Print", "{keys}");
                assert_eq!(settings.owner_of(keys), Some(Owner::Action(action.id)), "{keys}");
            }
        }
    }

    #[test]
    fn letters_alone_are_no_shortcut() {
        let is_usable = |keys: &str| keys.parse::<Combination>().is_ok_and(|keys| keys.is_usable());
        assert!(!is_usable("a") && !is_usable("Shift+a") && !is_usable("Left"));
        assert!(is_usable("F9") && is_usable("Super+a") && is_usable("Pause"));
        assert!("Hyper+a".parse::<Combination>().is_err());
        assert!("Ctrl+".parse::<Combination>().is_err());
    }

    #[test]
    fn keys_move_from_one_action_to_another() {
        let mut settings = Settings::default();
        settings.set_shortcut(&Owner::Action(DESKTOP), "Super+m");
        assert_eq!(settings.keys_of(named(DESKTOP)), ["Super+m"]);
        assert_eq!(settings.keys_of(named("messages")), ["Super+v"]);
        assert_eq!(settings.owner_of("Super+d"), None);
        assert_eq!(check(&settings), Ok(()));
        settings.reset_shortcut(named("messages"));
        assert_eq!(
            settings.keys_of(named("messages")),
            ["Super+v"],
            "the other action keeps its keys"
        );
        settings.reset_shortcut(named(DESKTOP));
        settings.reset_shortcut(named("messages"));
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn own_commands_take_keys_and_lose_them() {
        let own = OwnShortcut {
            name: "Notes".to_owned(),
            command: "notes --new".to_owned(),
            keys: String::new(),
        };
        let mut settings = Settings {
            own_shortcuts: vec![own],
            ..Settings::default()
        };
        settings.set_shortcut(&Owner::Command(0), "Super+d");
        assert_eq!(settings.owner_of("Super+d"), Some(Owner::Command(0)));
        assert!(settings.keys_of(named(DESKTOP)).is_empty());
        settings.set_shortcut(&Owner::Action(DESKTOP), "Super+d");
        assert!(settings.own_shortcuts[0].keys.is_empty());
        let text = "changed_shortcuts = [{ action = \"nothing\", keys = [] }]";
        assert!(Settings::from_text(text).is_err());
    }
}
