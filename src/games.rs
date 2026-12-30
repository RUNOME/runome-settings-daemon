//! Makes the computer run fast while a game asks for it, in the way games know from GameMode.

use std::{
    collections::BTreeSet,
    path::Path,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use futures::{StreamExt, channel::mpsc};
use tracing::{debug, info, warn};
use zbus::{Connection, connection, fdo::DBusProxy};

const NAME: &str = "com.feralinteractive.GameMode";
const PATH: &str = "/com/feralinteractive/GameMode";

/// The answers of GameMode.
const DONE: i32 = 0;
const REFUSED: i32 = -1;
const NO_GAME_RUNS: i32 = 0;
const OTHER_GAME_RUNS: i32 = 1;
const THIS_GAME_RUNS: i32 = 2;

/// How often games are looked for that ended without saying so.
const CHECK_INTERVAL: Duration = Duration::from_secs(5);

#[zbus::proxy(
    interface = "org.freedesktop.UPower.PowerProfiles",
    default_service = "org.freedesktop.UPower.PowerProfiles",
    default_path = "/org/freedesktop/UPower/PowerProfiles"
)]
trait PowerProfiles {
    fn hold_profile(&self, profile: &str, reason: &str, application_id: &str) -> zbus::Result<u32>;
    fn release_profile(&self, cookie: u32) -> zbus::Result<()>;
}

/// The numbers of the processes that are games.
type Games = Mutex<BTreeSet<i32>>;

fn is_running(process: i32) -> bool {
    Path::new("/proc").join(process.to_string()).exists()
}

struct GameMode {
    games: std::sync::Arc<Games>,
    /// Says that there are more or fewer games.
    changes: mpsc::UnboundedSender<()>,
}

impl GameMode {
    fn change(&self, change: impl FnOnce(&mut BTreeSet<i32>) -> bool) -> i32 {
        let has_changed = change(&mut self.games.lock().unwrap_or_else(PoisonError::into_inner));
        if has_changed && self.changes.unbounded_send(()).is_ok() {
            DONE
        } else {
            REFUSED
        }
    }

    fn add(&self, game: i32) -> i32 {
        self.change(|games| is_running(game) && games.insert(game))
    }

    fn status(&self, game: i32) -> i32 {
        let games = self.games.lock().unwrap_or_else(PoisonError::into_inner);
        match (games.is_empty(), games.contains(&game)) {
            (true, _) => NO_GAME_RUNS,
            (false, false) => OTHER_GAME_RUNS,
            (false, true) => THIS_GAME_RUNS,
        }
    }
}

#[zbus::interface(name = "com.feralinteractive.GameMode")]
impl GameMode {
    fn register_game(&self, game: i32) -> i32 {
        self.add(game)
    }

    fn unregister_game(&self, game: i32) -> i32 {
        self.change(|games| games.remove(&game))
    }

    fn query_status(&self, game: i32) -> i32 {
        self.status(game)
    }

    /// Adds a game for another program, such as a launcher.
    #[zbus(name = "RegisterGameByPID")]
    fn register_game_by_pid(&self, _caller: i32, game: i32) -> i32 {
        self.add(game)
    }

    #[zbus(name = "UnregisterGameByPID")]
    fn unregister_game_by_pid(&self, _caller: i32, game: i32) -> i32 {
        self.change(|games| games.remove(&game))
    }

    #[zbus(name = "QueryStatusByPID")]
    fn query_status_by_pid(&self, _caller: i32, game: i32) -> i32 {
        self.status(game)
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn client_count(&self) -> i32 {
        let games = self.games.lock().unwrap_or_else(PoisonError::into_inner);
        i32::try_from(games.len()).unwrap_or(i32::MAX)
    }
}

/// Holds the fast power mode while there are games, on computers that have one.
async fn follow(games: &Games, mut changes: mpsc::UnboundedReceiver<()>) -> zbus::Result<()> {
    let profiles = PowerProfilesProxy::new(&Connection::system().await?).await?;
    let mut held = None;
    while changes.next().await.is_some() {
        let has_games = !games.lock().unwrap_or_else(PoisonError::into_inner).is_empty();
        let result = match (has_games, held.take()) {
            (true, None) => {
                info!("A game runs, so the computer runs fast");
                profiles
                    .hold_profile("performance", "A game is running", "RUNOME")
                    .await
                    .map(|cookie| held = Some(cookie))
            }
            (false, Some(cookie)) => {
                info!("The game ended");
                profiles.release_profile(cookie).await
            }
            (_, before) => {
                held = before;
                Ok(())
            }
        };
        if let Err(error) = result {
            warn!(%error, "The power mode does not follow games");
        }
    }
    Ok(())
}

/// Forgets games that ended, for as long as the session lasts.
fn forget_ended(games: &Games, changes: &mpsc::UnboundedSender<()>) {
    loop {
        std::thread::sleep(CHECK_INTERVAL);
        let mut games = games.lock().unwrap_or_else(PoisonError::into_inner);
        let before = games.len();
        games.retain(|game| is_running(*game));
        if games.len() != before && changes.unbounded_send(()).is_err() {
            return;
        }
    }
}

/// Serves games until the session ends, unless GameMode itself is installed.
pub async fn serve(session: &Connection) -> Result<(), Box<dyn std::error::Error>> {
    let known = DBusProxy::new(session).await?.list_activatable_names().await?;
    if known.iter().any(|name| name.as_str() == NAME) {
        debug!("GameMode is installed and takes care of games");
        return Ok(());
    }
    let games = std::sync::Arc::new(Games::default());
    let (changes, received) = mpsc::unbounded();
    let (watched, sender) = (games.clone(), changes.clone());
    std::thread::Builder::new()
        .name("games".to_owned())
        .spawn(move || forget_ended(&watched, &sender))?;
    let interface = GameMode {
        games: games.clone(),
        changes,
    };
    let _served = connection::Builder::session()
        .serve_at(PATH, interface)
        .name(NAME)
        .build()
        .await?;
    follow(&games, received).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_are_counted_until_they_leave() {
        let (changes, mut received) = mpsc::unbounded();
        let mode = GameMode {
            games: std::sync::Arc::default(),
            changes,
        };
        let game = i32::try_from(std::process::id()).expect("process numbers are small");
        assert_eq!(mode.status(game), NO_GAME_RUNS);
        assert_eq!(mode.add(game), DONE);
        assert_eq!(mode.add(game), REFUSED, "a game counts once");
        assert_eq!(mode.add(-1), REFUSED, "there is no such process");
        assert_eq!((mode.status(game), mode.status(1)), (THIS_GAME_RUNS, OTHER_GAME_RUNS));
        assert_eq!(mode.unregister_game(game), DONE);
        assert_eq!(mode.unregister_game(game), REFUSED);
        assert!(received.try_recv().is_ok() && received.try_recv().is_ok());
        assert!(received.try_recv().is_err(), "only changes are reported");
    }
}
