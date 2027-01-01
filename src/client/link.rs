//! Follows a service on a message bus and passes on what the user wants from it.

use std::{
    future::Future,
    io,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::Duration,
};

use async_io::Timer;

use futures::{
    FutureExt, Stream, StreamExt,
    channel::mpsc::{self, UnboundedReceiver, UnboundedSender, unbounded},
    future::{Either, select},
    stream::select_all,
};
use tracing::{debug, warn};
use zbus::{
    Connection, MatchRule, MessageStream,
    fdo::{self, DBusProxy},
    message::Type,
};

/// How long a service may take for an answer that needs nothing from the user.
///
/// A service that hangs is started again before this time is over.
pub(super) const PATIENCE: Duration = Duration::from_secs(40);
/// How long to wait before a service that gave no answer is asked again.
const LOOK_AGAIN: Duration = Duration::from_secs(5);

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

/// Gives up on work that takes too long, so that nobody waits forever for a service that hangs.
pub(super) async fn in_time<T>(patience: Duration, work: impl Future<Output = zbus::Result<T>>) -> zbus::Result<T> {
    match select(Box::pin(work), Timer::after(patience)).await {
        Either::Left((result, _)) => result,
        Either::Right(_) => {
            let error = io::Error::new(io::ErrorKind::TimedOut, "the service does not answer");
            Err(zbus::Error::InputOutput(Arc::new(error)))
        }
    }
}

/// Returns whether a service may be fine again after it is started once more.
pub(super) fn is_without_answer(error: &zbus::Error) -> bool {
    match error {
        zbus::Error::InputOutput(error) => error.kind() == io::ErrorKind::TimedOut,
        other => matches!(
            fdo::Error::from(other.clone()),
            fdo::Error::NoReply(_) | fdo::Error::Timeout(_) | fdo::Error::TimedOut(_)
        ),
    }
}

/// Reads the state unless the service does not run, since asking would start it.
///
/// Returns an error only if the service runs but gives no answer.
async fn read_if_running<S: Service>(bus: &Connection, names: &DBusProxy<'_>) -> zbus::Result<S::State> {
    if !names.name_has_owner(S::BUS_NAME.try_into()?).await? {
        return Ok(S::State::default());
    }
    match in_time(PATIENCE, S::read(bus)).await {
        Err(error) if is_without_answer(&error) => Err(error),
        Err(error) => {
            debug!(%error, service = S::BUS_NAME, "The service refused to answer");
            Ok(S::State::default())
        }
        read => read,
    }
}

/// Waits for the next event, or for as long as a service that gave no answer is left alone.
async fn next_event<R>(events: &mut (impl Stream<Item = Event<R>> + Unpin), is_silent: bool) -> Option<Event<R>> {
    if !is_silent {
        return events.next().await;
    }
    match select(events.next(), Timer::after(LOOK_AGAIN)).await {
        Either::Left((event, _)) => event,
        Either::Right(_) => Some(Event::Changed),
    }
}

/// Notes once that something changed, however many signals say so.
///
/// Its work goes on beside everything else, because a connection with too many signals delivers no answers.
fn note_changes(signals: impl Stream) -> (impl Future<Output = ()>, mpsc::Receiver<()>) {
    /// The channel adds a place for its sender, so one note fits.
    const EXTRA_PLACES: usize = 0;
    let (mut notes, changes) = mpsc::channel(EXTRA_PLACES);
    let take_in = signals.for_each(move |_| {
        // A note that is not read yet stands for this signal too.
        let _ = notes.try_send(());
        std::future::ready(())
    });
    (take_in, changes)
}

/// Works while signals are noted at the same time.
async fn beside<T>(take_in: impl Future<Output = ()>, work: impl Future<Output = T>) -> T {
    match select(Box::pin(work), Box::pin(take_in)).await {
        Either::Left((result, _)) => result,
        Either::Right(((), work)) => work.await,
    }
}

