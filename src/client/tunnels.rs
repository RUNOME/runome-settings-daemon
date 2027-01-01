//! Private networks that are reached through another one, as managed by NetworkManager.

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use rtk::programs::output_within;
use tracing::debug;
use zbus::{Connection, OwnedObjectPath, OwnedVariant, Variant};

use super::{
    link::{Bus, Service},
    network::{
        KnownConnectionProxy, KnownConnectionsProxy, NO_OBJECT, NetworkManagerProxy, Section, UsedConnectionProxy,
    },
    wireguard::{Address, WireGuard},
};

const WIREGUARD: &str = "wireguard";
const PLUGIN: &str = "vpn";
/// Where the files of plugins for other kinds of tunnels are.
const PLUGIN_FOLDERS: [&str; 2] = ["/usr/lib/NetworkManager/VPN", "/etc/NetworkManager/VPN"];
/// Bigger files hold no settings of a tunnel.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tunnel {
    path: OwnedObjectPath,
    /// The running connection.
    active: Option<OwnedObjectPath>,
    pub name: String,
    /// Whether it is switched on together with the network.
    pub is_automatic: bool,
}

impl Tunnel {
    pub fn is_on(&self) -> bool {
        self.active.is_some()
    }
}

#[derive(Clone, Debug)]
pub enum TunnelRequest {
    Switch(Tunnel, bool),
    Add(Box<WireGuard>),
    /// Reads a file that a company or a server gave out.
    Import(PathBuf),
    /// Gives a tunnel another name and says whether it starts on its own.
    Change(Tunnel, String, bool),
    Remove(Tunnel),
}

pub struct Tunnels;

pub(super) fn text(section: &Section, name: &str) -> Option<String> {
    section.get(name)?.downcast_ref::<String>().ok()
}

pub(super) fn is_automatic(about: &Section) -> bool {
    let value = about.get("autoconnect").and_then(|value| value.downcast_ref().ok());
    value.unwrap_or(true)
}

async fn read_tunnels(bus: &Connection) -> zbus::Result<Vec<Tunnel>> {
    let mut running = HashMap::new();
    for path in NetworkManagerProxy::new(bus).await?.active_connections().await? {
        let active = UsedConnectionProxy::builder(bus).path(&path).build().await?;
        // A connection can end while the list is read.
        if let Ok(connection) = active.connection().await {
            running.insert(connection, path);
        }
    }
    let mut tunnels = Vec::new();
    for path in KnownConnectionsProxy::new(bus).await?.list_connections().await? {
        let connection = KnownConnectionProxy::builder(bus).path(&path).build().await?;
        // Connections of other users cannot be read.
        let settings = match connection.get_settings().await {
            Ok(settings) => settings,
            Err(error) => {
                debug!(%error, %path, "A connection is not shown");
                continue;
            }
        };
        let Some(about) = settings.get("connection") else {
            continue;
        };
        if text(about, "type").is_some_and(|kind| [WIREGUARD, PLUGIN].contains(&kind.as_str())) {
            tunnels.push(Tunnel {
                active: running.get(&path).cloned(),
                name: text(about, "id").unwrap_or_default(),
                is_automatic: is_automatic(about),
                path,
            });
        }
    }
    tunnels.sort_by_key(|tunnel| tunnel.name.to_lowercase());
    Ok(tunnels)
}

type NewSection<'a> = HashMap<&'a str, Variant<'a>>;

/// Describes the addresses of one family the way the service keeps them.
fn address_section<'a>(tunnel: &'a WireGuard, is_of_family: fn(&Address) -> bool) -> NewSection<'a> {
    let addresses: Vec<_> = tunnel
        .addresses
        .iter()
        .filter(|address| is_of_family(address))
        .collect();
    if addresses.is_empty() {
        return HashMap::from([("method", Variant::from("disabled"))]);
    }
    let entries: Vec<NewSection> = addresses
        .iter()
        .map(|address| {
            HashMap::from([
                ("address", Variant::from(address.ip.to_string())),
                ("prefix", Variant::from(address.prefix_bits)),
            ])
        })
        .collect();
    let mut section = HashMap::from([
        ("method", Variant::from("manual")),
        ("address-data", Variant::from(entries)),
    ]);
    let is_ipv6 = addresses[0].ip.is_ipv6();
    let servers = tunnel.name_servers.iter().filter(|server| server.is_ipv6() == is_ipv6);
    let servers: Vec<String> = servers.map(ToString::to_string).collect();
    if !servers.is_empty() {
        section.insert("dns-data", Variant::from(servers));
        section.insert("dns-search", Variant::from(tunnel.name_server_domains()));
    }
    section
}

