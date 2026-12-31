//! Asks the desktop portal, which shows the window of the desktop for a question.

use std::{
    collections::HashMap,
    sync::mpsc::{Receiver, channel},
    thread,
};

use futures::StreamExt;
use serde::Serialize;
use zbus::{Connection, MatchRule, MessageStream, Type, Variant, message, names::OwnedUniqueName};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const REQUEST: &str = "org.freedesktop.portal.Request";
/// Names the request of a connection, which never has two.
const TOKEN: &str = "runome";
const DONE: u32 = 0;
const CANCELLED: u32 = 1;

/// A question that the user has not answered yet.
#[derive(Debug)]
pub struct Question<T> {
    answer: Receiver<Result<T, String>>,
}

impl<T: Send + 'static> Question<T> {
    /// Asks in the background and calls the function once there is an answer.
    pub(super) fn start(
        name: &str,
        asking: impl Future<Output = zbus::Result<T>> + Send + 'static,
        wake: impl FnOnce() + Send + 'static,
    ) -> Self {
        let (sender, answer) = channel();
        let failed = sender.clone();
        let started = thread::Builder::new().name(name.to_owned()).spawn(move || {
            let answer = zbus::block_on(asking).map_err(|error| error.to_string());
            // Nobody waits any more once the window that asked is closed.
            if sender.send(answer).is_ok() {
                wake();
            }
        });
        if let Err(error) = started
            && failed.send(Err(error.to_string())).is_err()
        {
            tracing::warn!("Nobody waits for the answer");
        }
        Self { answer }
    }

    /// Returns the answer once.
    pub fn take_answer(&self) -> Option<Result<T, String>> {
        self.answer.try_recv().ok()
    }
}

/// Returns the path that the portal gives to the request of a program.
fn request_path(name: &OwnedUniqueName) -> String {
    let name = name.trim_start_matches(':').replace('.', "_");
    format!("{PORTAL_PATH}/request/{name}/{TOKEN}")
}

/// Returns the options that every question has.
pub(super) fn usual_options() -> HashMap<&'static str, Variant<'static>> {
    HashMap::from([("handle_token", Variant::from(TOKEN)), ("modal", Variant::from(true))])
}

/// Calls a method of the portal and reads the answer of the user, or nothing if they changed their mind.
pub(super) async fn ask<T>(
    (interface, method): (&str, &str),
    question: &(impl Serialize + Type),
    read: impl FnOnce(HashMap<String, Variant>) -> zbus::Result<T>,
) -> zbus::Result<Option<T>> {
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
    session
        .call_method(Some(PORTAL), PORTAL_PATH, Some(interface), method, question)
        .await?;
    let answer = answers.next().await.ok_or(zbus::Error::InvalidReply)??;
    let body = answer.body();
    let (response, results): (u32, HashMap<String, Variant>) = body.deserialize()?;
    match response {
        DONE => read(results).map(Some),
        CANCELLED => Ok(None),
        _ => Err(zbus::Error::Failure("the window of the desktop failed".to_owned())),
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
            "/org/freedesktop/portal/desktop/request/1_42/runome"
        );
    }
}
