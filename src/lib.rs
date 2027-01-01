//! The settings of the desktop, and for other programs the ways to follow them and the devices.

#[cfg(feature = "client")]
pub mod client;
pub mod events;
pub mod forecast;
pub mod layouts;
pub mod places;
pub mod screens;
pub mod settings;
pub mod shortcuts;
pub mod watchdog;

pub use settings::{AppFolder, Settings};

/// Where the settings are found on the session bus.
pub const SETTINGS_NAME: &str = "org.runome.Settings";
pub const SETTINGS_PATH: &str = "/org/runome/Settings";
