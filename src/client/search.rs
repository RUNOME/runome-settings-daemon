//! Knows which applications offer results to the search of the overview.

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::settings::{SearchApp, Settings};

/// Where applications put the files that describe their results, in the folders for data.
const FOLDERS: [&str; 2] = ["runome-shell/search-providers", "gnome-shell/search-providers"];
/// The version of the interface that everybody uses now.
const VERSION: &str = "2";

/// An application that answers what fits to words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchProvider {
    /// The name of its desktop entry.
    pub app: String,
    pub bus_name: String,
    pub object_path: String,
    pub is_on_by_default: bool,
    /// Whether it takes tokens that let its windows come to the front.
    pub takes_tokens: bool,
}

/// Reads the description of a provider.
fn read_provider(text: &str) -> Option<SearchProvider> {
    let value = |key: &str| {
        let mut lines = text.lines().filter_map(|line| line.split_once('='));
        let (_, value) = lines.find(|(name, _)| name.trim() == key)?;
        Some(value.trim().to_owned())
    };
    let is_true = |key: &str| value(key).as_deref() == Some("true");
    if value("Version").as_deref() != Some(VERSION) {
        return None;
    }
    Some(SearchProvider {
        app: value("DesktopId")?.trim_end_matches(".desktop").to_owned(),
        bus_name: value("BusName")?,
        object_path: value("ObjectPath")?,
        is_on_by_default: !is_true("DefaultDisabled"),
        takes_tokens: is_true("X-RUNOME-Tokens"),
    })
}

fn descriptions(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    files
        .map(|file| file.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "ini"))
}

/// Lists the applications with results from the folders for data, first those made for this desktop.
pub fn installed_providers(data_folders: &[PathBuf]) -> Vec<SearchProvider> {
    let mut found: Vec<SearchProvider> = Vec::new();
    for folder in data_folders {
        for file in FOLDERS.iter().flat_map(|name| descriptions(&folder.join(name))) {
            let provider = fs::read_to_string(&file).ok().and_then(|text| read_provider(&text));
            let Some(provider) = provider else {
                continue;
            };
            // The first folder belongs to the user and comes before those of the computer.
            if !found.iter().any(|known| known.app == provider.app) {
                found.push(provider);
            }
        }
    }
    found.sort_by(|one, other| (!one.takes_tokens, &one.app).cmp(&(!other.takes_tokens, &other.app)));
    found
}

/// Puts the applications in the order of the user and tells which ones are on.
pub fn chosen_providers(providers: Vec<SearchProvider>, settings: &Settings) -> Vec<(SearchProvider, bool)> {
    let place = |provider: &SearchProvider| {
        settings
            .search_apps
            .iter()
            .position(|chosen| chosen.app == provider.app)
    };
    let mut chosen: Vec<(SearchProvider, bool)> = providers
        .into_iter()
        .map(|provider| {
            let is_on = place(&provider).map_or(provider.is_on_by_default, |place| settings.search_apps[place].is_on);
            (provider, is_on)
        })
        .collect();
    // Applications without a decision keep their order after the others.
    chosen.sort_by_key(|(provider, _)| place(provider).unwrap_or(usize::MAX));
    chosen
}

/// Returns the decisions that keep an order of applications.
pub fn decisions(providers: &[(SearchProvider, bool)]) -> Vec<SearchApp> {
    let decision = |(provider, is_on): &(SearchProvider, bool)| SearchApp {
        app: provider.app.clone(),
        is_on: *is_on,
    };
    providers.iter().map(decision).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLOCKS: &str = "[Shell Search Provider]\nDesktopId=org.gnome.clocks.desktop\nBusName=org.gnome.clocks\n\
        ObjectPath=/org/gnome/clocks/SearchProvider\nVersion=2\n";

    fn provider(app: &str) -> SearchProvider {
        SearchProvider {
            app: app.to_owned(),
            is_on_by_default: true,
            ..SearchProvider::default()
        }
    }

    #[test]
    fn descriptions_name_the_application_and_its_place_on_the_bus() {
        let clocks = read_provider(CLOCKS).expect("the description is complete");
        assert_eq!(clocks.app, "org.gnome.clocks");
        assert_eq!(clocks.object_path, "/org/gnome/clocks/SearchProvider");
        assert!(clocks.is_on_by_default && !clocks.takes_tokens);
        let shy = read_provider(&format!("{CLOCKS}DefaultDisabled=true\n")).expect("the description is complete");
        assert!(!shy.is_on_by_default);
        assert_eq!(read_provider(&CLOCKS.replace("Version=2", "Version=1")), None);
        assert_eq!(read_provider("Version=2\nBusName=org.example"), None);
    }

    #[test]
    fn applications_of_this_desktop_come_first() {
        let data = std::env::temp_dir().join(format!("runome-search-{}", std::process::id()));
        for (folder, name, text) in [
            (FOLDERS[1], "clocks.ini", CLOCKS.to_owned()),
            (
                FOLDERS[0],
                "own.ini",
                CLOCKS.replace("org.gnome.clocks", "org.runome.Own") + "X-RUNOME-Tokens=true\n",
            ),
            (FOLDERS[1], "broken.ini", "Version=2\n".to_owned()),
        ] {
            fs::create_dir_all(data.join(folder)).expect("the folder is new");
            fs::write(data.join(folder).join(name), text).expect("the folder takes files");
        }
        let found = installed_providers(&[data.clone(), PathBuf::from("/nonexistent")]);
        fs::remove_dir_all(&data).expect("the folder is there");
        let apps: Vec<&str> = found.iter().map(|provider| provider.app.as_str()).collect();
        assert_eq!(apps, ["org.runome.Own", "org.gnome.clocks"]);
    }

    #[test]
    fn the_order_and_choices_of_the_user_count() {
        let mut settings = Settings::default();
        let providers = || vec![provider("a"), provider("b"), provider("c")];
        let names = |chosen: &[(SearchProvider, bool)]| -> Vec<(String, bool)> {
            chosen
                .iter()
                .map(|(provider, is_on)| (provider.app.clone(), *is_on))
                .collect()
        };
        let usual = chosen_providers(providers(), &settings);
        assert_eq!(
            names(&usual),
            [("a".into(), true), ("b".into(), true), ("c".into(), true)]
        );
        settings.search_apps = decisions(&[(provider("c"), true), (provider("gone"), true), (provider("a"), false)]);
        let chosen = chosen_providers(providers(), &settings);
        assert_eq!(
            names(&chosen),
            [("c".into(), true), ("a".into(), false), ("b".into(), true)]
        );
    }
}
