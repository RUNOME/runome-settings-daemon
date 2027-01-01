//! Lets the desktop read and change the settings, and tells other programs about them.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{Receiver, Sender, channel},
    },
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
///
/// Only its own methods lock them, because a lock that is handed out can be taken twice and then never opens again.
pub struct Store {
    file: PathBuf,
    settings: Mutex<Settings>,
    /// Threads that want to know about every change.
    followers: Mutex<Vec<Sender<()>>>,
}

impl Store {
    pub fn new(file: PathBuf, settings: Settings) -> Arc<Self> {
        Arc::new(Self {
            file,
            settings: Mutex::new(settings),
            followers: Mutex::new(Vec::new()),
        })
    }

    /// Returns a copy of the settings as they are now.
    pub fn current(&self) -> Settings {
        self.settings.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Returns a channel that gets a note after every change.
    pub fn follow(&self) -> Receiver<()> {
        let (sender, changes) = channel();
        let mut followers = self.followers.lock().unwrap_or_else(PoisonError::into_inner);
        followers.push(sender);
        changes
    }

    /// Changes the settings only if they can also be saved, and returns whether anything is different.
    fn change(&self, lines: &str) -> fdo::Result<bool> {
        let mut settings = self.settings.lock().unwrap_or_else(PoisonError::into_inner);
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
        drop(settings);
        let mut followers = self.followers.lock().unwrap_or_else(PoisonError::into_inner);
        followers.retain(|follower| follower.send(()).is_ok());
        Ok(true)
    }
}

/// Returns the color scheme in the numbers other programs expect.
fn color_scheme(settings: &Settings) -> u32 {
    if settings.is_dark { PREFER_DARK } else { PREFER_LIGHT }
}

/// Returns 1 if programs should move as little as possible.
fn reduced_motion(settings: &Settings) -> u32 {
    u32::from(settings.has_reduced_motion)
}

/// The interface for the shell and the settings window.
pub struct DesktopInterface(pub Arc<Store>);

#[zbus::interface(name = "org.runome.Settings")]
impl DesktopInterface {
    /// The settings as they are written in their file.
    #[zbus(property)]
    fn settings(&self) -> fdo::Result<String> {
        self.0.current().to_text().map_err(fdo::Error::Failed)
    }

    /// Replaces some lines of the settings.
    async fn change(
        &self,
        lines: &str,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<()> {
        let before = self.0.current();
        if !self.0.change(lines)? {
            return Ok(());
        }
        self.settings_changed(&emitter).await?;
        let now = self.0.current();
        privacy::follow_change(&before, &now);
        let portal = server.interface::<_, PortalInterface>(PORTAL_PATH).await?;
        if now.accent != before.accent {
            let value = accent(now.accent)?.into();
            PortalInterface::setting_changed(portal.signal_emitter(), APPEARANCE, ACCENT_COLOR, value).await?;
        }
        if now.is_dark != before.is_dark {
            let value = Variant::from(color_scheme(&now));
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
        let settings = self.0.current();
        let mut found = HashMap::new();
        if is_wanted(&namespaces, APPEARANCE) {
            found.insert(
                APPEARANCE,
                HashMap::from([
                    (COLOR_SCHEME, OwnedVariant::from(color_scheme(&settings))),
                    (ACCENT_COLOR, accent(settings.accent)?),
                    (REDUCED_MOTION, OwnedVariant::from(reduced_motion(&settings))),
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
        let settings = self.0.current();
        match (namespace, key) {
            (APPEARANCE, COLOR_SCHEME) => Ok(OwnedVariant::from(color_scheme(&settings))),
            (APPEARANCE, ACCENT_COLOR) => accent(settings.accent),
            (APPEARANCE, REDUCED_MOTION) => Ok(OwnedVariant::from(reduced_motion(&settings))),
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
    use std::{sync::mpsc::channel, thread, time::Duration};

    use super::*;

    /// Runs work that must end, so that a hang fails the test and does not stop it.
    fn in_time<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        const PATIENCE: Duration = Duration::from_secs(10);
        let (sender, results) = channel();
        thread::spawn(move || sender.send(work()));
        results.recv_timeout(PATIENCE).expect("the work ends in time")
    }

    #[test]
    fn programs_get_all_settings_at_once() {
        let portal = PortalInterface(Store::new(PathBuf::new(), Settings::default()));
        let found = in_time(move || portal.read_all(Vec::new())).expect("the settings can be read");
        let mut names: Vec<_> = found[APPEARANCE].keys().copied().collect();
        names.sort_unstable();
        assert_eq!(names, [ACCENT_COLOR, COLOR_SCHEME, REDUCED_MOTION]);
        assert!(found.contains_key(WINDOW_BUTTONS.0));
    }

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
        assert!(store.current().is_dark);
    }

    #[test]
    fn followers_hear_about_real_changes() {
        let folder = std::env::temp_dir().join(format!("runome-store-{}", std::process::id()));
        let store = Store::new(folder.join("settings.toml"), Settings::default());
        let changes = store.follow();
        store.change("is_dark = true").expect("the text is valid");
        assert!(changes.try_recv().is_err());
        store.change("is_dark = false").expect("the folder can be written");
        assert!(changes.try_recv().is_ok());
        std::fs::remove_dir_all(folder).expect("the folder is ours");
    }
}
