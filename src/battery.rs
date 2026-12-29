//! Warns before the battery is empty.

use std::collections::HashMap;

use futures::StreamExt;
use tracing::{debug, info};
use zbus::{Connection, Variant, fdo::PropertiesProxy};

const LOW_PERCENT: f64 = 20.0;
const CRITICAL_PERCENT: f64 = 7.0;
const DISCHARGING: u32 = 2;
const URGENCY_NORMAL: u8 = 1;
const URGENCY_CRITICAL: u8 = 2;

#[zbus::proxy(
    interface = "org.freedesktop.UPower.Device",
    default_service = "org.freedesktop.UPower",
    default_path = "/org/freedesktop/UPower/devices/DisplayDevice"
)]
trait DisplayDevice {
    #[zbus(property)]
    fn is_present(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn percentage(&self) -> zbus::Result<f64>;
    #[zbus(property)]
    fn state(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn time_to_empty(&self) -> zbus::Result<i64>;
}

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Notifications {
    #[expect(clippy::too_many_arguments, reason = "every notification service takes these")]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Variant<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;
    fn close_notification(&self, id: u32) -> zbus::Result<()>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Warning {
    #[default]
    None,
    Low,
    Critical,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Reading {
    percent: f64,
    is_discharging: bool,
}

impl Reading {
    fn warning(self) -> Warning {
        match self.percent {
            _ if !self.is_discharging => Warning::None,
            percent if percent <= CRITICAL_PERCENT => Warning::Critical,
            percent if percent <= LOW_PERCENT => Warning::Low,
            _ => Warning::None,
        }
    }
}

/// What happens after a new reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Nothing,
    Warn(Warning),
    TakeBack,
}

/// Remembers the last warning, so each one comes once until the charger is connected.
#[derive(Default)]
struct Watch {
    given: Warning,
}

impl Watch {
    fn next(&mut self, reading: Reading) -> Step {
        let warning = reading.warning();
        if !reading.is_discharging {
            let had_warning = std::mem::take(&mut self.given) != Warning::None;
            return if had_warning { Step::TakeBack } else { Step::Nothing };
        }
        if warning <= self.given {
            return Step::Nothing;
        }
        self.given = warning;
        Step::Warn(warning)
    }
}

/// Describes the time that is left in the largest units.
fn time_left(seconds: i64) -> Option<String> {
    const SECONDS_PER_MINUTE: i64 = 60;
    const MINUTES_PER_HOUR: i64 = 60;
    let minutes = seconds / SECONDS_PER_MINUTE;
    match (minutes / MINUTES_PER_HOUR, minutes % MINUTES_PER_HOUR) {
        (..=0, ..=0) => None,
        (0, minutes) => Some(format!("{minutes} min left")),
        (hours, minutes) => Some(format!("{hours} h {minutes} min left")),
    }
}

async fn warn(
    notifications: &NotificationsProxy<'_>,
    old_id: u32,
    warning: Warning,
    percent: f64,
    left: Option<String>,
) -> zbus::Result<u32> {
    let (title, advice, urgency) = if warning == Warning::Critical {
        ("Battery almost empty", "Connect the charger now.", URGENCY_CRITICAL)
    } else {
        ("Battery low", "Connect the charger soon.", URGENCY_NORMAL)
    };
    let left = left.map_or_else(String::new, |left| format!(", {left}"));
    let body = format!("{percent:.0}%{left}. {advice}");
    let hints = HashMap::from([("urgency", Variant::from(urgency))]);
    const DEFAULT_TIME: i32 = -1;
    notifications
        .notify(
            "Power",
            old_id,
            "battery-caution",
            title,
            &body,
            &[],
            hints,
            DEFAULT_TIME,
        )
        .await
}

/// Watches the battery until the connection to the computer ends.
pub async fn watch(session: &Connection) -> zbus::Result<()> {
    let computer = Connection::system().await?;
    let battery = DisplayDeviceProxy::new(&computer).await?;
    let notifications = NotificationsProxy::new(session).await?;
    let mut changes = PropertiesProxy::builder(&computer)
        .destination("org.freedesktop.UPower")
        .path("/org/freedesktop/UPower/devices/DisplayDevice")
        .build()
        .await?
        .receive_properties_changed()
        .await?;
    info!("Watching the battery");
    let mut watch = Watch::default();
    let mut shown_id = 0;
    loop {
        if battery.is_present().await? {
            let reading = Reading {
                percent: battery.percentage().await?,
                is_discharging: battery.state().await? == DISCHARGING,
            };
            debug!(?reading, "The battery changed");
            match watch.next(reading) {
                Step::Nothing => {}
                Step::Warn(warning) => {
                    let left = time_left(battery.time_to_empty().await?);
                    shown_id = warn(&notifications, shown_id, warning, reading.percent, left).await?;
                }
                Step::TakeBack => {
                    notifications.close_notification(std::mem::take(&mut shown_id)).await?;
                }
            }
        }
        if changes.next().await.is_none() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on_battery(percent: f64) -> Reading {
        Reading {
            percent,
            is_discharging: true,
        }
    }

    #[test]
    fn each_warning_comes_once() {
        let mut watch = Watch::default();
        let steps = [50.0, 20.0, 19.0, 21.0, 20.0, 7.0, 6.0].map(|percent| watch.next(on_battery(percent)));
        let expected = [
            Step::Nothing,
            Step::Warn(Warning::Low),
            Step::Nothing,
            Step::Nothing,
            Step::Nothing,
            Step::Warn(Warning::Critical),
            Step::Nothing,
        ];
        assert_eq!(steps, expected);
    }

    #[test]
    fn the_charger_takes_the_warning_back() {
        let mut watch = Watch::default();
        let charging = Reading {
            percent: 5.0,
            is_discharging: false,
        };
        assert_eq!(watch.next(charging), Step::Nothing);
        assert_eq!(watch.next(on_battery(5.0)), Step::Warn(Warning::Critical));
        assert_eq!(watch.next(charging), Step::TakeBack);
        assert_eq!(watch.next(on_battery(5.0)), Step::Warn(Warning::Critical));
    }

    #[test]
    fn an_unknown_time_is_left_out() {
        assert_eq!(time_left(0), None);
        assert_eq!(time_left(1500).as_deref(), Some("25 min left"));
        assert_eq!(time_left(3900).as_deref(), Some("1 h 5 min left"));
    }
}