fn peer_sections(tunnel: &WireGuard) -> Vec<NewSection<'_>> {
    const KEPT_IN_FILE: u32 = 0;
    let peers = tunnel.peers.iter().map(|peer| {
        let mut section = HashMap::from([
            ("public-key", Variant::from(peer.public_key.as_str())),
            ("allowed-ips", Variant::from(peer.allowed.clone())),
        ]);
        if !peer.endpoint.is_empty() {
            section.insert("endpoint", Variant::from(peer.endpoint.as_str()));
        }
        if !peer.shared_key.is_empty() {
            section.insert("preshared-key", Variant::from(peer.shared_key.as_str()));
            section.insert("preshared-key-flags", Variant::from(KEPT_IN_FILE));
        }
        if peer.keepalive_seconds > 0 {
            section.insert("persistent-keepalive", Variant::from(peer.keepalive_seconds));
        }
        section
    });
    peers.collect()
}

fn new_settings<'a>(tunnel: &'a WireGuard, device: &'a str) -> HashMap<&'a str, NewSection<'a>> {
    let mut keys = HashMap::from([
        ("private-key", Variant::from(tunnel.private_key.as_str())),
        ("peers", Variant::from(peer_sections(tunnel))),
    ]);
    if tunnel.mtu_bytes > 0 {
        keys.insert("mtu", Variant::from(tunnel.mtu_bytes));
    }
    if tunnel.listen_port > 0 {
        keys.insert("listen-port", Variant::from(u32::from(tunnel.listen_port)));
    }
    let about = HashMap::from([
        ("id", Variant::from(tunnel.name.as_str())),
        ("type", Variant::from(WIREGUARD)),
        ("interface-name", Variant::from(device)),
        // The user decides when all traffic goes another way.
        ("autoconnect", Variant::from(false)),
    ]);
    HashMap::from([
        ("connection", about),
        (WIREGUARD, keys),
        ("ipv4", address_section(tunnel, |address| address.ip.is_ipv4())),
        ("ipv6", address_section(tunnel, |address| address.ip.is_ipv6())),
    ])
}

/// Returns the first name for a network device that nothing uses.
async fn free_device_name(bus: &Connection) -> zbus::Result<String> {
    let mut used = Vec::new();
    for path in KnownConnectionsProxy::new(bus).await?.list_connections().await? {
        let connection = KnownConnectionProxy::builder(bus).path(&path).build().await?;
        let settings = connection.get_settings().await.unwrap_or_default();
        used.extend(
            settings
                .get("connection")
                .and_then(|about| text(about, "interface-name")),
        );
    }
    let mut names = (0..).map(|number| format!("wg{number}"));
    let is_free = |name: &String| !used.contains(name) && !Path::new("/sys/class/net").join(name).exists();
    Ok(names.find(is_free).unwrap_or_default())
}

async fn add(bus: &Connection, tunnel: &WireGuard) -> zbus::Result<()> {
    let device = free_device_name(bus).await?;
    let known = KnownConnectionsProxy::new(bus).await?;
    known.add_connection(new_settings(tunnel, &device)).await.map(drop)
}

/// Lists the kinds of tunnels that plugins add, such as `openvpn`.
fn plugin_kinds() -> Vec<String> {
    let files = PLUGIN_FOLDERS
        .iter()
        .filter_map(|folder| fs::read_dir(folder).ok())
        .flatten()
        .flatten();
    let mut kinds = Vec::new();
    for file in files
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ending| ending == "name"))
    {
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        kinds.extend(
            text.lines()
                .find_map(|line| line.strip_prefix("name="))
                .map(str::to_owned),
        );
    }
    kinds
}

fn read_file(file: &Path) -> io::Result<String> {
    if fs::metadata(file)?.len() > MAX_FILE_BYTES {
        return Err(io::Error::other("the file is too big"));
    }
    fs::read_to_string(file)
}

