//! Asks the Norwegian weather service about the places of the user, and nobody while there are none.

use std::{
    collections::HashMap,
    io,
    process::{Command, Stdio},
    sync::{Arc, mpsc::RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use jiff::Timestamp;
use runome_settings_daemon::{
    forecast::{Forecast, ForecastParts, WEATHER_PATH, WeatherHour},
    places::Place,
};
use serde::Deserialize;
use tracing::{debug, warn};
use zbus::Connection;

use crate::service::Store;

const SERVICE: &str = "https://api.met.no/weatherapi/locationforecast/2.0/compact";
/// The service wants to know which program asks.
const PROGRAM: &str = concat!(
    "RUNOME/",
    env!("CARGO_PKG_VERSION"),
    " https://github.com/RUNOME/runome"
);
/// The service makes a new forecast about once in an hour.
const REFRESH_INTERVAL: Duration = Duration::from_mins(50);
/// How soon to ask again after there was no answer, such as before the computer is online.
const RETRY_INTERVAL: Duration = Duration::from_mins(2);
const MAX_ANSWER_SECONDS: &str = "20";
const MAX_ANSWER_BYTES: &str = "2000000";
/// How many hours are kept, which are more than the time between two forecasts.
const HOURS_KEPT: usize = 30;

/// The parts of an answer that matter here.
#[derive(Deserialize)]
struct Answer {
    properties: Properties,
}

#[derive(Deserialize)]
struct Properties {
    timeseries: Vec<Moment>,
}

#[derive(Deserialize)]
struct Moment {
    time: Timestamp,
    data: MomentData,
}

#[derive(Deserialize)]
struct MomentData {
    instant: Instantly,
    next_1_hours: Option<NextHours>,
    next_6_hours: Option<NextHours>,
}

#[derive(Deserialize)]
struct Instantly {
    details: Details,
}

#[derive(Deserialize)]
struct Details {
    air_temperature: f64,
}

#[derive(Deserialize)]
struct NextHours {
    summary: Summary,
}

#[derive(Deserialize)]
struct Summary {
    symbol_code: String,
}

fn hours_in(answer: &str) -> serde_json::Result<Vec<WeatherHour>> {
    const TENTHS: f64 = 10.0;
    let answer: Answer = serde_json::from_str(answer)?;
    let hour = |moment: Moment| {
        let next = moment.data.next_1_hours.or(moment.data.next_6_hours);
        WeatherHour {
            time: moment.time.as_second(),
            temperature_tenths: (moment.data.instant.details.air_temperature * TENTHS).round() as i32,
            sky: next.map(|next| next.summary.symbol_code).unwrap_or_default(),
        }
    };
    Ok(answer
        .properties
        .timeseries
        .into_iter()
        .take(HOURS_KEPT)
        .map(hour)
        .collect())
}

/// Asks about a place with the program for downloads that every system has, which ends in time in any case.
fn ask(place: &Place) -> io::Result<Vec<WeatherHour>> {
    let address = format!("{SERVICE}?lat={:.2}&lon={:.2}", place.latitude(), place.longitude());
    let answer = Command::new("curl")
        .args([
            "--silent",
            "--show-error",
            "--fail",
            "--compressed",
            "--proto",
            "=https",
        ])
        .args(["--max-time", MAX_ANSWER_SECONDS, "--max-filesize", MAX_ANSWER_BYTES])
        .args(["--user-agent", PROGRAM, &address])
        .stdin(Stdio::null())
        .output()?;
    if !answer.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&answer.stderr).trim().to_owned(),
        ));
    }
    hours_in(&String::from_utf8_lossy(&answer.stdout)).map_err(io::Error::other)
}

/// What is known about a place and when to ask again.
struct Known {
    hours: Vec<WeatherHour>,
    is_due_at: Instant,
}

type PlaceKey = (i32, i32);

fn key(place: &Place) -> PlaceKey {
    (place.latitude_hundredths, place.longitude_hundredths)
}

/// Asks about all places whose forecast is missing or old.
fn refresh(
    known: &mut HashMap<PlaceKey, Known>,
    places: &[Place],
    now: Instant,
    ask: impl Fn(&Place) -> io::Result<Vec<WeatherHour>>,
) {
    known.retain(|place, _| places.iter().any(|wanted| key(wanted) == *place));
    for place in places {
        let before = known.get(&key(place));
        if before.is_some_and(|known| known.is_due_at > now) {
            continue;
        }
        let (hours, interval) = match ask(place) {
            Ok(hours) => (hours, REFRESH_INTERVAL),
            Err(error) => {
                debug!(%error, "The weather service gave no answer");
                // The last forecast still covers the next hours.
                let hours = before.map(|known| known.hours.clone()).unwrap_or_default();
                (hours, RETRY_INTERVAL)
            }
        };
        let is_due_at = now + interval;
        known.insert(key(place), Known { hours, is_due_at });
    }
}

