//! The people who use the computer, as managed by AccountsService.

use std::{fmt, fs, os::unix::fs::MetadataExt};

use sha_crypt::{PasswordHasher, ShaCrypt};
use zbus::{Connection, OwnedObjectPath};

use super::link::{Bus, Service};

const NORMAL_ACCOUNT: i32 = 0;
const ADMIN_ACCOUNT: i32 = 1;

#[zbus::proxy(
    interface = "org.freedesktop.Accounts",
    default_service = "org.freedesktop.Accounts",
    default_path = "/org/freedesktop/Accounts"
)]
trait Accounts {
    fn list_cached_users(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    fn create_user(&self, login: &str, name: &str, kind: i32) -> zbus::Result<OwnedObjectPath>;
    fn delete_user(&self, uid: i64, removes_files: bool) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.freedesktop.Accounts.User",
    default_service = "org.freedesktop.Accounts"
)]
trait Account {
    #[zbus(property(emits_changed_signal = "false"))]
    fn uid(&self) -> zbus::Result<u64>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn user_name(&self) -> zbus::Result<String>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn real_name(&self) -> zbus::Result<String>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn account_type(&self) -> zbus::Result<i32>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn system_account(&self) -> zbus::Result<bool>;
    #[zbus(name = "SetRealName")]
    fn change_real_name(&self, name: &str) -> zbus::Result<()>;
    #[zbus(name = "SetAccountType")]
    fn change_account_type(&self, kind: i32) -> zbus::Result<()>;
    #[zbus(name = "SetIconFile")]
    fn change_icon_file(&self, file: &str) -> zbus::Result<()>;
    #[zbus(name = "SetPassword")]
    fn change_password(&self, hash: &str, hint: &str) -> zbus::Result<()>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    path: OwnedObjectPath,
    uid: u64,
    /// The short name for signing in.
    pub login: String,
    pub name: String,
    pub is_admin: bool,
    /// Whether this is the user who runs this program.
    pub is_self: bool,
}

impl User {
    /// Returns the name people know the user by.
    pub fn shown_name(&self) -> &str {
        if self.name.is_empty() { &self.login } else { &self.name }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct NewUser {
    pub login: String,
    pub name: String,
    pub password: String,
    pub is_admin: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub enum UsersRequest {
    Rename(User, String),
    SetAdmin(User, bool),
    SetPicture(User, String),
    SetPassword(User, String),
    Create(NewUser),
    /// Removes a user, with or without the files.
    Delete(User, bool),
}

// Requests are written to the log when they fail, where a password must never appear.
impl fmt::Debug for UsersRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UsersRequest::Rename(user, _) => write!(formatter, "Rename({})", user.login),
            UsersRequest::SetAdmin(user, is_admin) => write!(formatter, "SetAdmin({}, {is_admin})", user.login),
            UsersRequest::SetPicture(user, _) => write!(formatter, "SetPicture({})", user.login),
            UsersRequest::SetPassword(user, _) => write!(formatter, "SetPassword({})", user.login),
            UsersRequest::Create(new) => write!(formatter, "Create({})", new.login),
            UsersRequest::Delete(user, _) => write!(formatter, "Delete({})", user.login),
        }
    }
}

pub struct Users;

/// Returns the number of the user who runs this program.
fn own_uid() -> Option<u64> {
    fs::metadata("/proc/self").ok().map(|process| u64::from(process.uid()))
}

/// Turns a password into the form that the computer keeps.
fn hashed(password: &str) -> zbus::Result<String> {
    let hash = ShaCrypt::SHA512.hash_password(password.as_bytes());
    let hash = hash.map_err(|error| zbus::Error::Failure(format!("The password cannot be used: {error}.")))?;
    Ok(hash.to_string())
}

async fn account<'a>(bus: &Connection, path: &'a OwnedObjectPath) -> zbus::Result<AccountProxy<'a>> {
    AccountProxy::builder(bus).path(path).build().await
}

async fn read_user(bus: &Connection, path: OwnedObjectPath, own_uid: Option<u64>) -> zbus::Result<Option<User>> {
    let account = account(bus, &path).await?;
    if account.system_account().await? {
        return Ok(None);
    }
    let uid = account.uid().await?;
    Ok(Some(User {
        uid,
        login: account.user_name().await?,
        name: account.real_name().await?,
        is_admin: account.account_type().await? == ADMIN_ACCOUNT,
        is_self: own_uid == Some(uid),
        path,
    }))
}

fn kind_of(is_admin: bool) -> i32 {
    if is_admin { ADMIN_ACCOUNT } else { NORMAL_ACCOUNT }
}

impl Service for Users {
    const BUS: Bus = Bus::Computer;
    const BUS_NAME: &'static str = "org.freedesktop.Accounts";
    const WATCHED_PATH: Option<&'static str> = None;
    const STARTS_SERVICE: bool = true;
    /// Everybody who can sign in, starting with the user who runs this program.
    type State = Vec<User>;
    type Request = UsersRequest;

    async fn read(bus: &Connection) -> zbus::Result<Vec<User>> {
        let own_uid = own_uid();
        let mut users = Vec::new();
        for path in AccountsProxy::new(bus).await?.list_cached_users().await? {
            users.extend(read_user(bus, path, own_uid).await?);
        }
        users.sort_by_key(|user| (!user.is_self, user.shown_name().to_lowercase()));
        Ok(users)
    }

    async fn apply(bus: &Connection, request: &UsersRequest) -> zbus::Result<()> {
        match request {
            UsersRequest::Rename(user, name) => account(bus, &user.path).await?.change_real_name(name).await,
            UsersRequest::SetAdmin(user, is_admin) => {
                let account = account(bus, &user.path).await?;
                account.change_account_type(kind_of(*is_admin)).await
            }
            UsersRequest::SetPicture(user, file) => account(bus, &user.path).await?.change_icon_file(file).await,
            UsersRequest::SetPassword(user, password) => {
                let account = account(bus, &user.path).await?;
                account.change_password(&hashed(password)?, "").await
            }
            UsersRequest::Create(new) => {
                // A password that cannot be used must not leave a user without one.
                let hash = hashed(&new.password)?;
                let accounts = AccountsProxy::new(bus).await?;
                let path = accounts
                    .create_user(&new.login, &new.name, kind_of(new.is_admin))
                    .await?;
                account(bus, &path).await?.change_password(&hash, "").await
            }
            UsersRequest::Delete(user, removes_files) => {
                let uid = i64::try_from(user.uid).map_err(|error| zbus::Error::Failure(error.to_string()))?;
                AccountsProxy::new(bus).await?.delete_user(uid, *removes_files).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use sha_crypt::PasswordVerifier;

    use super::*;

    #[test]
    fn passwords_are_kept_the_way_the_computer_expects() {
        let hash = hashed("right horse").expect("the password can be used");
        assert!(hash.starts_with("$6$"));
        assert!(ShaCrypt::SHA512.verify_password(b"right horse", hash.as_str()).is_ok());
        assert!(ShaCrypt::SHA512.verify_password(b"wrong horse", hash.as_str()).is_err());
        assert_ne!(hash, hashed("right horse").expect("the password can be used"));
    }

    #[test]
    fn passwords_stay_out_of_the_log() {
        let request = UsersRequest::Create(NewUser {
            login: "ada".to_owned(),
            name: String::new(),
            password: "secret".to_owned(),
            is_admin: false,
        });
        assert_eq!(format!("{request:?}"), "Create(ada)");
    }
}
