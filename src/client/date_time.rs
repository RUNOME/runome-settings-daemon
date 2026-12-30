//! The clock and the time zone of the computer, as managed by the system.

use zbus::Connection;

use super::link::{Bus, Service};

#[zbus::proxy(
    interface = "org.freedesktop.timedate1",
    default_service = "org.freedesktop.timedate1",
    default_path = "/org/freedesktop/timedate1"
)]
trait TimeDate {
    #[zbus(property(emits_changed_signal = "false"))]
    fn timezone(&self) -> zbus::Result<String>;
    #[zbus(property(emits_changed_signal = "false"), name = "NTP")]
    fn ntp(&self) -> zbus::Result<bool>;
    #[zbus(property(emits_changed_signal = "false"), name = "CanNTP")]
    fn can_ntp(&self) -> zbus::Result<bool>;
    fn set_timezone(&self, name: &str, may_ask: bool) -> zbus::Result<()>;
    #[zbus(name = "SetNTP")]
    fn set_ntp(&self, is_on: bool, may_ask: bool) -> zbus::Result<()>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DateTimeState {
    /// A name such as `Europe/Berlin`, or nothing while it is not known.
    pub zone: String,
    /// Whether the clock follows the internet.
    pub is_automatic: bool,
    pub can_be_automatic: bool,
}

#[derive(Clone, Debug)]
pub enum DateTimeRequest {
    SetZone(String),
    SetAutomatic(bool),
}

pub struct DateTime;

impl Service for DateTime {
    const BUS: Bus = Bus::Computer;
    const BUS_NAME: &'static str = "org.freedesktop.timedate1";
    const WATCHED_PATH: Option<&'static str> = Some("/org/freedesktop/timedate1");
    const STARTS_SERVICE: bool = true;
    type State = DateTimeState;
    type Request = DateTimeRequest;

    async fn read(bus: &Connection) -> zbus::Result<DateTimeState> {
        let service = TimeDateProxy::new(bus).await?;
        Ok(DateTimeState {
            zone: service.timezone().await?,
            is_automatic: service.ntp().await?,
            can_be_automatic: service.can_ntp().await?,
        })
    }

    async fn apply(bus: &Connection, request: &DateTimeRequest) -> zbus::Result<()> {
        let service = TimeDateProxy::new(bus).await?;
        match request {
            DateTimeRequest::SetZone(zone) => service.set_timezone(zone, true).await,
            DateTimeRequest::SetAutomatic(is_on) => service.set_ntp(*is_on, true).await,
        }
    }
}
