//! Accounts on the internet, such as of Google or Microsoft, as kept by GNOME Online Accounts.

use std::collections::HashMap;

use zbus::{
    Connection, OwnedObjectPath, OwnedVariant, Variant,
    fdo::{ObjectManagerProxy, PropertiesProxy},
};

use super::link::{Bus, Service};

const ACCOUNT: &str = "org.gnome.OnlineAccounts.Account";
const ROOT_PATH: &str = "/org/gnome/OnlineAccounts";

/// The interface of a part of an account, the property that turns it off and its name.
const PARTS: [(&str, &str, &str); 9] = [
    ("org.gnome.OnlineAccounts.Mail", "MailDisabled", "Mail"),
    ("org.gnome.OnlineAccounts.Calendar", "CalendarDisabled", "Calendar"),
    ("org.gnome.OnlineAccounts.Contacts", "ContactsDisabled", "Contacts"),
    ("org.gnome.OnlineAccounts.Todo", "TodoDisabled", "Tasks"),
    ("org.gnome.OnlineAccounts.Files", "FilesDisabled", "Files"),
    ("org.gnome.OnlineAccounts.Chat", "ChatDisabled", "Chat"),
    ("org.gnome.OnlineAccounts.Photos", "PhotosDisabled", "Photos"),
    ("org.gnome.OnlineAccounts.Printers", "PrintersDisabled", "Printers"),
    (
        "org.gnome.OnlineAccounts.Ticketing",
        "TicketingDisabled",
        "Network Logins",
    ),
];

#[zbus::proxy(
    interface = "org.gnome.OnlineAccounts.Account",
    default_service = "org.gnome.OnlineAccounts"
)]
trait Account {
    fn remove(&self) -> zbus::Result<()>;
}

/// Something that an account offers, such as mail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountPart {
    pub name: &'static str,
    property: &'static str,
    pub is_on: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OnlineAccount {
    path: OwnedObjectPath,
    /// Such as an address.
    pub name: String,
    /// The company the account is from.
    pub provider: String,
    /// Whether the user has to sign in again.
    pub needs_attention: bool,
    pub parts: Vec<AccountPart>,
}

/// What is known about the accounts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountsState {
    /// Whether the service for accounts is there.
    pub is_available: bool,
    pub accounts: Vec<OnlineAccount>,
}

#[derive(Clone, Debug)]
pub enum AccountsRequest {
    SetPart(OnlineAccount, AccountPart, bool),
    Remove(OnlineAccount),
}

pub struct OnlineAccounts;

type Interfaces = HashMap<String, HashMap<String, OwnedVariant>>;

fn read_account(path: OwnedObjectPath, interfaces: &Interfaces) -> Option<OnlineAccount> {
    let properties = interfaces.get(ACCOUNT)?;
    let text = |name: &str| properties.get(name)?.downcast_ref::<String>().ok();
    let flag = |name: &str| properties.get(name)?.downcast_ref::<bool>().ok();
    let part = |(interface, property, name): &(&str, &'static str, &'static str)| {
        let is_on = interfaces.contains_key(*interface);
        // A part that is off has no interface, and one that the company does not offer has neither.
        (is_on || flag(property) == Some(true)).then_some(AccountPart { name, property, is_on })
    };
    Some(OnlineAccount {
        path,
        name: text("PresentationIdentity").or_else(|| text("Identity"))?,
        provider: text("ProviderName").unwrap_or_default(),
        needs_attention: flag("AttentionNeeded").unwrap_or_default(),
        parts: PARTS.iter().filter_map(part).collect(),
    })
}

impl Service for OnlineAccounts {
    const BUS: Bus = Bus::Session;
    const BUS_NAME: &'static str = "org.gnome.OnlineAccounts";
    const WATCHED_PATH: Option<&'static str> = None;
    const STARTS_SERVICE: bool = true;
    type State = AccountsState;
    type Request = AccountsRequest;

    async fn read(bus: &Connection) -> zbus::Result<AccountsState> {
        let manager = ObjectManagerProxy::builder(bus)
            .destination(Self::BUS_NAME)
            .path(ROOT_PATH)
            .build()
            .await?;
        let objects = manager.get_managed_objects().await?.into_iter();
        let mut accounts: Vec<_> = objects
            .filter_map(|(path, interfaces)| {
                let named = interfaces.into_iter().map(|(name, values)| (name.to_string(), values));
                read_account(path, &named.collect())
            })
            .collect();
        accounts.sort_by_key(|account| (account.provider.to_lowercase(), account.name.to_lowercase()));
        Ok(AccountsState {
            is_available: true,
            accounts,
        })
    }

    async fn apply(bus: &Connection, request: &AccountsRequest) -> zbus::Result<()> {
        match request {
            AccountsRequest::SetPart(account, part, is_on) => {
                let properties = PropertiesProxy::builder(bus)
                    .destination(Self::BUS_NAME)
                    .path(&account.path)
                    .build()
                    .await?;
                let is_off = Variant::from(!is_on);
                Ok(properties.set(ACCOUNT.try_into()?, part.property, &is_off).await?)
            }
            AccountsRequest::Remove(account) => {
                let proxy = AccountProxy::builder(bus).path(&account.path).build().await?;
                proxy.remove().await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(value: impl Into<Variant<'static>>) -> OwnedVariant {
        OwnedVariant::try_from(value.into()).expect("the value has no files")
    }

    #[test]
    fn parts_are_listed_when_they_are_on_or_turned_off() {
        let account = HashMap::from([
            ("PresentationIdentity".to_owned(), value("amy@example.org")),
            ("ProviderName".to_owned(), value("Example")),
            ("AttentionNeeded".to_owned(), value(true)),
            ("MailDisabled".to_owned(), value(false)),
            ("CalendarDisabled".to_owned(), value(true)),
            ("FilesDisabled".to_owned(), value(false)),
        ]);
        let interfaces = HashMap::from([
            (ACCOUNT.to_owned(), account),
            ("org.gnome.OnlineAccounts.Mail".to_owned(), HashMap::new()),
        ]);
        let account = read_account(OwnedObjectPath::default(), &interfaces).expect("it is an account");
        let parts: Vec<_> = account.parts.iter().map(|part| (part.name, part.is_on)).collect();
        assert_eq!(parts, [("Mail", true), ("Calendar", false)]);
        assert_eq!(
            (account.name.as_str(), account.needs_attention),
            ("amy@example.org", true)
        );
        assert_eq!(read_account(OwnedObjectPath::default(), &HashMap::new()), None);
    }
}
