//! Follows a service on a message bus and passes on what the user wants from it.

use std::{
    future::Future,
    io,
    num::NonZeroUsize,
    sync::mpsc::{Receiver, Sender, channel},
    thread,
};

use futures::{
    FutureExt, StreamExt,
    channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded},
    stream::select_all,
};
use tracing::{debug, warn};
use zbus::{Connection, MatchRule, MessageStream, fdo::DBusProxy, message::Type};

/// Who a service works for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bus {
    /// All users of the computer.
    Computer,
    /// The user who is logged in.
    Session,
}

/// A program that keeps some state and changes it on request.
pub trait Service: 'static {
    const BUS: Bus;
    const BUS_NAME: &'static str;
    /// The object whose signals mean that something changed, or none for every object.
    const WATCHED_PATH: Option<&'static str>;
    /// Whether the service is started when it does not run yet.
    const STARTS_SERVICE: bool = false;
    /// What is known about the service, where the default means that it is missing.
    type State: Clone + Default + PartialEq + Send;
    type Request: Send + std::fmt::Debug;

    fn read(bus: &Connection) -> impl Future<Output = zbus::Result<Self::State>>;
    fn apply(bus: &Connection, request: &Self::Request) -> impl Future<Output = zbus::Result<()>>;
}

/// What the thread that talks to a service reports.
enum Report<T> {
    State(T),
    /// Why the service refused a change.
    Problem(String),
    /// How many requests are finished since the last report.
    Finished(usize),
}

pub struct ServiceLink<S: Service> {
    state: S::State,
    problem: Option<String>,
    /// How many requests are not finished.
    waiting: usize,
    reports: Receiver<Report<S::State>>,
    requests: UnboundedSender<S::Request>,
}

impl<S: Service> ServiceLink<S> {
    pub fn start(wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (sender, reports) = channel();
        let (requests, received) = unbounded();
        thread::Builder::new()
            .name(S::BUS_NAME.rsplit('.').next().unwrap_or_default().to_owned())
            .spawn(move || {
                let followed = zbus::block_on(async {
                    let bus = match S::BUS {
                        Bus::Computer => Connection::system().await?,
                        Bus::Session => Connection::session().await?,
                    };
                    follow::<S>(&bus, received, &sender, wake).await
                });
                if let Err(error) = followed {
                    warn!(%error, service = S::BUS_NAME, "A service is not followed");
                }
            })?;
        Ok(Self {
            state: S::State::default(),
            problem: None,
            waiting: 0,
            reports,
            requests,
        })
    }

    pub fn state(&self) -> &S::State {
        &self.state
    }

    /// Takes in the last change.
    pub fn refresh(&mut self) {
        self.has_changed();
    }

    /// Takes in the last change and returns whether there was one.
    pub fn has_changed(&mut self) -> bool {
        let mut has_changed = false;
        for report in self.reports.try_iter() {
            match report {
                Report::State(state) => {
                    self.state = state;
                    has_changed = true;
                }
                Report::Problem(problem) => self.problem = Some(problem),
                Report::Finished(count) => self.waiting = self.waiting.saturating_sub(count),
            }
        }
        has_changed
    }

    /// Returns once why the service refused the last change.
    pub fn take_problem(&mut self) -> Option<String> {
        self.problem.take()
    }

    /// Returns whether the service still works on a request.
    pub fn is_busy(&self) -> bool {
        self.waiting > 0
    }

    pub fn request(&mut self, request: S::Request) {
        if self.requests.unbounded_send(request).is_err() {
            warn!(service = S::BUS_NAME, "The service cannot be reached");
            return;
        }
        self.waiting += 1;
    }
}

enum Event<R> {
    Changed,
    Request(R),
}

/// Returns the words of an error without the names programs use for it.
fn explain(error: zbus::Error) -> String {
    match error {
        zbus::Error::MethodError(_, Some(text), _) | zbus::Error::Failure(text) => text,
        other => other.to_string(),
    }
}

/// Reads the state unless the service does not run, since asking would start it.
async fn read_if_running<S: Service>(bus: &Connection, names: &DBusProxy<'_>) -> zbus::Result<S::State> {
    if !names.name_has_owner(S::BUS_NAME.try_into()?).await? {
        return Ok(S::State::default());
    }
    Ok(S::read(bus).await.unwrap_or_else(|error| {
        debug!(%error, service = S::BUS_NAME, "The service gave no answer");
        S::State::default()
    }))
}

async fn follow<S: Service>(
    bus: &Connection,
    requests: UnboundedReceiver<S::Request>,
    reports: &Sender<Report<S::State>>,
    wake: impl Fn(),
) -> zbus::Result<()> {
    const MAX_WAITING_SIGNALS: NonZeroUsize = NonZeroUsize::new(64).unwrap();
    let mut rule = MatchRule::builder().msg_type(Type::Signal).sender(S::BUS_NAME);
    if let Some(path) = S::WATCHED_PATH {
        rule = rule.path(path);
    }
    let signals = MessageStream::for_match_rule(rule.build()?, bus, Some(MAX_WAITING_SIGNALS)).await?;
    let names = DBusProxy::new(bus).await?;
    let owners = names.receive_name_owner_changed_with_args(&[(0, S::BUS_NAME)]).await?;
    let mut events = select_all([
        signals.map(|_| Event::Changed).boxed(),
        owners.map(|_| Event::Changed).boxed(),
        requests.map(Event::Request).boxed(),
    ]);
    if S::STARTS_SERVICE
        && let Err(error) = names.start_service_by_name(S::BUS_NAME.try_into()?, 0).await
    {
        debug!(%error, service = S::BUS_NAME, "The service is missing");
    }
    let mut last = S::State::default();
    let mut finished = 0;
    loop {
        let state = read_if_running::<S>(bus, &names).await?;
        if state != last {
            last = state.clone();
            if reports.send(Report::State(state)).is_err() {
                return Ok(());
            }
            wake();
        }
        // The answer follows the state it led to, so that both are shown together.
        if finished > 0 {
            if reports.send(Report::Finished(finished)).is_err() {
                return Ok(());
            }
            finished = 0;
            wake();
        }
        let Some(first) = events.next().await else {
            return Ok(());
        };
        // Services report many small changes in a row, which one look at the state covers.
        let waiting = std::iter::from_fn(|| events.next().now_or_never().flatten()).take(MAX_WAITING_SIGNALS.get());
        let arrived: Vec<Event<S::Request>> = std::iter::once(first).chain(waiting).collect();
        for event in arrived {
            let Event::Request(request) = event else {
                continue;
            };
            finished += 1;
            if let Err(error) = S::apply(bus, &request).await {
                warn!(%error, ?request, service = S::BUS_NAME, "The service refused a change");
                if reports.send(Report::Problem(explain(error))).is_err() {
                    return Ok(());
                }
                wake();
            }
        }
    }
}
