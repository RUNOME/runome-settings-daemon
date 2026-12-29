//! The battery, as managed by UPower.

use zbus::Connection;

use super::link::{Bus, Service};

const CHARGING: u32 = 1;
const FULL: u32 = 4;

#[zbus::proxy(
    interface = "org.freedesktop.UPower.Device",
    default_service = "org.freedesktop.UPower",
    default_path = "/org/freedesktop/UPower/devices/DisplayDevice"
)]
trait DisplayDevice {
    #[zbus(property(emits_changed_signal = "false"))]
    fn is_present(&self) -> zbus::Result<bool>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn percentage(&self) -> zbus::Result<f64>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn state(&self) -> zbus::Result<u32>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn time_to_empty(&self) -> zbus::Result<i64>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn time_to_full(&self) -> zbus::Result<i64>;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BatteryState {
    pub percent: f64,
    pub is_charging: bool,
    pub is_full: bool,
    /// Seconds until the battery is empty or full, or 0 when that is not known.
    pub seconds_left: i64,
}

pub struct Battery;

impl Service for Battery {
    const BUS: Bus = Bus::Computer;
    const BUS_NAME: &'static str = "org.freedesktop.UPower";
    const WATCHED_PATH: Option<&'static str> = Some("/org/freedesktop/UPower/devices/DisplayDevice");
    /// Nothing for a computer without a battery.
    type State = Option<BatteryState>;
    type Request = std::convert::Infallible;

    async fn read(bus: &Connection) -> zbus::Result<Option<BatteryState>> {
        let device = DisplayDeviceProxy::new(bus).await?;
        if !device.is_present().await? {
            return Ok(None);
        }
        let state = device.state().await?;
        let is_charging = state == CHARGING;
        let seconds_left = if is_charging {
            device.time_to_full().await?
        } else {
            device.time_to_empty().await?
        };
        Ok(Some(BatteryState {
            percent: device.percentage().await?,
            is_charging,
            is_full: state == FULL,
            seconds_left,
        }))
    }

    async fn apply(_bus: &Connection, request: &std::convert::Infallible) -> zbus::Result<()> {
        match *request {}
    }
}
