//! The weather of the next hours, in the form that programs pass to each other.

/// Where the weather is found on the session bus, next to the settings.
pub const WEATHER_PATH: &str = "/org/runome/Weather";

/// The weather from some time on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WeatherHour {
    /// Seconds since 1970.
    pub time: i64,
    /// Tenths of a degree Celsius.
    pub temperature_tenths: i32,
    /// A name of the Norwegian weather service, such as `lightrain` or `clearsky_night`.
    pub sky: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Forecast {
    /// The place in hundredths of degrees to the north and to the east.
    pub place: (i32, i32),
    pub hours: Vec<WeatherHour>,
}

/// A forecast with its parts in the order above.
pub type ForecastParts = (i32, i32, Vec<(i64, i32, String)>);

impl From<Forecast> for ForecastParts {
    fn from(forecast: Forecast) -> Self {
        let hours = forecast.hours.into_iter();
        let hours = hours
            .map(|hour| (hour.time, hour.temperature_tenths, hour.sky))
            .collect();
        (forecast.place.0, forecast.place.1, hours)
    }
}

impl From<ForecastParts> for Forecast {
    fn from((latitude, longitude, hours): ForecastParts) -> Self {
        let hour = |(time, temperature_tenths, sky)| WeatherHour {
            time,
            temperature_tenths,
            sky,
        };
        Self {
            place: (latitude, longitude),
            hours: hours.into_iter().map(hour).collect(),
        }
    }
}

/// What the sky looks like, for a picture and a word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sky {
    pub words: &'static str,
    pub symbol: &'static str,
}

impl WeatherHour {
    /// Returns the temperature in whole degrees.
    pub fn degrees(&self, is_fahrenheit: bool) -> i32 {
        const TENTHS: f64 = 10.0;
        const FAHRENHEIT_PER_CELSIUS: f64 = 1.8;
        const FAHRENHEIT_AT_ZERO: f64 = 32.0;
        let celsius = f64::from(self.temperature_tenths) / TENTHS;
        let degrees = if is_fahrenheit {
            celsius * FAHRENHEIT_PER_CELSIUS + FAHRENHEIT_AT_ZERO
        } else {
            celsius
        };
        degrees.round() as i32
    }

    pub fn sky(&self) -> Sky {
        let (name, is_night) = match self.sky.split_once('_') {
            Some((name, part_of_day)) => (name, part_of_day == "night"),
            None => (self.sky.as_str(), false),
        };
        let clear = if is_night {
            "weather-clear-night-symbolic"
        } else {
            "weather-clear-symbolic"
        };
        let few_clouds = if is_night {
            "weather-few-clouds-night-symbolic"
        } else {
            "weather-few-clouds-symbolic"
        };
        let sky = |words, symbol| Sky { words, symbol };
        match name {
            "clearsky" if is_night => sky("Clear", clear),
            "clearsky" => sky("Sunny", clear),
            "fair" => sky("Fair", few_clouds),
            "partlycloudy" => sky("Partly Cloudy", few_clouds),
            "cloudy" => sky("Cloudy", "weather-overcast-symbolic"),
            "fog" => sky("Fog", "weather-fog-symbolic"),
            _ if name.contains("thunder") => sky("Thunderstorm", "weather-storm-symbolic"),
            _ if name.contains("sleet") => sky("Sleet", "weather-snow-symbolic"),
            _ if name.contains("snow") => sky("Snow", "weather-snow-symbolic"),
            _ if name.contains("rainshowers") => sky("Showers", "weather-showers-scattered-symbolic"),
            _ if name.starts_with("light") => sky("Light Rain", "weather-showers-scattered-symbolic"),
            _ if name.contains("rain") => sky("Rain", "weather-showers-symbolic"),
            _ => sky("", "weather-overcast-symbolic"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hour(temperature_tenths: i32, sky: &str) -> WeatherHour {
        WeatherHour {
            time: 0,
            temperature_tenths,
            sky: sky.to_owned(),
        }
    }

    #[test]
    fn degrees_are_rounded_in_both_scales() {
        assert_eq!(hour(-4, "").degrees(false), 0);
        assert_eq!(hour(215, "").degrees(true), 71);
        assert_eq!(hour(-400, "").degrees(true), -40);
    }

    #[test]
    fn the_sky_is_named() {
        assert_eq!(hour(0, "clearsky_night").sky().symbol, "weather-clear-night-symbolic");
        assert_eq!(hour(0, "lightrainshowers_day").sky().words, "Showers");
        assert_eq!(hour(0, "heavysnowandthunder").sky().words, "Thunderstorm");
        assert_eq!(hour(0, "rain").sky().words, "Rain");
    }

    #[test]
    fn a_forecast_survives_the_bus() {
        let forecast = Forecast {
            place: (5991, 1075),
            hours: vec![hour(31, "fair_day")],
        };
        assert_eq!(Forecast::from(ForecastParts::from(forecast.clone())), forecast);
    }
}
