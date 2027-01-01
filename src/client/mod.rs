//! Follows the settings, networks, Bluetooth, power and sound without stopping the window.

pub mod accounts;
pub mod agenda;
pub mod awake;
pub mod battery;
pub mod bluetooth;
pub mod date_time;
pub mod drives;
pub mod files;
pub mod link;
pub mod network;
pub mod orientation;
pub mod pairing;
pub mod permissions;
pub mod portal;
pub mod power_mode;
pub mod print;
pub mod remote_login;
pub mod screen_time;
pub mod search;
pub mod settings;
pub mod sound;
pub mod tunnels;
pub mod users;
pub mod weather;
pub mod wifi;
pub mod wired;
pub mod wireguard;

pub use link::{Bus, Service, ServiceLink};
pub use settings::SettingsLink;
