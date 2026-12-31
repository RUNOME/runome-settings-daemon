//! The wireless networks around the computer, as managed by NetworkManager.

use std::{collections::HashMap, os::unix::ffi::OsStrExt, path::PathBuf, time::Duration};

use futures::{
    StreamExt,
    future::{Either, select},
};
use zbus::{Connection, OwnedObjectPath, Variant};

use super::{
    link::{Bus, Service},
    network::{
        DeviceProxy, KnownConnectionProxy, KnownConnectionsProxy, NO_OBJECT, NetworkManagerProxy, Section,
        WIRELESS_CONNECTION, WIRELESS_DEVICE,
    },
};

/// How long a network may take to accept the computer.
const CONNECT_TIME: Duration = Duration::from_secs(30);
/// Flags that say how a network is protected.
const FLAG_PRIVACY: u32 = 0x1;
const KEY_PASSWORD: u32 = 0x100;
const KEY_ACCOUNT: u32 = 0x200;
const KEY_NEW_PASSWORD: u32 = 0x400;
const KEY_ENCRYPTED_OPEN: u32 = 0x800;
const ACTIVE_STATE_CONNECTED: u32 = 2;
const ACTIVE_STATE_ENDED: u32 = 4;

#[zbus::proxy(
    interface = "org.freedesktop.NetworkManager.Device.Wireless",
    default_service = "org.freedesktop.NetworkManager"
)]
trait WirelessDevice {
    fn get_all_access_points(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    fn request_scan(&self, options: HashMap<&str, Variant<'_>>) -> zbus::Result<()>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn active_access_point(&self) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(
    interface = "org.freedesktop.NetworkManager.AccessPoint",
    default_service = "org.freedesktop.NetworkManager"
)]
trait AccessPoint {
    #[zbus(property(emits_changed_signal = "false"))]
    fn ssid(&self) -> zbus::Result<Vec<u8>>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn strength(&self) -> zbus::Result<u8>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn flags(&self) -> zbus::Result<u32>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn wpa_flags(&self) -> zbus::Result<u32>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn rsn_flags(&self) -> zbus::Result<u32>;
}

#[zbus::proxy(
    interface = "org.freedesktop.NetworkManager.Connection.Active",
    default_service = "org.freedesktop.NetworkManager"
)]
trait StartedConnection {
    #[zbus(property)]
    fn state(&self) -> zbus::Result<u32>;
}

/// What a network asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Protection {
    #[default]
    None,
    /// Traffic is encrypted although there is no password.
    EncryptedOpen,
    Password,
    /// A password that only new devices understand.
    NewPassword,
    /// An account of a company or school.
    Account,
    /// Protection that has been broken for many years.
    Outdated,
}

impl Protection {
    fn new(flags: u32, keys: u32) -> Self {
        let has = |key: u32| keys & key != 0;
        if has(KEY_PASSWORD) {
            Protection::Password
        } else if has(KEY_NEW_PASSWORD) {
            Protection::NewPassword
        } else if has(KEY_ACCOUNT) {
            Protection::Account
        } else if has(KEY_ENCRYPTED_OPEN) {
            Protection::EncryptedOpen
        } else if flags & FLAG_PRIVACY != 0 {
            Protection::Outdated
        } else {
            Protection::None
        }
    }

    pub fn needs_password(self) -> bool {
        matches!(
            self,
            Protection::Password | Protection::NewPassword | Protection::Outdated
        )
    }

    /// Returns whether the user has to enter something to get in.
    pub fn needs_login(self) -> bool {
        self.needs_password() || self == Protection::Account
    }

    /// Returns what NetworkManager calls the way to log in.
    fn key_management(self) -> Option<&'static str> {
        match self {
            Protection::Password => Some("wpa-psk"),
            Protection::NewPassword => Some("sae"),
            Protection::EncryptedOpen => Some("owe"),
            Protection::Account => Some("wpa-eap"),
            // The service calls keys without a login that.
            Protection::Outdated => Some("none"),
            Protection::None => None,
        }
    }
}

/// How the name and password of an account travel inside of the protected part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountMethod {
    Peap,
    Ttls,
}

/// Which networks get to see the password of an account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetworkTrust {
    /// Networks that a known authority vouches for under a domain, such as `example.edu`.
    Domain(String),
    /// Networks with a certificate from a file.
    Certificate(PathBuf),
    /// Every network with the same name, even a false one.
    Anyone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub password: String,
    pub method: AccountMethod,
    pub trust: NetworkTrust,
}

/// What the user enters to join a network.
#[derive(Clone, PartialEq, Eq)]
pub enum Login {
    Password(String),
    Account(Account),
}

type NewSection<'a> = HashMap<&'a str, Variant<'a>>;

