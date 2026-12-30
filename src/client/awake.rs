//! Whether programs ask the session to keep the screen on or the computer awake.

use std::convert::Infallible;

use zbus::Connection;

use super::link::{Bus, Service};

/// The bits the session uses for what programs prevent.
const PREVENTS_SLEEP: u32 = 4;
const PREVENTS_IDLE: u32 = 8;

#[zbus::proxy(
    interface = "org.gnome.SessionManager",
    default_service = "org.gnome.SessionManager",
    default_path = "/org/gnome/SessionManager"
)]
trait SessionManager {
    #[zbus(property(emits_changed_signal = "false"))]
    fn inhibited_actions(&self) -> zbus::Result<u32>;
}

/// What programs prevent right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AwakeState {
    pub keeps_screen_on: bool,
    pub prevents_sleep: bool,
}

impl AwakeState {
    fn from_actions(actions: u32) -> Self {
        let keeps_screen_on = actions & PREVENTS_IDLE != 0;
        Self {
            keeps_screen_on,
            prevents_sleep: keeps_screen_on || actions & PREVENTS_SLEEP != 0,
        }
    }
}

pub struct Awake;

impl Service for Awake {
    const BUS: Bus = Bus::Session;
    const BUS_NAME: &'static str = "org.gnome.SessionManager";
    const WATCHED_PATH: Option<&'static str> = Some("/org/gnome/SessionManager");
    type State = AwakeState;
    /// Nothing can be changed from here.
    type Request = Infallible;

    async fn read(bus: &Connection) -> zbus::Result<AwakeState> {
        let actions = SessionManagerProxy::new(bus).await?.inhibited_actions().await?;
        Ok(AwakeState::from_actions(actions))
    }

    async fn apply(_bus: &Connection, request: &Infallible) -> zbus::Result<()> {
        match *request {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_that_stays_on_keeps_the_computer_awake() {
        let video = AwakeState::from_actions(PREVENTS_IDLE);
        assert!(video.keeps_screen_on && video.prevents_sleep);
        let download = AwakeState::from_actions(PREVENTS_SLEEP);
        assert!(!download.keeps_screen_on && download.prevents_sleep);
        assert_eq!(AwakeState::from_actions(1), AwakeState::default());
    }
}
