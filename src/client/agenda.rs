//! The calendar of the user, which the settings service reads.

use zbus::Connection;

use crate::events::{CALENDAR_PATH, CalendarEvent, EventParts};

use super::link::{Bus, Service};

#[zbus::proxy(
    interface = "org.runome.Calendar",
    default_service = "org.runome.Settings",
    default_path = "/org/runome/Calendar"
)]
trait Calendar {
    #[zbus(property(emits_changed_signal = "false"))]
    fn events(&self) -> zbus::Result<Vec<EventParts>>;
    fn show(&self, from: i64, until: i64) -> zbus::Result<()>;
    fn add(&self, event: EventParts) -> zbus::Result<String>;
    fn remove(&self, id: &str) -> zbus::Result<()>;
}

#[derive(Clone, Debug)]
pub enum AgendaRequest {
    /// Chooses the range of the events in seconds since 1970.
    Show {
        from: i64,
        until: i64,
    },
    Add(CalendarEvent),
    /// Removes an event by its name.
    Remove(String),
}

pub struct Agenda;

impl Service for Agenda {
    const BUS: Bus = Bus::Session;
    const BUS_NAME: &'static str = crate::SETTINGS_NAME;
    const WATCHED_PATH: Option<&'static str> = Some(CALENDAR_PATH);
    type State = Vec<CalendarEvent>;
    type Request = AgendaRequest;

    async fn read(bus: &Connection) -> zbus::Result<Vec<CalendarEvent>> {
        let events = CalendarProxy::new(bus).await?.events().await?;
        Ok(events.into_iter().map(CalendarEvent::from).collect())
    }

    async fn apply(bus: &Connection, request: &AgendaRequest) -> zbus::Result<()> {
        let calendar = CalendarProxy::new(bus).await?;
        match request {
            AgendaRequest::Show { from, until } => calendar.show(*from, *until).await,
            AgendaRequest::Add(event) => calendar.add(event.clone().into()).await.map(drop),
            AgendaRequest::Remove(id) => calendar.remove(id).await,
        }
    }
}
