//! Reads the settings and changes them through the service that keeps them.

use std::io;

use zbus::Connection;

use super::link::{Bus, PATIENCE, Service, ServiceLink, in_time, is_without_answer};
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
        let store = SettingsStoreProxy::new(bus).await?;
        match in_time(PATIENCE, store.change(lines)).await {
            // The service hung and was started again, so the change is not lost.
            Err(error) if is_without_answer(&error) => in_time(PATIENCE, store.change(lines)).await,
            result => result,
        }
    }
}

/// The settings as they are now, with the defaults until the service answers.
pub struct SettingsLink {
    link: ServiceLink<SettingsService>,
    settings: Settings,
    problem: Option<String>,
}

impl SettingsLink {
    pub fn start(wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        Ok(Self {
            link: ServiceLink::start(wake)?,
            settings: Settings::default(),
            problem: None,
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
        let has_news = self.link.has_changed();
        let problem = self.link.take_problem();
        // A refused change was shown already, so the settings that count have to come back.
        let has_changed = has_news || problem.is_some();
        // The last settings stay when the service stops.
        if let Some(settings) = self.link.state().as_ref().filter(|_| has_changed) {
            self.settings = settings.clone();
        }
        self.problem = problem.or(self.problem.take());
        has_changed
    }

    /// Returns once why the last change was not kept.
    pub fn take_problem(&mut self) -> Option<String> {
        self.problem.take()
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