/// Describes an account the way the service keeps it.
fn account_section(account: &Account) -> NewSection<'_> {
    let method = match account.method {
        AccountMethod::Peap => "peap",
        AccountMethod::Ttls => "ttls",
    };
    let mut section = HashMap::from([
        ("eap", Variant::from(vec![method])),
        ("identity", Variant::from(account.name.as_str())),
        ("password", Variant::from(account.password.as_str())),
        ("phase2-auth", Variant::from("mschapv2")),
    ]);
    match &account.trust {
        NetworkTrust::Domain(domain) => {
            section.insert("system-ca-certs", Variant::from(true));
            section.insert("domain-suffix-match", Variant::from(domain.as_str()));
        }
        NetworkTrust::Certificate(file) => {
            // The service wants a link that ends with a zero.
            let link = [b"file://", file.as_os_str().as_bytes(), b"\0"].concat();
            section.insert("ca-cert", Variant::from(link));
        }
        NetworkTrust::Anyone => {}
    }
    section
}

/// Describes how a network is protected, with everything that is needed to get in.
fn security_sections<'a>(protection: Protection, login: Option<&'a Login>) -> Vec<(&'a str, NewSection<'a>)> {
    const WRITTEN_KEY: u32 = 1;
    let Some(management) = protection.key_management() else {
        return Vec::new();
    };
    let mut security = HashMap::from([("key-mgmt", Variant::from(management))]);
    let mut sections = Vec::new();
    match login {
        Some(Login::Password(key)) if protection == Protection::Outdated => {
            security.insert("wep-key0", Variant::from(key.as_str()));
            security.insert("wep-key-type", Variant::from(WRITTEN_KEY));
        }
        Some(Login::Password(password)) => {
            security.insert("psk", Variant::from(password.as_str()));
        }
        Some(Login::Account(account)) => sections.push(("802-1x", account_section(account))),
        None => {}
    }
    sections.push(("802-11-wireless-security", security));
    sections
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Network {
    pub name: String,
    ssid: Vec<u8>,
    pub percent: u8,
    pub protection: Protection,
    pub is_connected: bool,
    /// Whether the computer has been in this network before.
    pub is_known: bool,
}

impl Network {
    pub fn symbol(&self) -> &'static str {
        const EXCELLENT: u8 = 80;
        const GOOD: u8 = 55;
        const FAIR: u8 = 30;
        match self.percent {
            EXCELLENT.. => "network-wireless-signal-excellent-symbolic",
            GOOD.. => "network-wireless-signal-good-symbolic",
            FAIR.. => "network-wireless-signal-ok-symbolic",
            _ => "network-wireless-signal-weak-symbolic",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WifiState {
    pub has_card: bool,
    pub is_on: bool,
    /// The network in use first, then known ones, then the strongest.
    pub networks: Vec<Network>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum WifiRequest {
    Power(bool),
    Search,
    /// Joins a network, with a login if it is new and protected.
    Connect(Network, Option<Login>),
    Disconnect,
    Forget(Network),
}

// Requests are written to the log when they fail, where a password must never appear.
impl std::fmt::Debug for WifiRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WifiRequest::Power(is_on) => write!(formatter, "Power({is_on})"),
            WifiRequest::Search => formatter.write_str("Search"),
            WifiRequest::Connect(network, _) => write!(formatter, "Connect({})", network.name),
            WifiRequest::Disconnect => formatter.write_str("Disconnect"),
            WifiRequest::Forget(network) => write!(formatter, "Forget({})", network.name),
        }
    }
}

pub struct Wifi;

/// Returns the first wireless card.
async fn card(bus: &Connection) -> zbus::Result<Option<OwnedObjectPath>> {
    for path in NetworkManagerProxy::new(bus).await?.get_devices().await? {
        let device = DeviceProxy::builder(bus).path(&path).build().await?;
        if device.device_type().await? == WIRELESS_DEVICE {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// Returns the network name in the settings of a known connection.
fn known_ssid(settings: &HashMap<String, Section>) -> Option<Vec<u8>> {
    let ssid = settings.get(WIRELESS_CONNECTION)?.get("ssid")?;
    Vec::<u8>::try_from(ssid.try_clone().ok()?).ok()
}

/// Lists the known wireless connections with their network names.
async fn known_connections(bus: &Connection) -> zbus::Result<Vec<(Vec<u8>, OwnedObjectPath)>> {
    let mut known = Vec::new();
    for path in KnownConnectionsProxy::new(bus).await?.list_connections().await? {
        let connection = KnownConnectionProxy::builder(bus).path(&path).build().await?;
        // Connections of other users cannot be read.
        if let Ok(settings) = connection.get_settings().await
            && let Some(ssid) = known_ssid(&settings)
        {
            known.push((ssid, path));
        }
    }
    Ok(known)
}

/// Keeps the best sender of each network and puts the useful ones first.
fn arrange(mut networks: Vec<Network>) -> Vec<Network> {
    networks.sort_by(|a, b| {
        let rank = |network: &Network| (network.is_connected, network.is_known, network.percent);
        rank(b).cmp(&rank(a)).then_with(|| a.name.cmp(&b.name))
    });
    let mut arranged: Vec<Network> = Vec::new();
    for network in networks {
        if !network.ssid.is_empty() && arranged.iter().all(|other| other.ssid != network.ssid) {
            arranged.push(network);
        }
    }
    arranged
}

async fn read_network(bus: &Connection, path: &OwnedObjectPath) -> zbus::Result<Network> {
    let point = AccessPointProxy::builder(bus).path(path).build().await?;
    let ssid = point.ssid().await?;
    let keys = point.wpa_flags().await? | point.rsn_flags().await?;
    Ok(Network {
        name: String::from_utf8_lossy(&ssid).into_owned(),
        percent: point.strength().await?,
        protection: Protection::new(point.flags().await?, keys),
        ssid,
        is_connected: false,
        is_known: false,
    })
}

async fn read_networks(bus: &Connection, card: &OwnedObjectPath) -> zbus::Result<Vec<Network>> {
    let device = WirelessDeviceProxy::builder(bus).path(card).build().await?;
    let active = device.active_access_point().await?;
    let known = known_connections(bus).await?;
    let mut networks = Vec::new();
    for path in device.get_all_access_points().await? {
        // A sender can go out of reach while the list is read.
        if let Ok(network) = read_network(bus, &path).await {
            networks.push(Network {
                is_connected: path == active,
                is_known: known.iter().any(|(ssid, _)| *ssid == network.ssid),
                ..network
            });
        }
    }
    Ok(arrange(networks))
}

/// Waits until a connection works, and returns whether it does.
async fn is_accepted(bus: &Connection, started: &OwnedObjectPath) -> zbus::Result<bool> {
    let connection = StartedConnectionProxy::builder(bus).path(started).build().await?;
    let mut changes = connection.receive_state_changed().await;
    let follow = async {
        loop {
            // The object is gone when the network refused the computer.
            match connection.state().await {
                Ok(ACTIVE_STATE_CONNECTED) => return true,
                Ok(ACTIVE_STATE_ENDED) | Err(_) => return false,
                Ok(_) => {}
            }
            if changes.next().await.is_none() {
                return false;
            }
        }
    };
    let too_late = async_io::Timer::after(CONNECT_TIME);
    Ok(match select(Box::pin(follow), too_late).await {
        Either::Left((is_accepted, _)) => is_accepted,
        Either::Right(_) => false,
    })
}

async fn connect(bus: &Connection, network: &Network, login: Option<&Login>) -> zbus::Result<()> {
    let refused = |reason: &str| zbus::Error::Failure(format!("“{}” {reason}", network.name));
    let Some(card) = card(bus).await? else {
        return Err(refused("cannot be reached without a wireless card."));
    };
    let manager = NetworkManagerProxy::new(bus).await?;
    let nothing = OwnedObjectPath::try_from(NO_OBJECT)?;
    let known = known_connections(bus).await?;
    let known = known.into_iter().find(|(ssid, _)| *ssid == network.ssid);
    if let (Some((_, path)), None) = (&known, login) {
        let started = manager.activate_connection(path, &card, &nothing).await?;
        return match is_accepted(bus, &started).await? {
            true => Ok(()),
            false => Err(refused("did not accept the computer. The password may have changed.")),
        };
    }
    let mut settings = HashMap::from([
        (
            "connection",
            HashMap::from([
                ("id", Variant::from(network.name.as_str())),
                ("type", Variant::from(WIRELESS_CONNECTION)),
            ]),
        ),
        (
            WIRELESS_CONNECTION,
            HashMap::from([("ssid", Variant::from(network.ssid.as_slice()))]),
        ),
    ]);
    settings.extend(security_sections(network.protection, login));
    let (path, started) = manager.add_and_activate_connection(settings, &card, &nothing).await?;
    let created = KnownConnectionProxy::builder(bus).path(path).build().await?;
    if is_accepted(bus, &started).await? {
        // The new password replaces the one that did not work any more.
        if let Some((_, old)) = known {
            KnownConnectionProxy::builder(bus)
                .path(old)
                .build()
                .await?
                .delete()
                .await?;
        }
        return Ok(());
    }
    created.delete().await?;
    Err(refused(
        "did not accept the computer. Check what you entered and try again.",
    ))
}

impl Service for Wifi {
    const BUS: Bus = Bus::Computer;
    const BUS_NAME: &'static str = "org.freedesktop.NetworkManager";
    const WATCHED_PATH: Option<&'static str> = None;
    type State = WifiState;
    type Request = WifiRequest;

    async fn read(bus: &Connection) -> zbus::Result<WifiState> {
        let manager = NetworkManagerProxy::new(bus).await?;
        let is_on = manager.wireless_hardware_enabled().await? && manager.wireless_enabled().await?;
        let card = card(bus).await?;
        let networks = match &card {
            Some(card) if is_on => read_networks(bus, card).await?,
            _ => Vec::new(),
        };
        Ok(WifiState {
            has_card: card.is_some(),
            is_on,
            networks,
        })
    }

    async fn apply(bus: &Connection, request: &WifiRequest) -> zbus::Result<()> {
        match request {
            WifiRequest::Power(is_on) => {
                let manager = NetworkManagerProxy::new(bus).await?;
                manager.set_wireless_enabled(*is_on).await
            }
            WifiRequest::Search => {
                let Some(card) = card(bus).await? else {
                    return Ok(());
                };
                let device = WirelessDeviceProxy::builder(bus).path(card).build().await?;
                if let Err(error) = device.request_scan(HashMap::new()).await {
                    // The service refuses a search shortly after the last one.
                    tracing::debug!(%error, "There is no new search for networks");
                }
                Ok(())
            }
            WifiRequest::Connect(network, login) => connect(bus, network, login.as_ref()).await,
            WifiRequest::Disconnect => match card(bus).await? {
                Some(card) => DeviceProxy::builder(bus).path(card).build().await?.disconnect().await,
                None => Ok(()),
            },
            WifiRequest::Forget(network) => {
                for (ssid, path) in known_connections(bus).await? {
                    if ssid == network.ssid {
                        KnownConnectionProxy::builder(bus)
                            .path(path)
                            .build()
                            .await?
                            .delete()
                            .await?;
                    }
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(name: &str, percent: u8) -> Network {
        Network {
            name: name.to_owned(),
            ssid: name.as_bytes().to_vec(),
            percent,
            ..Network::default()
        }
    }

    #[test]
    fn each_network_is_listed_once_with_the_useful_ones_first() {
        let known = Network {
            is_known: true,
            ..network("Home", 20)
        };
        let connected = Network {
            is_connected: true,
            ..network("Work", 40)
        };
        let found = vec![
            network("Cafe", 50),
            network("", 99),
            known,
            network("Work", 90),
            network("Cafe", 80),
            connected,
        ];
        let arranged = arrange(found);
        let shown: Vec<_> = arranged
            .iter()
            .map(|found| (found.name.as_str(), found.percent))
            .collect();
        assert_eq!(shown, [("Work", 40), ("Home", 20), ("Cafe", 80)]);
    }

    #[test]
    fn protection_is_recognized() {
        assert_eq!(Protection::new(0, 0), Protection::None);
        assert_eq!(Protection::new(FLAG_PRIVACY, 0), Protection::Outdated);
        assert_eq!(
            Protection::new(FLAG_PRIVACY, KEY_PASSWORD | KEY_NEW_PASSWORD),
            Protection::Password
        );
        assert_eq!(Protection::new(FLAG_PRIVACY, KEY_NEW_PASSWORD), Protection::NewPassword);
        assert_eq!(Protection::new(FLAG_PRIVACY, KEY_ACCOUNT), Protection::Account);
    }

    #[test]
    fn passwords_stay_out_of_the_log() {
        let request = WifiRequest::Connect(network("Home", 1), Some(Login::Password("secret".to_owned())));
        assert_eq!(format!("{request:?}"), "Connect(Home)");
    }

    #[test]
    fn an_account_is_only_shown_to_trusted_networks() {
        let account = |trust| Account {
            name: "ada".to_owned(),
            password: "secret".to_owned(),
            method: AccountMethod::Peap,
            trust,
        };
        let known = account(NetworkTrust::Domain("example.edu".to_owned()));
        let known = account_section(&known);
        assert_eq!(known["system-ca-certs"], Variant::from(true));
        assert_eq!(known["domain-suffix-match"], Variant::from("example.edu"));
        let from_file = account(NetworkTrust::Certificate(PathBuf::from("/ca.pem")));
        let link = Variant::from(b"file:///ca.pem\0".to_vec());
        assert_eq!(account_section(&from_file)["ca-cert"], link);
    }

    #[test]
    fn each_protection_gets_its_own_key() {
        let login = Login::Password("12345".to_owned());
        let keys = |protection| security_sections(protection, Some(&login)).remove(0).1;
        assert!(keys(Protection::Password).contains_key("psk"));
        assert!(keys(Protection::Outdated).contains_key("wep-key0"));
        assert!(security_sections(Protection::None, None).is_empty());
    }
}
