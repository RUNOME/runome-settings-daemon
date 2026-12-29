//! Lets the desktop read and change the settings, and tells other programs about them.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use tracing::{error, info};
use zbus::{ObjectServer, OwnedVariant, Variant, fdo, object_server::SignalEmitter};

use crate::settings::{MAX_LOCK_MINUTES, Settings};

pub const OBJECT_PATH: &str = "/org/rnome/Settings";
pub const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const APPEARANCE: &str = "org.freedesktop.appearance";
const COLOR_SCHEME: &str = "color-scheme";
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

    fn settings(&self) -> MutexGuard<'_, Settings> {
        self.settings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the settings only if they can also be saved.
    fn change(&self, change: impl FnOnce(&mut Settings)) -> fdo::Result<()> {
        let mut settings = self.settings();
        let mut changed = settings.clone();
        change(&mut changed);
        if changed == *settings {
            return Ok(());
        }
        changed.save(&self.file).map_err(|error| {
            error!(%error, file = %self.file.display(), "Could not save the settings");
            fdo::Error::IOError(format!("could not save {}: {error}", self.file.display()))
        })?;
        info!(?changed, "Changed the settings");
        *settings = changed;
        Ok(())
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

#[zbus::interface(name = "org.rnome.Settings")]
impl DesktopInterface {
    #[zbus(property)]
    fn is_dark(&self) -> bool {
        self.0.settings().is_dark
    }

    #[zbus(property)]
    async fn set_is_dark(&self, is_dark: bool, #[zbus(object_server)] server: &ObjectServer) -> zbus::Result<()> {
        self.0.change(|settings| settings.is_dark = is_dark)?;
        let portal = server.interface::<_, PortalInterface>(PORTAL_PATH).await?;
        let value = Variant::from(self.0.color_scheme());
        PortalInterface::setting_changed(portal.signal_emitter(), APPEARANCE, COLOR_SCHEME, value).await
    }

    #[zbus(property)]
    fn lock_after_minutes(&self) -> u32 {
        self.0.settings().lock_after_minutes
    }

    #[zbus(property)]
    fn set_lock_after_minutes(&self, minutes: u32) -> fdo::Result<()> {
        if minutes > MAX_LOCK_MINUTES {
            let message = format!("the time must be from 0 to {MAX_LOCK_MINUTES} minutes");
            return Err(fdo::Error::InvalidArgs(message));
        }
        self.0.change(|settings| settings.lock_after_minutes = minutes)
    }

    #[zbus(property)]
    fn wallpaper(&self) -> String {
        self.0.settings().wallpaper.clone()
    }

    #[zbus(property)]
    fn set_wallpaper(&self, file: String) -> fdo::Result<()> {
        if !file.is_empty() && !file.starts_with('/') {
            return Err(fdo::Error::InvalidArgs("the wallpaper needs a full path".to_owned()));
        }
        self.0.change(|settings| settings.wallpaper = file)
    }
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
    fn read_all(&self, namespaces: Vec<String>) -> HashMap<&'static str, HashMap<&'static str, OwnedVariant>> {
        let mut found = HashMap::new();
        if is_wanted(&namespaces, APPEARANCE) {
            let scheme = OwnedVariant::from(self.0.color_scheme());
            found.insert(APPEARANCE, HashMap::from([(COLOR_SCHEME, scheme)]));
        }
        found
    }

    fn read(&self, namespace: &str, key: &str) -> fdo::Result<OwnedVariant> {
        if (namespace, key) == (APPEARANCE, COLOR_SCHEME) {
            return Ok(OwnedVariant::from(self.0.color_scheme()));
        }
        Err(fdo::Error::Failed(format!("there is no setting {key} in {namespace}")))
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
    fn settings_that_cannot_be_saved_stay_as_they_were() {
        let store = Store::new(PathBuf::from("/dev/null/settings.toml"), Settings::default());
        assert!(store.change(|settings| settings.is_dark = false).is_err());
        assert_eq!(store.color_scheme(), PREFER_DARK);
    }
}
