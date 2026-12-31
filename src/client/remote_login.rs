//! The service that lets people log in from other computers through Secure Shell.

use zbus::{Connection, OwnedObjectPath};

use super::link::{Bus, Service};

/// The names that distributions give the service, with the socket that can start it.
const UNITS: [(&str, &str); 2] = [("sshd.service", "sshd.socket"), ("ssh.service", "ssh.socket")];
/// Takes the place of a job that is in the way.
const REPLACE: &str = "replace";

/// A name, a file and a target of a change to the files of the services.
type FileChange = (String, String, String);

#[zbus::proxy(
    interface = "org.freedesktop.systemd1.Manager",
    default_service = "org.freedesktop.systemd1",
    default_path = "/org/freedesktop/systemd1"
)]
trait Manager {
    fn get_unit_file_state(&self, file: &str) -> zbus::Result<String>;
    fn load_unit(&self, name: &str) -> zbus::Result<OwnedObjectPath>;
    #[zbus(allow_interactive_auth)]
    fn enable_unit_files(
        &self,
        files: &[&str],
        is_until_restart: bool,
        is_forced: bool,
    ) -> zbus::Result<(bool, Vec<FileChange>)>;
    #[zbus(allow_interactive_auth)]
    fn disable_unit_files(&self, files: &[&str], is_until_restart: bool) -> zbus::Result<Vec<FileChange>>;
    #[zbus(allow_interactive_auth)]
    fn reload(&self) -> zbus::Result<()>;
    #[zbus(allow_interactive_auth)]
    fn start_unit(&self, name: &str, mode: &str) -> zbus::Result<OwnedObjectPath>;
    #[zbus(allow_interactive_auth)]
    fn stop_unit(&self, name: &str, mode: &str) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(
    interface = "org.freedesktop.systemd1.Unit",
    default_service = "org.freedesktop.systemd1"
)]
trait Unit {
    #[zbus(property(emits_changed_signal = "false"))]
    fn active_state(&self) -> zbus::Result<String>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteLoginState {
    /// The parts of the service that this computer has, with the one to start first.
    pub units: Vec<String>,
    pub is_on: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum RemoteLoginRequest {
    TurnOn,
    TurnOff,
}

pub struct RemoteLogin;

/// Returns whether a file belongs to the unit itself and is not a second name or blocked.
fn can_be_switched(file_state: &str) -> bool {
    matches!(
        file_state,
        "enabled" | "enabled-runtime" | "disabled" | "indirect" | "static"
    )
}

fn is_running(active_state: &str) -> bool {
    matches!(active_state, "active" | "activating" | "reloading")
}

/// Returns the parts of the first service that is installed.
async fn installed_units(manager: &ManagerProxy<'_>) -> Vec<String> {
    for (service, socket) in UNITS {
        let mut units = Vec::new();
        for name in [service, socket] {
            // A unit without a file gives an error, which only means that it is not installed.
            let file_state = manager.get_unit_file_state(name).await.unwrap_or_default();
            if can_be_switched(&file_state) {
                units.push(name.to_owned());
            }
        }
        if units.first().is_some_and(|unit| unit == service) {
            return units;
        }
    }
    Vec::new()
}

impl Service for RemoteLogin {
    const BUS: Bus = Bus::Computer;
    const BUS_NAME: &'static str = "org.freedesktop.systemd1";
    const WATCHED_PATH: Option<&'static str> = Some("/org/freedesktop/systemd1");
    type State = RemoteLoginState;
    type Request = RemoteLoginRequest;

    async fn read(bus: &Connection) -> zbus::Result<RemoteLoginState> {
        let manager = ManagerProxy::new(bus).await?;
        let units = installed_units(&manager).await;
        let mut is_on = false;
        for name in &units {
            let path = manager.load_unit(name).await?;
            let unit = UnitProxy::builder(bus).path(path).build().await?;
            is_on |= is_running(&unit.active_state().await?);
        }
        Ok(RemoteLoginState { units, is_on })
    }

    /// Changes the files first, because that permission covers the other steps and the user is asked once.
    async fn apply(bus: &Connection, request: &RemoteLoginRequest) -> zbus::Result<()> {
        let manager = ManagerProxy::new(bus).await?;
        let units = installed_units(&manager).await;
        let names: Vec<&str> = units.iter().map(String::as_str).collect();
        let Some(service) = names.first().copied() else {
            return Err(zbus::Error::Failure("Secure Shell is not installed".to_owned()));
        };
        match request {
            RemoteLoginRequest::TurnOn => {
                manager.enable_unit_files(&[service], false, false).await?;
                manager.reload().await?;
                manager.start_unit(service, REPLACE).await?;
            }
            RemoteLoginRequest::TurnOff => {
                manager.disable_unit_files(&names, false).await?;
                manager.reload().await?;
                // The socket goes first, since it would start the service again.
                for name in names.iter().rev() {
                    manager.stop_unit(name, REPLACE).await?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_names_and_blocked_units_are_left_alone() {
        for state in ["enabled", "disabled", "indirect"] {
            assert!(can_be_switched(state), "{state}");
        }
        for state in ["", "alias", "masked", "bad", "not-found"] {
            assert!(!can_be_switched(state), "{state}");
        }
    }

    #[test]
    fn a_service_that_starts_counts_as_running() {
        assert!(is_running("active") && is_running("activating"));
        assert!(!is_running("inactive") && !is_running("deactivating") && !is_running("failed"));
    }
}
