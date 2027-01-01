//! The weather at the places of the user, which the settings service asks for.

use zbus::Connection;

use crate::forecast::{Forecast, ForecastParts, WEATHER_PATH};

use super::link::{Bus, Service};

#[zbus::proxy(
    interface = "org.runome.Weather",
    default_service = "org.runome.Settings",
    default_path = "/org/runome/Weather"
)]
trait Forecasts {
    #[zbus(property(emits_changed_signal = "false"))]
    fn forecasts(&self) -> zbus::Result<Vec<ForecastParts>>;
}

pub struct Weather;

impl Service for Weather {
    const BUS: Bus = Bus::Session;
    const BUS_NAME: &'static str = crate::SETTINGS_NAME;
    const WATCHED_PATH: Option<&'static str> = Some(WEATHER_PATH);
    type State = Vec<Forecast>;
    type Request = std::convert::Infallible;

    async fn read(bus: &Connection) -> zbus::Result<Vec<Forecast>> {
        let forecasts = ForecastsProxy::new(bus).await?.forecasts().await?;
        Ok(forecasts.into_iter().map(Forecast::from).collect())
    }

    async fn apply(_bus: &Connection, request: &std::convert::Infallible) -> zbus::Result<()> {
        match *request {}
    }
}