async fn follow<S: Service>(
    bus: &Connection,
    requests: UnboundedReceiver<S::Request>,
    reports: &Sender<Report<S::State>>,
    wake: impl Fn(),
) -> zbus::Result<()> {
    let mut rule = MatchRule::builder().msg_type(Type::Signal).sender(S::BUS_NAME);
    if let Some(path) = S::WATCHED_PATH {
        rule = rule.path(path);
    }
    let signals = MessageStream::for_match_rule(rule.build()?, bus, None).await?;
    let (take_in, changes) = note_changes(signals);
    beside(take_in, work::<S>(bus, changes, requests, reports, wake)).await
}

/// Reads the state after every change and carries out requests.
async fn work<S: Service>(
    bus: &Connection,
    changes: mpsc::Receiver<()>,
    requests: UnboundedReceiver<S::Request>,
    reports: &Sender<Report<S::State>>,
    wake: impl Fn(),
) -> zbus::Result<()> {
    /// How many requests are carried out before their result is read.
    const MAX_REQUESTS_AT_ONCE: usize = 64;
    let names = DBusProxy::new(bus).await?;
    let owners = names.receive_name_owner_changed_with_args(&[(0, S::BUS_NAME)]).await?;
    let mut events = select_all([
        changes.map(|()| Event::Changed).boxed(),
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
        let read = read_if_running::<S>(bus, &names).await;
        let is_silent = read.is_err();
        let state = read.unwrap_or_else(|error| {
            warn!(%error, service = S::BUS_NAME, "The service gave no answer");
            S::State::default()
        });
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
        let Some(first) = next_event(&mut events, is_silent).await else {
            return Ok(());
        };
        // Services report many small changes in a row, which one look at the state covers.
        let waiting = std::iter::from_fn(|| events.next().now_or_never().flatten()).take(MAX_REQUESTS_AT_ONCE);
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

#[cfg(test)]
mod tests {
    use std::{os::unix::net::UnixStream, time::Duration};

    use futures::future::try_join;
    use zbus::{Guid, connection::Builder, fdo::PeerProxy};

    use super::*;

    const INTERFACE: &str = "org.runome.Test";

    async fn ask_after_many_signals() -> zbus::Result<()> {
        const SIGNALS: u32 = 1000;
        let (service, program) = UnixStream::pair()?;
        let service = Builder::unix_stream(service).server(Guid::generate()).p2p().build();
        let program = Builder::unix_stream(program).p2p().build();
        let (service, program) = try_join(service, program).await?;
        // The service answers from here on.
        service.object_server();
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(INTERFACE)
            .build()?;
        let (take_in, mut changes) = note_changes(MessageStream::for_match_rule(rule, &program, None).await?);
        let ask = async {
            for number in 0..SIGNALS {
                service
                    .emit_signal(None::<&str>, "/", INTERFACE, "Changed", &number)
                    .await?;
            }
            PeerProxy::builder(&program)
                .destination(INTERFACE)
                .path("/")
                .build()
                .await?
                .ping()
                .await
        };
        beside(take_in, ask).await?;
        assert_eq!(changes.next().await, Some(()));
        Ok(())
    }

    #[test]
    fn nobody_waits_forever_for_an_answer() {
        let never = in_time(Duration::from_millis(10), std::future::pending::<zbus::Result<()>>());
        let error = zbus::block_on(never).expect_err("the work never ends");
        assert!(is_without_answer(&error));
        assert!(!is_without_answer(&zbus::Error::Failure("no".to_owned())));
    }

    #[test]
    fn a_silent_service_is_asked_again() {
        let mut nothing = futures::stream::pending::<Event<()>>();
        let event = zbus::block_on(next_event(&mut nothing, true));
        assert!(matches!(event, Some(Event::Changed)));
    }

    #[test]
    fn many_signals_do_not_hold_back_an_answer() {
        const PATIENCE: Duration = Duration::from_secs(10);
        let (sender, answers) = channel();
        thread::spawn(move || sender.send(zbus::block_on(ask_after_many_signals())));
        let answer = answers
            .recv_timeout(PATIENCE)
            .expect("the answer arrives in spite of the signals");
        answer.expect("the service answers");
    }
}
