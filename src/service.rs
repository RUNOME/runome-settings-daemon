//! Lets the desktop read and change the settings, and tells other programs about them.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use tracing::{error, info};
use zbus::{ObjectServer, OwnedVariant, Str, Variant, fdo, object_server::SignalEmitter};

use runome_settings_daemon::{Settings, settings::AccentColor};

use crate::privacy;

pub const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const APPEARANCE: &str = "org.freedesktop.appearance";
const COLOR_SCHEME: &str = "color-scheme";
const ACCENT_COLOR: &str = "accent-color";
const REDUCED_MOTION: &str = "reduced-motion";
/// Where GTK programs look for the buttons of their title bars.
const WINDOW_BUTTONS: (&str, &str) = ("org.gnome.desktop.wm.preferences", "button-layout");
const WINDOW_BUTTON_LAYOUT: &str = "appmenu:minimize,maximize,close";
const PREFER_DARK: u32 = 1;
const PREFER_LIGHT: u32 = 2;

/// The settings in memory and on the disk.
pub struct Store {
    file: PathBuf,
    settings: Mutex<Settings>,
}

impl Store {
    pub fn new(file: PathBuf, settings: Settings) -> Arc<Self> {
        Arc::new(Self {
            file,
            settings: Mutex::new(settings),
        })
    }

    /// Returns the settings as they are now.
    pub fn current(&self) -> Settings {
        self.settings().clone()
    }

    fn settings(&self) -> MutexGuard<'_, Settings> {
        self.settings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the settings only if they can also be saved, and returns whether anything is different.
    fn change(&self, lines: &str) -> fdo::Result<bool> {
        let mut settings = self.settings();
        let changed = settings.with_changes(lines).map_err(fdo::Error::InvalidArgs)?;
        if changed == *settings {
            return Ok(false);
        }
        changed.save(&self.file).map_err(|error| {
            error!(%error, file = %self.file.display(), "Could not save the settings");
            fdo::Error::IOError(format!("could not save {}: {error}", self.file.display()))
        })?;
        info!(?changed, "Changed the settings");
        *settings = changed;
        Ok(true)
    }

    /// Returns 1 if programs should move as little as possible.
    fn reduced_motion(&self) -> u32 {
        u32::from(self.settings().has_reduced_motion)
    }

    fn color_scheme(&self) -> u32 {
        if self.settings().is_dark {
            PREFER_DARK
        } else {
            PREFER_LIGHT
        }
    }
}

/// The interface for the shell and the settings window.
pub struct DesktopInterface(pub Arc<Store>);

#[zbus::interface(name = "org.runome.Settings")]
impl DesktopInterface {
    /// The settings as they are written in their file.
    #[zbus(property)]
    fn settings(&self) -> fdo::Result<String> {
        self.0.settings().to_text().map_err(fdo::Error::Failed)
    }

    /// Replaces some lines of the settings.
    async fn change(
        &self,
        lines: &str,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<()> {
        let before = self.0.current();
        let old_scheme = self.0.color_scheme();
        if !self.0.change(lines)? {
            return Ok(());
        }
        self.settings_changed(&emitter).await?;
        let now = self.0.current();
        privacy::follow_change(&before, &now);
        let scheme = self.0.color_scheme();
        let portal = server.interface::<_, PortalInterface>(PORTAL_PATH).await?;
        if now.accent != before.accent {
            let value = accent(now.accent)?.into();
            PortalInterface::setting_changed(portal.signal_emitter(), APPEARANCE, ACCENT_COLOR, value).await?;
        }
        if scheme != old_scheme {
            let value = Variant::from(scheme);
            PortalInterface::setting_changed(portal.signal_emitter(), APPEARANCE, COLOR_SCHEME, value).await?;
        }
        Ok(())
    }
}

/// Returns the accent the way other programs expect it, as shares from 0 to 1.
fn accent(color: AccentColor) -> fdo::Result<OwnedVariant> {
    let [red, green, blue] = color.channels().map(|channel| f64::from(channel) / f64::from(u8::MAX));
    let value = Variant::from((red, green, blue)).try_to_owned();
    value.map_err(|error| fdo::Error::Failed(error.to_string()))
}

/// The interface other programs ask through the desktop portal.
pub struct PortalInterface(pub Arc<Store>);

/// Returns whether a program asked for a group of settings, where a star at the end stands for anything.
fn is_wanted(namespaces: &[String], name: &str) -> bool {
    namespaces.is_empty()
        || namespaces.iter().any(|wanted| match wanted.strip_suffix('*') {
            Some(start) => name.starts_with(start),
            None => wanted.is_empty() || wanted == name,
        })
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Settings")]
impl PortalInterface {
    fn read_all(
        &self,
        namespaces: Vec<String>,
    ) -> fdo::Result<HashMap<&'static str, HashMap<&'static str, OwnedVariant>>> {
        let mut found = HashMap::new();
        if is_wanted(&namespaces, APPEARANCE) {
            let scheme = OwnedVariant::from(self.0.color_scheme());
            found.insert(
                APPEARANCE,
                HashMap::from([
                    (COLOR_SCHEME, scheme),
                    (ACCENT_COLOR, accent(self.0.settings().accent)?),
                    (REDUCED_MOTION, OwnedVariant::from(self.0.reduced_motion())),
                ]),
            );
        }
        if is_wanted(&namespaces, WINDOW_BUTTONS.0) {
            let layout = OwnedVariant::from(Str::from_static(WINDOW_BUTTON_LAYOUT));
            found.insert(WINDOW_BUTTONS.0, HashMap::from([(WINDOW_BUTTONS.1, layout)]));
        }
        Ok(found)
    }

    fn read(&self, namespace: &str, key: &str) -> fdo::Result<OwnedVariant> {
        match (namespace, key) {
            (APPEARANCE, COLOR_SCHEME) => Ok(OwnedVariant::from(self.0.color_scheme())),
            (APPEARANCE, ACCENT_COLOR) => accent(self.0.settings().accent),
            (APPEARANCE, REDUCED_MOTION) => Ok(OwnedVariant::from(self.0.reduced_motion())),
            WINDOW_BUTTONS => Ok(OwnedVariant::from(Str::from_static(WINDOW_BUTTON_LAYOUT))),
            _ => Err(fdo::Error::Failed(format!("there is no setting {key} in {namespace}"))),
        }
    }

    #[zbus(signal)]
    async fn setting_changed(
        emitter: &SignalEmitter<'_>,
        namespace: &str,
        key: &str,
        value: Variant<'_>,
    ) -> zbus::Result<()>;

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_star_stands_for_the_rest_of_a_name() {
        let asks = |wanted: &str| is_wanted(&[wanted.to_owned()], APPEARANCE);
        assert!(asks(""));
        assert!(asks("org.freedesktop.*"));
        assert!(asks(APPEARANCE));
        assert!(!asks("org.gnome.*"));
        assert!(is_wanted(&[], APPEARANCE));
    }

    #[test]
    fn the_accent_has_the_form_other_programs_read() {
        let accent = accent(AccentColor::Rust).expect("the color is a plain value");
        assert_eq!(accent.value_signature().to_string(), "(ddd)");
    }

    #[test]
    fn settings_that_cannot_be_saved_stay_as_they_were() {
        let store = Store::new(PathBuf::from("/dev/null/settings.toml"), Settings::default());
        assert!(store.change("is_dark = false").is_err());
        assert_eq!(store.color_scheme(), PREFER_DARK);
    }
}
