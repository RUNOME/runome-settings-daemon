//! Cities of the world, for clocks and the weather.

use std::fs;

use rtk::folders::shared_file;
use serde::{Deserialize, Serialize};
use tracing::warn;

/// The cities that come with the desktop, the largest first.
const PLACES_FILE: &str = "runome/places.tsv";
const HUNDREDTHS: f64 = 100.0;

/// A city whose time or weather the user wants to see.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub name: String,
    /// The part of the country, which tells cities of the same name apart.
    pub region: String,
    pub country: String,
    /// A time zone such as `Europe/Oslo`.
    pub zone: String,
    /// Degrees to the north in hundredths, which is exact enough for the weather.
    pub latitude_hundredths: i32,
    /// Degrees to the east in hundredths.
    pub longitude_hundredths: i32,
}

impl Place {
    /// Returns where the city is, such as `Washington, United States`.
    pub fn area(&self) -> String {
        if self.region.is_empty() || self.region == self.name {
            self.country.clone()
        } else {
            format!("{}, {}", self.region, self.country)
        }
    }

    pub fn latitude(&self) -> f64 {
        f64::from(self.latitude_hundredths) / HUNDREDTHS
    }

    pub fn longitude(&self) -> f64 {
        f64::from(self.longitude_hundredths) / HUNDREDTHS
    }
}

/// A city with the letters that people type to find it.
#[derive(Clone, Debug)]
struct KnownPlace {
    place: Place,
    /// The name without accents, in small letters.
    plain_name: String,
}

/// All cities, which take a moment to read.
#[derive(Clone, Debug, Default)]
pub struct Places(Vec<KnownPlace>);

fn read_place(line: &str) -> Option<KnownPlace> {
    let mut fields = line.split('\t');
    let mut next = || fields.next().map(str::to_owned);
    let (name, region, country) = (next()?, next()?, next()?);
    let degrees = |text: String| Some((text.parse::<f64>().ok()? * HUNDREDTHS).round() as i32);
    let (latitude_hundredths, longitude_hundredths) = (degrees(next()?)?, degrees(next()?)?);
    let zone = next()?;
    let plain_name = next().unwrap_or_else(|| name.clone()).to_lowercase();
    let place = Place {
        name,
        region,
        country,
        zone,
        latitude_hundredths,
        longitude_hundredths,
    };
    Some(KnownPlace { place, plain_name })
}

impl Places {
    /// Reads the cities that come with the desktop.
    pub fn load() -> Self {
        let text = shared_file(PLACES_FILE).and_then(|file| fs::read_to_string(file).ok());
        if text.is_none() {
            warn!(file = PLACES_FILE, "The cities are not installed");
        }
        Self::from_text(&text.unwrap_or_default())
    }

    fn from_text(text: &str) -> Self {
        let lines = text.lines().filter(|line| !line.starts_with('#'));
        Self(lines.filter_map(read_place).collect())
    }

    /// Finds cities by the beginnings of words in their name, region or country, the best ones first.
    pub fn search(&self, typed: &str, limit: usize) -> Vec<Place> {
        let typed = typed.to_lowercase().replace(',', " ");
        let words: Vec<&str> = typed.split_whitespace().collect();
        let Some(first) = words.first() else {
            return Vec::new();
        };
        let has_all_words = |known: &&KnownPlace| {
            let place = &known.place;
            let text = format!("{} {} {} {}", known.plain_name, place.name, place.region, place.country).to_lowercase();
            words
                .iter()
                .all(|word| text.split_whitespace().any(|part| part.starts_with(word)))
        };
        let begins_the_name = |known: &KnownPlace| {
            known.plain_name.starts_with(first) || known.place.name.to_lowercase().starts_with(first)
        };
        let mut found: Vec<&KnownPlace> = self.0.iter().filter(has_all_words).collect();
        found.sort_by_key(|known| !begins_the_name(known));
        found.into_iter().take(limit).map(|known| known.place.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "# Cities\nSão Paulo\tSão Paulo\tBrazil\t-23.55\t-46.64\tAmerica/Sao_Paulo\tSao Paulo\n\
        Paris\tÎle-de-France\tFrance\t48.85\t2.35\tEurope/Paris\n\
        Paris\tTexas\tUnited States\t33.66\t-95.56\tAmerica/Chicago\n\
        East Paris\tOhio\tUnited States\t40.00\t-80.00\tAmerica/New_York\nbroken\n";

    fn found(typed: &str) -> Vec<String> {
        let places = Places::from_text(TEXT).search(typed, 5);
        places
            .iter()
            .map(|place| format!("{}, {}", place.name, place.area()))
            .collect()
    }

    #[test]
    fn cities_are_found_without_accents() {
        assert_eq!(found("sao"), ["São Paulo, Brazil"]);
        assert_eq!(found("SÃO p"), ["São Paulo, Brazil"]);
    }

    #[test]
    fn more_words_tell_cities_apart() {
        assert_eq!(
            found("paris"),
            [
                "Paris, Île-de-France, France",
                "Paris, Texas, United States",
                "East Paris, Ohio, United States"
            ]
        );
        assert_eq!(found("paris, tex"), ["Paris, Texas, United States"]);
        assert!(found("").is_empty());
        assert!(found("nowhere").is_empty());
    }

    #[test]
    fn places_are_read_exactly() {
        let place = &Places::from_text(TEXT).search("sao", 1)[0];
        assert_eq!((place.latitude_hundredths, place.longitude_hundredths), (-2355, -4664));
        assert_eq!((place.latitude(), place.longitude()), (-23.55, -46.64));
        assert_eq!(place.zone, "America/Sao_Paulo");
    }
}
