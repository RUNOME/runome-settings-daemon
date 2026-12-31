//! Asks the user for files, in the window that the desktop shows for all programs.

use std::{collections::HashMap, os::unix::ffi::OsStrExt, path::PathBuf};

use zbus::Variant;

use super::portal::{self, Question};

const CHOOSER: &str = "org.freedesktop.portal.FileChooser";
/// Says that a filter goes by the ends of names and not by kinds.
const BY_NAME: u32 = 0;

/// The name of a group of files with the patterns of their names.
pub type Filter = (&'static str, &'static [&'static str]);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wanted {
    OpenFile,
    OpenFiles,
    OpenFolder,
    /// A place for a new file, with a name to start from.
    SaveAs(String),
}

#[derive(Clone, Debug)]
pub struct FileRequest {
    pub title: &'static str,
    pub wanted: Wanted,
    /// The folder to start in.
    pub folder: Option<PathBuf>,
    /// The window that asks, in the way of the desktop portal.
    pub parent: Option<String>,
    pub filters: &'static [Filter],
}

/// The addresses of the files, of which there are none if the user changed their mind.
pub type Answer = Result<Vec<String>, String>;

/// A question for files that the user has not answered yet.
pub type FileQuestion = Question<Vec<String>>;

impl FileQuestion {
    /// Opens the window and calls the function once there is an answer.
    pub fn ask(request: FileRequest, wake: impl FnOnce() + Send + 'static) -> Self {
        Self::start("files", async move { ask(&request).await }, wake)
    }
}

fn options(request: &FileRequest) -> HashMap<&'static str, Variant<'_>> {
    let mut options = portal::usual_options();
    if let Some(folder) = &request.folder {
        // The portal wants a zero after the last byte.
        let bytes: Vec<u8> = folder.as_os_str().as_bytes().iter().copied().chain([0]).collect();
        options.insert("current_folder", Variant::from(bytes));
    }
    if !request.filters.is_empty() {
        let filters: Vec<(&str, Vec<(u32, &str)>)> = request
            .filters
            .iter()
            .map(|(name, patterns)| (*name, patterns.iter().map(|pattern| (BY_NAME, *pattern)).collect()))
            .collect();
        options.insert("filters", Variant::from(filters));
    }
    match &request.wanted {
        Wanted::OpenFile => {}
        Wanted::OpenFiles => {
            options.insert("multiple", Variant::from(true));
        }
        Wanted::OpenFolder => {
            options.insert("directory", Variant::from(true));
        }
        Wanted::SaveAs(name) => {
            options.insert("current_name", Variant::from(name.as_str()));
        }
    }
    options
}

async fn ask(request: &FileRequest) -> zbus::Result<Vec<String>> {
    let method = match request.wanted {
        Wanted::OpenFile | Wanted::OpenFiles | Wanted::OpenFolder => "OpenFile",
        Wanted::SaveAs(_) => "SaveFile",
    };
    let parent = request.parent.as_deref().unwrap_or_default();
    let question = (parent, request.title, options(request));
    let read = |mut results: HashMap<String, Variant>| {
        let uris = results.remove("uris").ok_or(zbus::Error::InvalidReply)?;
        Vec::<String>::try_from(uris)
    };
    let files = portal::ask((CHOOSER, method), &question, read).await?;
    Ok(files.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_ends_with_a_zero_and_filters_go_by_name() {
        let request = FileRequest {
            title: "Open",
            wanted: Wanted::OpenFiles,
            folder: Some(PathBuf::from("/a")),
            parent: None,
            filters: &[("Text", &["*.txt"])],
        };
        let options = options(&request);
        assert_eq!(options["current_folder"], Variant::from(b"/a\0".to_vec()));
        assert_eq!(options["multiple"], Variant::from(true));
        assert_eq!(options["filters"].value_signature().to_string(), "a(sa(us))");
    }
}
