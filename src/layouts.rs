//! The keyboard layouts this computer knows.

use std::fs;

use rtk::folders::shared_file;
use tracing::warn;

/// What the layout without a code is called.
pub const OWN_LAYOUT: &str = "Layout of This Computer";
const LIST_FILE: &str = "X11/xkb/rules/evdev.lst";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The value for the settings, such as `de` or `us(intl)`.
    pub code: String,
    pub name: String,
}

/// Reads the layouts and their variants from the list that comes with the keyboard data.
fn parse(list: &str) -> Vec<Layout> {
    let mut section = "";
    let mut layouts = Vec::new();
    for line in list.lines() {
        if let Some(name) = line.strip_prefix("! ") {
            section = name.trim();
            continue;
        }
        let Some((code, name)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        let name = name.trim();
        match section {
            // The custom layout is empty unless somebody wrote one.
            "layout" if code != "custom" => layouts.push(Layout {
                code: code.to_owned(),
                name: name.to_owned(),
            }),
            "variant" => layouts.extend(name.split_once(": ").map(|(layout, name)| Layout {
                code: format!("{layout}({code})"),
                name: name.to_owned(),
            })),
            _ => {}
        }
    }
    layouts.sort_by_key(|layout| layout.name.to_lowercase());
    layouts
}

/// Returns the name of a layout, or its code when this computer does not know it.
pub fn name_of<'a>(layouts: &'a [Layout], code: &'a str) -> &'a str {
    if code.is_empty() {
        return OWN_LAYOUT;
    }
    let known = layouts.iter().find(|layout| layout.code == code);
    known.map_or(code, |layout| &layout.name)
}

pub fn read() -> Vec<Layout> {
    let Some(file) = shared_file(LIST_FILE) else {
        warn!(file = LIST_FILE, "The keyboard layouts are not installed");
        return Vec::new();
    };
    let list = fs::read_to_string(&file).unwrap_or_else(|error| {
        warn!(%error, file = %file.display(), "The keyboard layouts cannot be listed");
        String::new()
    });
    parse(&list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_and_variants_are_listed_by_name() {
        let list = "! model\n  pc105  Generic\n\n! layout\n  us  English (US)\n  de  German\n  custom  A custom layout\n\
                    ! variant\n  intl  us: English (US, intl.)\n! option\n  grp  Switching\n";
        let layouts = parse(list);
        let shown: Vec<_> = layouts
            .iter()
            .map(|layout| (layout.code.as_str(), layout.name.as_str()))
            .collect();
        let wanted = [
            ("us", "English (US)"),
            ("us(intl)", "English (US, intl.)"),
            ("de", "German"),
        ];
        assert_eq!(shown, wanted);
    }
}
