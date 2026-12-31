//! Prints a PDF with the print window that the desktop shows for all programs.

use std::{collections::HashMap, fs::File, io::Write, ops::Range};

use rustix::fs::{MemfdFlags, memfd_create};
use zbus::{Fd, Variant};

use super::portal::{self, Question};

const PRINT: &str = "org.freedesktop.portal.Print";

/// A sheet of paper with its margins, in millimeters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sheet {
    pub width: f64,
    pub height: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
}

/// What the user chose in the print window.
#[derive(Clone, Debug, PartialEq)]
pub struct PrintChoice {
    pub sheet: Sheet,
    /// The pages to print, counted from 0, or nothing for all of them.
    pub pages: Option<Vec<Range<usize>>>,
    /// Names the choice when the document follows.
    token: u32,
}

/// The choice of the user, which is missing if they changed their mind.
pub type PrintQuestion = Question<Option<PrintChoice>>;
/// Whether the document reached the printer.
pub type Printout = Question<()>;

type Details<'a> = HashMap<String, Variant<'a>>;

impl Sheet {
    fn read(setup: &Details) -> Option<Self> {
        let length = |name: &str| setup.get(name).and_then(|value| f64::try_from(value).ok());
        let is_wide = setup
            .get("Orientation")
            .and_then(|value| <&str>::try_from(value).ok())
            .is_some_and(|orientation| orientation.ends_with("landscape"));
        // The paper is described upright, but the margins are the ones of the turned page.
        let (width, height) = if is_wide {
            (length("Height")?, length("Width")?)
        } else {
            (length("Width")?, length("Height")?)
        };
        let margin = |name: &str| length(name).unwrap_or_default().max(0.0);
        Some(Self {
            width,
            height,
            top: margin("MarginTop"),
            right: margin("MarginRight"),
            bottom: margin("MarginBottom"),
            left: margin("MarginLeft"),
        })
    }
}

/// Reads parts such as `0-3,5`, or nothing if there is none that makes sense.
fn read_pages(settings: &Details) -> Option<Vec<Range<usize>>> {
    let text = |name: &str| settings.get(name).and_then(|value| <&str>::try_from(value).ok());
    if text("print-pages") != Some("ranges") {
        return None;
    }
    let part = |part: &str| {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        let last: usize = last.trim().parse().ok()?;
        Some(first.trim().parse().ok()?..last.checked_add(1)?)
    };
    let pages: Vec<Range<usize>> = text("page-ranges")?.split(',').filter_map(part).collect();
    (!pages.is_empty()).then_some(pages)
}

fn read_choice(mut results: Details) -> zbus::Result<PrintChoice> {
    let mut details = |name: &str| results.remove(name).and_then(|value| Details::try_from(value).ok());
    let setup = details("page-setup").unwrap_or_default();
    let settings = details("settings").unwrap_or_default();
    let token = results.get("token").and_then(|value| u32::try_from(value).ok());
    Ok(PrintChoice {
        sheet: Sheet::read(&setup).ok_or(zbus::Error::InvalidReply)?,
        pages: read_pages(&settings),
        token: token.ok_or(zbus::Error::InvalidReply)?,
    })
}

/// Shows the print window, for a window named in the way of the desktop portal.
pub fn ask(title: String, parent: Option<String>, wake: impl FnOnce() + Send + 'static) -> PrintQuestion {
    let asking = async move {
        let nothing = Details::new();
        let parent = parent.unwrap_or_default();
        let question = (parent, title, &nothing, &nothing, portal::usual_options());
        portal::ask((PRINT, "PreparePrint"), &question, read_choice).await
    };
    Question::start("print-window", asking, wake)
}

/// Sends a PDF to the printer that the user chose.
pub fn send(
    title: String,
    parent: Option<String>,
    choice: &PrintChoice,
    pdf: Vec<u8>,
    wake: impl FnOnce() + Send + 'static,
) -> Printout {
    let token = choice.token;
    let sending = async move {
        let failed = |error: std::io::Error| zbus::Error::Failure(error.to_string());
        let mut file = memfd_create("printout", MemfdFlags::CLOEXEC)
            .map(File::from)
            .map_err(|error| failed(error.into()))?;
        file.write_all(&pdf).map_err(failed)?;
        std::io::Seek::rewind(&mut file).map_err(failed)?;
        let mut options = portal::usual_options();
        options.insert("token", Variant::from(token));
        let question = (parent.unwrap_or_default(), title, Fd::from(&file), options);
        portal::ask((PRINT, "Print"), &question, |_| Ok(())).await.map(|_| ())
    };
    Question::start("printing", sending, wake)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn details(values: &[(&str, Variant<'static>)]) -> Details<'static> {
        values
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.try_clone().expect("the value has no file")))
            .collect()
    }

    fn setup(orientation: &'static str) -> Details<'static> {
        details(&[
            ("Width", Variant::from(210.0)),
            ("Height", Variant::from(297.0)),
            ("MarginTop", Variant::from(6.35)),
            ("MarginLeft", Variant::from(5.0)),
            ("Orientation", Variant::from(orientation)),
        ])
    }

    #[test]
    fn a_turned_sheet_is_wide() {
        let upright = Sheet::read(&setup("portrait")).expect("the sheet has a size");
        let wide = Sheet::read(&setup("reverse-landscape")).expect("the sheet has a size");
        assert_eq!((upright.width, upright.height), (210.0, 297.0));
        assert_eq!((wide.width, wide.height), (297.0, 210.0));
        assert_eq!((wide.top, wide.left, wide.right), (6.35, 5.0, 0.0));
    }

    #[test]
    fn only_asked_parts_are_read() {
        let ranges = |pages: &'static str, parts: &'static str| {
            read_pages(&details(&[
                ("print-pages", Variant::from(pages)),
                ("page-ranges", Variant::from(parts)),
            ]))
        };
        assert_eq!(ranges("ranges", "0-2,5"), Some(vec![0..3, 5..6]));
        assert_eq!(ranges("ranges", "x"), None);
        assert_eq!(ranges("all", "0-2"), None);
    }

    #[test]
    fn a_choice_needs_a_sheet_and_a_token() {
        let answer = details(&[
            ("page-setup", Variant::from(setup("portrait"))),
            ("token", Variant::from(7_u32)),
        ]);
        let choice = read_choice(answer).expect("the answer is complete");
        assert_eq!((choice.token, choice.pages), (7, None));
        assert!(read_choice(Details::new()).is_err());
    }
}
