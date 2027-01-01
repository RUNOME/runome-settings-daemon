//! Tells systemd that a service still answers, so that it starts one again that hangs.

use std::{
    env, io,
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixDatagram},
    },
    thread,
    time::Duration,
};

use tracing::warn;
use zbus::{connection::Builder, fdo::PeerProxy, names::WellKnownName};

/// Where systemd listens, and how long it waits for a sign of life.
const SOCKET_VARIABLE: &str = "NOTIFY_SOCKET";
const TIME_VARIABLE: &str = "WATCHDOG_USEC";
const SIGN_OF_LIFE: &[u8] = b"WATCHDOG=1";
/// How many signs of life fit into the time that systemd waits, so that one may come late.
const SIGNS_IN_TIME: u32 = 3;

/// Returns the address from a variable, where an @ stands for a name that is not a file.
fn address(name: &str) -> io::Result<SocketAddr> {
    match name.strip_prefix('@') {
        Some(name) => SocketAddr::from_abstract_name(name),
        None => SocketAddr::from_pathname(name),
    }
}

/// Returns the pause between two signs of life.
fn pause(microseconds: &str) -> Option<Duration> {
    let wait = Duration::from_micros(microseconds.parse().ok()?);
    Some(wait / SIGNS_IN_TIME).filter(|pause| !pause.is_zero())
}

/// Connects to the service the way other programs do, so that questions fail when it hangs.
async fn connect(name: &WellKnownName<'static>, patience: Duration) -> zbus::Result<PeerProxy<'static>> {
    let bus = Builder::session().method_timeout(patience).build().await?;
    PeerProxy::builder(&bus)
        .destination(name.clone())
        .path("/")
        .build()
        .await
}

/// Reports to systemd for as long as the service answers at its name on the session bus.
///
/// Does nothing when systemd does not watch this program.
pub fn start(name: WellKnownName<'static>) -> io::Result<()> {
    let (Ok(socket), Ok(time)) = (env::var(SOCKET_VARIABLE), env::var(TIME_VARIABLE)) else {
        return Ok(());
    };
    let Some(pause) = pause(&time) else {
        return Ok(());
    };
    let systemd = address(&socket)?;
    let signs = UnixDatagram::unbound()?;
    thread::Builder::new().name("watchdog".to_owned()).spawn(move || {
        let service = match zbus::block_on(connect(&name, pause)) {
            Ok(service) => service,
            Err(error) => {
                warn!(%error, %name, "The service cannot be watched");
                return;
            }
        };
        loop {
            let sent = zbus::block_on(service.ping())
                .map_err(io::Error::other)
                .and_then(|()| signs.send_to_addr(SIGN_OF_LIFE, &systemd));
            if let Err(error) = sent {
                warn!(%error, %name, "The service did not answer itself");
            }
            thread::sleep(pause);
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_signs_of_life_fit_into_the_time() {
        assert_eq!(pause("30000000"), Some(Duration::from_secs(10)));
        assert_eq!(pause("0"), None);
        assert_eq!(pause("soon"), None);
    }

    #[test]
    fn both_kinds_of_addresses_are_understood() {
        let file = address("/run/user/1000/systemd/notify").expect("the path is short");
        assert!(file.as_pathname().is_some());
        let name = address("@notify").expect("the name is short");
        assert_eq!(name.as_abstract_name(), Some(b"notify".as_slice()));
    }
}
