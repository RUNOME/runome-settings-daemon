//! Answers what a new Bluetooth device asks for while it is paired.

use std::{
    fmt,
    sync::{Arc, mpsc::Sender},
};

use futures::{
    StreamExt,
    channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded},
};
use zbus::OwnedObjectPath;

/// How many digits people see of a number, so that both devices show the same.
const CODE_DIGITS: usize = 6;

/// What the user has to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairingStep {
    /// Types a text that belongs to the device, such as 0000.
    EnterText,
    /// Types the number that the device shows.
    EnterNumber,
    /// Says whether both devices show the same number.
    Compare(String),
    /// Types this on the device.
    TypeThere(String),
    /// Allows a device that has no codes.
    Allow,
}

/// A step that waits for the user.
#[derive(Debug)]
pub struct PairingQuestion {
    pub step: PairingStep,
    answer: UnboundedSender<Option<String>>,
}

impl PairingQuestion {
    /// Goes on with what the user typed, which is empty for steps without a text.
    pub fn accept(&self, typed: String) {
        self.send(Some(typed));
    }

    pub fn refuse(&self) {
        self.send(None);
    }

    fn send(&self, answer: Option<String>) {
        // A device that gave up already needs no answer.
        self.answer.unbounded_send(answer).unwrap_or_default();
    }
}

/// What a window hears while a device is paired.
#[derive(Debug)]
pub enum PairingEvent {
    Asked(PairingQuestion),
    /// Nothing is left to answer.
    Over,
}

/// Brings questions to the window that started the pairing.
#[derive(Clone)]
pub struct PairingDesk {
    events: Sender<PairingEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl fmt::Debug for PairingDesk {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PairingDesk")
    }
}

impl PairingDesk {
    pub fn new(events: Sender<PairingEvent>, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            events,
            wake: Arc::new(wake),
        }
    }

    pub(super) fn tell(&self, event: PairingEvent) {
        // A window that closed drops the question, which refuses it.
        self.events.send(event).unwrap_or_default();
        (self.wake)();
    }
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
pub(super) enum AgentError {
    Rejected,
}

/// Speaks for the user during one pairing.
pub(super) struct Agent {
    desk: PairingDesk,
    /// Ends the pairing while the device waits for its own keys.
    stop: UnboundedSender<Option<String>>,
}

impl Agent {
    /// Returns the agent with a receiver that hears when the user gives up.
    pub fn new(desk: PairingDesk) -> (Self, UnboundedReceiver<Option<String>>) {
        let (stop, stopped) = unbounded();
        (Self { desk, stop }, stopped)
    }

    async fn ask(&self, step: PairingStep) -> Result<String, AgentError> {
        let (answer, mut answers) = unbounded();
        self.desk.tell(PairingEvent::Asked(PairingQuestion { step, answer }));
        answers.next().await.flatten().ok_or(AgentError::Rejected)
    }

    fn show(&self, code: String) {
        let answer = self.stop.clone();
        let step = PairingStep::TypeThere(code);
        self.desk.tell(PairingEvent::Asked(PairingQuestion { step, answer }));
    }
}

fn code_text(code: u32) -> String {
    format!("{code:0CODE_DIGITS$}")
}

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}

    fn cancel(&self) {
        self.desk.tell(PairingEvent::Over);
    }

    async fn request_pin_code(&self, _device: OwnedObjectPath) -> Result<String, AgentError> {
        self.ask(PairingStep::EnterText).await
    }

    async fn request_passkey(&self, _device: OwnedObjectPath) -> Result<u32, AgentError> {
        let typed = self.ask(PairingStep::EnterNumber).await?;
        typed.trim().parse().map_err(|_| AgentError::Rejected)
    }

    fn display_pin_code(&self, _device: OwnedObjectPath, code: String) {
        self.show(code);
    }

    fn display_passkey(&self, _device: OwnedObjectPath, code: u32, typed_count: u16) {
        // The device repeats the code for every key that is pressed on it.
        if typed_count == 0 {
            self.show(code_text(code));
        }
    }

    async fn request_confirmation(&self, _device: OwnedObjectPath, code: u32) -> Result<(), AgentError> {
        self.ask(PairingStep::Compare(code_text(code))).await.map(drop)
    }

    async fn request_authorization(&self, _device: OwnedObjectPath) -> Result<(), AgentError> {
        self.ask(PairingStep::Allow).await.map(drop)
    }

    fn authorize_service(&self, _device: OwnedObjectPath, _service: String) -> Result<(), AgentError> {
        // Only the device that the user is pairing now can ask this.
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    fn answered(react: impl Fn(PairingQuestion)) -> Result<String, AgentError> {
        let (events, asked) = channel();
        let (agent, _stopped) = Agent::new(PairingDesk::new(events, || {}));
        let ask = agent.ask(PairingStep::EnterText);
        let react = async {
            match asked.recv() {
                Ok(PairingEvent::Asked(question)) => react(question),
                other => panic!("there was no question but {other:?}"),
            }
        };
        zbus::block_on(futures::future::join(ask, react)).0
    }

    #[test]
    fn an_answer_reaches_the_device() {
        let code = answered(|question| question.accept("0000".to_owned()));
        assert_eq!(code.ok().as_deref(), Some("0000"));
    }

    #[test]
    fn a_refused_or_closed_question_refuses_the_device() {
        assert!(answered(|question| question.refuse()).is_err());
        assert!(answered(drop).is_err());
    }

    #[test]
    fn codes_keep_their_zeros() {
        assert_eq!(code_text(42), "000042");
    }
}
