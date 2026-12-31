//! Asks the user for files, in the window that the desktop shows for all programs.

use std::{
    collections::HashMap,
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    sync::mpsc::{Receiver, channel},
    thread,
};

use futures::StreamExt;
use zbus::{Connection, MatchRule, MessageStream, Variant, message, names::OwnedUniqueName};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const CHOOSER: &str = "org.freedesktop.portal.FileChooser";
const REQUEST: &str = "org.freedesktop.portal.Request";
/// Names the request of a connection, which never has two.
const TOKEN: &str = "files";
/// Says that a filter goes by the ends of names and not by kinds.
const BY_NAME: u32 = 0;
const CHOSEN: u32 = 0;
const CANCELLED: u32 = 1;

/// The name of a group of files with the patterns of their names.
pub type Filter = (&'static str, &'static [&'static str]);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wanted {
    OpenFile,
    OpenFiles,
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

/// A question that the user has not answered yet.
#[derive(Debug)]
pub struct FileQuestion {
    answer: Receiver<Answer>,
}

impl FileQuestion {
    /// Opens the window and calls the function once there is an answer.
    pub fn ask(request: FileRequest, wake: impl FnOnce() + Send + 'static) -> Self {
        let (sender, answer) = channel();
        let failed = sender.clone();
        let asking = thread::Builder::new().name("files".to_owned()).spawn(move || {
            let answer = zbus::block_on(ask(&request)).map_err(|error| error.to_string());
            // Nobody waits any more once the window that asked is closed.
            if sender.send(answer).is_ok() {
                wake();
            }
        });
        if let Err(error) = asking
            && failed.send(Err(error.to_string())).is_err()
        {
            tracing::warn!("Nobody waits for the files");
        }
        Self { answer }
    }

    /// Returns the answer once.
    pub fn take_answer(&self) -> Option<Answer> {
        self.answer.try_recv().ok()
    }
}

/// Returns the path that the portal gives to the request of a program.
fn request_path(name: &OwnedUniqueName) -> String {
    let name = name.trim_start_matches(':').replace('.', "_");
    format!("{PORTAL_PATH}/request/{name}/{TOKEN}")
}

fn options(request: &FileRequest) -> HashMap<&'static str, Variant<'_>> {
    let mut options = HashMap::from([("handle_token", Variant::from(TOKEN)), ("modal", Variant::from(true))]);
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
        Wanted::SaveAs(name) => {
            options.insert("current_name", Variant::from(name.as_str()));
        }
    }
    options
}

async fn ask(request: &FileRequest) -> zbus::Result<Vec<String>> {
    let session = Connection::session().await?;
    let name = session.unique_name().ok_or(zbus::Error::InvalidReply)?;
    let rule = MatchRule::builder()
        .msg_type(message::Type::Signal)
        .interface(REQUEST)
        .member("Response")
        .path(request_path(name))
        .build()?;
    // Listening starts before the question, so that no answer can be missed.
    let mut answers = MessageStream::for_match_rule(rule, &session, None).await?;
    let method = match request.wanted {
        Wanted::OpenFile | Wanted::OpenFiles => "OpenFile",
        Wanted::SaveAs(_) => "SaveFile",
    };
    let parent = request.parent.as_deref().unwrap_or_default();
    let question = (parent, request.title, options(request));
    session
        .call_method(Some(PORTAL), PORTAL_PATH, Some(CHOOSER), method, &question)
        .await?;
    let answer = answers.next().await.ok_or(zbus::Error::InvalidReply)??;
    let body = answer.body();
    let (response, mut results): (u32, HashMap<String, Variant>) = body.deserialize()?;
    match response {
        CHOSEN => {
            let uris = results.remove("uris").ok_or(zbus::Error::InvalidReply)?;
            Ok(Vec::<String>::try_from(uris)?)
        }
        CANCELLED => Ok(Vec::new()),
        _ => Err(zbus::Error::Failure("the file window failed".to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_portal_answers_at_a_path_with_the_name_of_the_program() {
        let name = OwnedUniqueName::try_from(":1.42").expect("the name is valid");
        assert_eq!(
            request_path(&name),
            "/org/freedesktop/portal/desktop/request/1_42/files"
        );
    }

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