pub struct WeatherInterface {
    forecasts: Vec<Forecast>,
}

#[zbus::interface(name = "org.runome.Weather")]
impl WeatherInterface {
    /// The weather at every place in the order of the settings, as far as it is known.
    #[zbus(property)]
    fn forecasts(&self) -> Vec<ForecastParts> {
        self.forecasts.iter().cloned().map(ForecastParts::from).collect()
    }
}

async fn publish(bus: &Connection, forecasts: Vec<Forecast>) -> zbus::Result<()> {
    let server = bus.object_server();
    let interface = server.interface::<_, WeatherInterface>(WEATHER_PATH).await?;
    let mut weather = interface.get_mut().await;
    weather.forecasts = forecasts;
    weather.forecasts_changed(interface.signal_emitter()).await
}

/// Keeps the weather current for as long as this program runs.
pub async fn serve(bus: &Connection, store: Arc<Store>) -> zbus::Result<()> {
    let interface = WeatherInterface { forecasts: Vec::new() };
    bus.object_server().at(WEATHER_PATH, interface).await?;
    let bus = bus.clone();
    let changes = store.follow();
    thread::Builder::new()
        .name("weather".to_owned())
        .spawn(move || {
            let mut known = HashMap::new();
            let mut last = Vec::new();
            loop {
                let places = store.current().weather_places;
                refresh(&mut known, &places, Instant::now(), ask);
                let forecast = |place: &Place| Forecast {
                    place: key(place),
                    hours: known
                        .get(&key(place))
                        .map(|known| known.hours.clone())
                        .unwrap_or_default(),
                };
                let forecasts: Vec<Forecast> = places.iter().map(forecast).collect();
                if forecasts != last {
                    last.clone_from(&forecasts);
                    if let Err(error) = zbus::block_on(publish(&bus, forecasts)) {
                        warn!(%error, "Nobody hears about the weather");
                    }
                }
                // Without places nothing is due until the user adds one.
                let next = known.values().map(|known| known.is_due_at).min();
                let pause = next.map_or(REFRESH_INTERVAL, |next| next.saturating_duration_since(Instant::now()));
                if changes.recv_timeout(pause) == Err(RecvTimeoutError::Disconnected) {
                    return;
                }
            }
        })
        .map_err(zbus::Error::from)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const ANSWER: &str = r#"{"type":"Feature","properties":{"meta":{},"timeseries":[
        {"time":"2027-01-01T02:00:00Z","data":{"instant":{"details":{"air_temperature":-3.2,"wind_speed":2.4}},
         "next_1_hours":{"summary":{"symbol_code":"partlycloudy_night"},"details":{}},
         "next_6_hours":{"summary":{"symbol_code":"snow"},"details":{}}}},
        {"time":"2027-01-01T06:00:00Z","data":{"instant":{"details":{"air_temperature":0.06}},
         "next_6_hours":{"summary":{"symbol_code":"snow"},"details":{}}}}]}}"#;

    #[test]
    fn an_answer_becomes_hours() {
        let hours = hours_in(ANSWER).expect("the answer is complete");
        assert_eq!(hours[0].time, 1_798_768_800);
        assert_eq!(
            (hours[0].temperature_tenths, hours[0].sky.as_str()),
            (-32, "partlycloudy_night")
        );
        assert_eq!((hours[1].temperature_tenths, hours[1].sky.as_str()), (1, "snow"));
        assert!(hours_in("<html>").is_err());
    }

    #[test]
    fn the_service_is_asked_no_more_than_needed() {
        let place = |latitude_hundredths| Place {
            latitude_hundredths,
            ..Place::default()
        };
        let asked = RefCell::new(Vec::new());
        let answer = |place: &Place| {
            asked.borrow_mut().push(place.latitude_hundredths);
            if place.latitude_hundredths == 2 {
                return Err(io::Error::other("offline"));
            }
            Ok(vec![WeatherHour::default()])
        };
        let mut known = HashMap::new();
        let start = Instant::now();
        refresh(&mut known, &[place(1), place(2)], start, answer);
        refresh(&mut known, &[place(1), place(2)], start + RETRY_INTERVAL / 2, answer);
        assert_eq!(*asked.borrow(), [1, 2]);
        refresh(&mut known, &[place(1), place(2)], start + RETRY_INTERVAL, answer);
        assert_eq!(*asked.borrow(), [1, 2, 2]);
        refresh(&mut known, &[place(1)], start + REFRESH_INTERVAL, answer);
        assert_eq!(*asked.borrow(), [1, 2, 2, 1]);
        assert_eq!(known.len(), 1);
    }
}
