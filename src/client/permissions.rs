//! What programs may do, as remembered by the desktop portal.

use std::collections::HashMap;

use zbus::{Connection, OwnedVariant};

use super::link::{Bus, Service};

const YES: &str = "yes";
const NO: &str = "no";
/// The most and the least a program can learn about the place of the computer.
const EXACT_PLACE: &str = "EXACT";
const NO_PLACE: &str = "NONE";
/// Stands for a place that was never asked for.
const NEVER_USED: &str = "0";
const MISSING_ENTRY: &str = "org.freedesktop.portal.Error.NotFound";

#[zbus::proxy(
    interface = "org.freedesktop.impl.portal.PermissionStore",
    default_service = "org.freedesktop.impl.portal.PermissionStore",
    default_path = "/org/freedesktop/impl/portal/PermissionStore"
)]
trait PermissionStore {
    fn lookup(&self, table: &str, id: &str) -> zbus::Result<(HashMap<String, Vec<String>>, OwnedVariant)>;
    fn set_permission(&self, table: &str, create: bool, id: &str, app: &str, permissions: &[&str]) -> zbus::Result<()>;
    fn delete_permission(&self, table: &str, id: &str, app: &str) -> zbus::Result<()>;
}

/// Something that a program has to ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Camera,
    Location,
    Screenshots,
    Background,
}

impl Access {
    pub const ALL: [Access; 4] = [
        Access::Camera,
        Access::Location,
        Access::Screenshots,
        Access::Background,
    ];

    /// Returns the table and the entry that hold the answers.
    fn entry(self) -> (&'static str, &'static str) {
        match self {
            Access::Camera => ("devices", "camera"),
            Access::Location => ("location", "location"),
            Access::Screenshots => ("screenshot", "screenshot"),
            Access::Background => ("background", "background"),
        }
    }

    /// Reads a stored answer, or none when the user is asked each time.
    fn answer(self, stored: &[String]) -> Option<bool> {
        let word = stored.first()?.as_str();
        match (self, word) {
            (Access::Location, word) => Some(word != NO_PLACE),
            (_, YES) => Some(true),
            (_, NO) => Some(false),
            _ => None,
        }
    }

    fn words(self, is_allowed: bool) -> &'static [&'static str] {
        match (self, is_allowed) {
            (Access::Location, true) => &[EXACT_PLACE, NEVER_USED],
            (Access::Location, false) => &[NO_PLACE, NEVER_USED],
            (_, true) => &[YES],
            (_, false) => &[NO],
        }
    }
}

/// The answer that a program got.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permission {
    pub access: Access,
    /// Empty for programs that do not say who they are.
    pub app_id: String,
    pub is_allowed: bool,
}

#[derive(Clone, Debug)]
pub enum PermissionRequest {
    Set(Permission),
    /// Lets the program ask again.
    Forget(Permission),
}

pub struct Permissions;

impl Service for Permissions {
    const BUS: Bus = Bus::Session;
    const BUS_NAME: &'static str = "org.freedesktop.impl.portal.PermissionStore";
    const WATCHED_PATH: Option<&'static str> = Some("/org/freedesktop/impl/portal/PermissionStore");
    const STARTS_SERVICE: bool = true;
    type State = Vec<Permission>;
    type Request = PermissionRequest;

    async fn read(bus: &Connection) -> zbus::Result<Vec<Permission>> {
        let store = PermissionStoreProxy::new(bus).await?;
        let mut permissions = Vec::new();
        for access in Access::ALL {
            let (table, id) = access.entry();
            let mut answers: Vec<_> = match store.lookup(table, id).await {
                Ok((answers, _)) => answers.into_iter().collect(),
                // Nobody has asked for this yet.
                Err(zbus::Error::MethodError(name, ..)) if name.as_str() == MISSING_ENTRY => continue,
                Err(error) => return Err(error),
            };
            answers.sort();
            permissions.extend(answers.into_iter().filter_map(|(app_id, stored)| {
                Some(Permission {
                    access,
                    app_id,
                    is_allowed: access.answer(&stored)?,
                })
            }));
        }
        Ok(permissions)
    }

    async fn apply(bus: &Connection, request: &PermissionRequest) -> zbus::Result<()> {
        let store = PermissionStoreProxy::new(bus).await?;
        match request {
            PermissionRequest::Set(permission) => {
                let (table, id) = permission.access.entry();
                let words = permission.access.words(permission.is_allowed);
                store.set_permission(table, true, id, &permission.app_id, words).await
            }
            PermissionRequest::Forget(permission) => {
                let (table, id) = permission.access.entry();
                store.delete_permission(table, id, &permission.app_id).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_read_as_they_are_written() {
        for access in Access::ALL {
            for is_allowed in [true, false] {
                let stored: Vec<String> = access.words(is_allowed).iter().map(|word| (*word).to_owned()).collect();
                assert_eq!(access.answer(&stored), Some(is_allowed));
            }
        }
    }

    #[test]
    fn a_program_that_is_asked_each_time_has_no_answer() {
        assert_eq!(Access::Camera.answer(&["ask".to_owned()]), None);
        assert_eq!(Access::Location.answer(&[]), None);
    }

    #[test]
    fn a_rough_place_counts_as_allowed() {
        assert_eq!(Access::Location.answer(&["CITY".to_owned()]), Some(true));
    }
}
