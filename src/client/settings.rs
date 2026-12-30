//! Reads the settings and changes them through the service that keeps them.

use std::io;

use zbus::Connection;

use super::link::{Bus, Service, ServiceLink};
use crate::{SETTINGS_NAME, SETTINGS_PATH, Settings};

#[zbus::proxy(
    interface = "org.runome.Settings",
    default_service = "org.runome.Settings",
    default_path = "/org/runome/Settings"
)]
trait SettingsStore {
    #[zbus(property(emits_changed_signal = "false"))]
    fn settings(&self) -> zbus::Result<String>;
    fn change(&self, lines: &str) -> zbus::Result<()>;
}

struct SettingsService;

impl Service for SettingsService {
    const BUS: Bus = Bus::Session;
    const BUS_NAME: &'static str = SETTINGS_NAME;
    const WATCHED_PATH: Option<&'static str> = Some(SETTINGS_PATH);
    /// Nothing while the service does not run.
    type State = Option<Settings>;
    /// The changed lines of the settings file.
    type Request = String;

    async fn read(bus: &Connection) -> zbus::Result<Option<Settings>> {
        let text = SettingsStoreProxy::new(bus).await?.settings().await?;
        Settings::from_text(&text).map(Some).map_err(zbus::Error::Failure)
    }

    async fn apply(bus: &Connection, lines: &String) -> zbus::Result<()> {
        SettingsStoreProxy::new(bus).await?.change(lines).await
    }
}

/// The settings as they are now, with the defaults until the service answers.
pub struct SettingsLink {
    link: ServiceLink<SettingsService>,
    settings: Settings,
}

impl SettingsLink {
    pub fn start(wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        Ok(Self {
            link: ServiceLink::start(wake)?,
            settings: Settings::default(),
        })
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Returns whether the service runs, without which changes are not kept.
    pub fn is_running(&self) -> bool {
        self.link.state().is_some()
    }

    /// Takes in the last change and returns whether there was one.
    pub fn has_changed(&mut self) -> bool {
        // The last settings stay when the service stops.
        let has_changed = self.link.has_changed();
        if let Some(settings) = self.link.state().as_ref().filter(|_| has_changed) {
            self.settings = settings.clone();
        }
        has_changed
    }

    /// Changes settings at once and asks the service to keep them.
    pub fn change(&mut self, change: impl FnOnce(&mut Settings)) {
        let before = self.settings.clone();
        change(&mut self.settings);
        if let Some(lines) = self.settings.changes_since(&before) {
            self.link.request(lines);
        }
    }
}