/// Lets a plugin read a file of its own kind.
fn import_with_plugin(file: &Path) -> zbus::Result<()> {
    let failure = |text: String| zbus::Error::Failure(text);
    let kinds = plugin_kinds();
    if kinds.is_empty() {
        return Err(failure(
            "This is no WireGuard file. Other kinds need a plugin of NetworkManager, such as networkmanager-openvpn."
                .to_owned(),
        ));
    }
    const LIMIT: Duration = Duration::from_secs(30);
    let mut problem = String::new();
    for kind in kinds {
        let mut command = Command::new("nmcli");
        command.args(["connection", "import", "type", &kind, "file"]).arg(file);
        match output_within(&mut command, "", LIMIT) {
            Ok(output) if output.status.success() => return Ok(()),
            Ok(output) => problem = String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            Err(error) => problem = format!("nmcli cannot be started: {error}"),
        }
    }
    Err(failure(format!("The file cannot be used. {problem}")))
}

async fn import(bus: &Connection, file: &Path) -> zbus::Result<()> {
    let failure = |text: String| zbus::Error::Failure(text);
    let text = read_file(file).map_err(|error| failure(format!("The file cannot be read: {error}.")))?;
    if !WireGuard::is_file(&text) {
        return import_with_plugin(file);
    }
    let name = file.file_stem().unwrap_or_default().to_string_lossy();
    let tunnel = WireGuard::parse(&name, &text).map_err(|problem| failure(problem.to_owned()))?;
    add(bus, &tunnel).await
}

async fn change(bus: &Connection, tunnel: &Tunnel, name: &str, is_automatic: bool) -> zbus::Result<()> {
    let connection = KnownConnectionProxy::builder(bus).path(&tunnel.path).build().await?;
    let mut settings = connection.get_settings().await?;
    // The service keeps its keys when an update has none.
    let about = settings.entry("connection".to_owned()).or_default();
    about.insert("id".to_owned(), OwnedVariant::try_from(Variant::from(name))?);
    about.insert(
        "autoconnect".to_owned(),
        OwnedVariant::try_from(Variant::from(is_automatic))?,
    );
    connection.update(settings).await
}

impl Service for Tunnels {
    const BUS: Bus = Bus::Computer;
    const BUS_NAME: &'static str = "org.freedesktop.NetworkManager";
    const WATCHED_PATH: Option<&'static str> = None;
    type State = Vec<Tunnel>;
    type Request = TunnelRequest;

    async fn read(bus: &Connection) -> zbus::Result<Vec<Tunnel>> {
        read_tunnels(bus).await
    }

    async fn apply(bus: &Connection, request: &TunnelRequest) -> zbus::Result<()> {
        let manager = NetworkManagerProxy::new(bus).await?;
        let nothing = OwnedObjectPath::try_from(NO_OBJECT)?;
        match request {
            TunnelRequest::Switch(tunnel, true) => {
                let started = manager.activate_connection(&tunnel.path, &nothing, &nothing).await;
                started.map(drop)
            }
            TunnelRequest::Switch(tunnel, false) => match &tunnel.active {
                Some(active) => manager.deactivate_connection(active).await,
                None => Ok(()),
            },
            TunnelRequest::Add(tunnel) => add(bus, tunnel).await,
            TunnelRequest::Import(file) => import(bus, file).await,
            TunnelRequest::Change(tunnel, name, is_automatic) => change(bus, tunnel, name, *is_automatic).await,
            TunnelRequest::Remove(tunnel) => {
                let connection = KnownConnectionProxy::builder(bus).path(&tunnel.path).build().await?;
                connection.delete().await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "[Interface]\nPrivateKey = AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=\nAddress = 10.7.0.2/24\n\
        DNS = 10.7.0.1\n[Peer]\nPublicKey = AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=\nAllowedIPs = 0.0.0.0/0\n";

    #[test]
    fn a_tunnel_waits_for_the_user_and_turns_off_the_missing_family() {
        let tunnel = WireGuard::parse("home", FILE).expect("the file is complete");
        let settings = new_settings(&tunnel, "wg0");
        assert_eq!(settings["connection"]["autoconnect"], Variant::from(false));
        assert_eq!(settings["ipv6"]["method"], Variant::from("disabled"));
        assert_eq!(settings["ipv4"]["dns-search"], Variant::from(vec!["~".to_owned()]));
    }
}
