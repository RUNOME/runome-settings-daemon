//! Wired networks and tunnels to other networks, as managed by NetworkManager.

use std::{collections::HashMap, net::Ipv4Addr};

use zbus::{Connection, OwnedObjectPath, OwnedVariant, Variant};

use super::{
    link::{Bus, Service},
    network::{DeviceProxy, KnownConnectionProxy, KnownConnectionsProxy, NO_OBJECT, NetworkManagerProxy, Section},
};

const WIRED_DEVICE: u32 = 1;
const DEVICE_CONNECTED: u32 = 100;
const TUNNEL_KINDS: [&str; 2] = ["vpn", "wireguard"];
const ADDRESS_SECTION: &str = "ipv4";
/// Everything in the settings of a connection that a new address replaces.
const ADDRESS_KEYS: [&str; 7] = [
    "method",
    "addresses",
    "address-data",
    "gateway",
    "dns",
    "dns-data",
    "ignore-auto-dns",
];

#[zbus::proxy(
    interface = "org.freedesktop.NetworkManager.Device.Wired",
    default_service = "org.freedesktop.NetworkManager"
)]
trait WiredCard {
    #[zbus(property(emits_changed_signal = "false"))]
    fn carrier(&self) -> zbus::Result<bool>;
    /// The speed in Mbit/s.
    #[zbus(property(emits_changed_signal = "false"))]
    fn speed(&self) -> zbus::Result<u32>;
}

#[zbus::proxy(
    interface = "org.freedesktop.NetworkManager.IP4Config",
    default_service = "org.freedesktop.NetworkManager"
)]
trait AddressConfig {
    #[zbus(property(emits_changed_signal = "false"))]
    fn address_data(&self) -> zbus::Result<Vec<Section>>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn gateway(&self) -> zbus::Result<String>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn nameserver_data(&self) -> zbus::Result<Vec<Section>>;
}

#[zbus::proxy(
    interface = "org.freedesktop.NetworkManager.Connection.Active",
    default_service = "org.freedesktop.NetworkManager"
)]
trait UsedConnection {
    #[zbus(property(emits_changed_signal = "false"))]
    fn connection(&self) -> zbus::Result<OwnedObjectPath>;
}

/// An address that the user gave the computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManualAddress {
    pub address: Ipv4Addr,
    /// How many bits of the address belong to the network.
    pub prefix_bits: u32,
    pub gateway: Option<Ipv4Addr>,
    pub name_servers: Vec<Ipv4Addr>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WiredDevice {
    path: OwnedObjectPath,
    /// The settings in use.
    connection: Option<OwnedObjectPath>,
    /// The name of the connector, such as `enp3s0`.
    pub name: String,
    pub has_cable: bool,
    pub is_connected: bool,
    pub speed_mbps: u32,
    pub hardware_address: String,
    /// Addresses with the bits of the network, such as `192.0.2.7/24`.
    pub addresses: Vec<String>,
    pub gateway: String,
    pub name_servers: Vec<String>,
    /// Whether the user chose the address.
    pub is_manual: bool,
}

/// A connection to a network behind another one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tunnel {
    path: OwnedObjectPath,
    /// The running connection.
    active: Option<OwnedObjectPath>,
    pub name: String,
}

impl Tunnel {
    pub fn is_on(&self) -> bool {
        self.active.is_some()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WiredState {
    pub devices: Vec<WiredDevice>,
    pub tunnels: Vec<Tunnel>,
}

#[derive(Clone, Debug)]
pub enum WiredRequest {
    Connect(WiredDevice),
    Disconnect(WiredDevice),
    /// Uses an address, or the one that the network gives when there is none.
    SetAddress(WiredDevice, Option<ManualAddress>),
    Tunnel(Tunnel, bool),
}

pub struct Wired;

fn text(section: &Section, name: &str) -> Option<String> {
    section.get(name)?.downcast_ref::<String>().ok()
}

/// Returns an address with its network bits from what the service lists.
fn address_text(entry: &Section) -> Option<String> {
    let bits: u32 = entry.get("prefix")?.downcast_ref().ok()?;
    Some(format!("{}/{bits}", text(entry, "address")?))
}

fn is_real(path: &OwnedObjectPath) -> bool {
    path.as_str() != NO_OBJECT
}

async fn read_device(bus: &Connection, path: OwnedObjectPath) -> zbus::Result<Option<WiredDevice>> {
    let device = DeviceProxy::builder(bus).path(&path).build().await?;
    if device.device_type().await? != WIRED_DEVICE {
        return Ok(None);
    }
    let card = WiredCardProxy::builder(bus).path(&path).build().await?;
    let mut read = WiredDevice {
        name: device.interface().await?,
        has_cable: card.carrier().await?,
        speed_mbps: card.speed().await?,
        is_connected: device.state().await? == DEVICE_CONNECTED,
        hardware_address: device.hw_address().await?,
        ..WiredDevice::default()
    };
    let config = device.ip4_config().await?;
    if is_real(&config) {
        let config = AddressConfigProxy::builder(bus).path(config).build().await?;
        read.addresses = config.address_data().await?.iter().filter_map(address_text).collect();
        read.gateway = config.gateway().await?;
        let servers = config.nameserver_data().await?;
        read.name_servers = servers.iter().filter_map(|server| text(server, "address")).collect();
    }
    let active = device.active_connection().await?;
    if is_real(&active) {
        let active = UsedConnectionProxy::builder(bus).path(active).build().await?;
        let connection = active.connection().await?;
        let settings = KnownConnectionProxy::builder(bus).path(&connection).build().await?;
        // Connections of other users cannot be read.
        if let Ok(settings) = settings.get_settings().await {
            let method = settings
                .get(ADDRESS_SECTION)
                .and_then(|section| text(section, "method"));
            read.is_manual = method.as_deref() == Some("manual");
        }
        read.connection = Some(connection);
    }
    Ok(Some(WiredDevice { path, ..read }))
}

async fn read_tunnels(bus: &Connection, manager: &NetworkManagerProxy<'_>) -> zbus::Result<Vec<Tunnel>> {
    let mut running = Vec::new();
    for path in manager.active_connections().await? {
        let active = UsedConnectionProxy::builder(bus).path(&path).build().await?;
        running.push((active.connection().await?, path));
    }
    let mut tunnels = Vec::new();
    for path in KnownConnectionsProxy::new(bus).await?.list_connections().await? {
        let connection = KnownConnectionProxy::builder(bus).path(&path).build().await?;
        let Ok(settings) = connection.get_settings().await else {
            continue;
        };
        let Some(about) = settings.get("connection") else {
            continue;
        };
        if text(about, "type").is_some_and(|kind| TUNNEL_KINDS.contains(&kind.as_str())) {
            let active = running.iter().find(|(connection, _)| *connection == path);
            tunnels.push(Tunnel {
                active: active.map(|(_, active)| active.clone()),
                name: text(about, "id").unwrap_or_default(),
                path,
            });
        }
    }
    tunnels.sort_by_key(|tunnel| tunnel.name.to_lowercase());
    Ok(tunnels)
}

/// Writes an address the way the service keeps it, and leaves everything else in the section.
fn with_address(mut section: Section, address: Option<&ManualAddress>) -> zbus::Result<Section> {
    section.retain(|key, _| !ADDRESS_KEYS.contains(&key.as_str()));
    let mut put = |key: &str, value: Variant<'_>| -> zbus::Result<()> {
        section.insert(key.to_owned(), OwnedVariant::try_from(value)?);
        Ok(())
    };
    let Some(manual) = address else {
        put("method", Variant::from("auto"))?;
        return Ok(section);
    };
    put("method", Variant::from("manual"))?;
    let entry = HashMap::from([
        ("address", Variant::from(manual.address.to_string())),
        ("prefix", Variant::from(manual.prefix_bits)),
    ]);
    put("address-data", Variant::from(vec![entry]))?;
    if let Some(gateway) = manual.gateway {
        put("gateway", Variant::from(gateway.to_string()))?;
    }
    let servers: Vec<String> = manual.name_servers.iter().map(Ipv4Addr::to_string).collect();
    put("dns-data", Variant::from(servers))?;
    Ok(section)
}

async fn set_address(bus: &Connection, device: &WiredDevice, address: Option<&ManualAddress>) -> zbus::Result<()> {
    let Some(path) = &device.connection else {
        return Err(zbus::Error::Failure(
            "The network has to be connected first.".to_owned(),
        ));
    };
    let connection = KnownConnectionProxy::builder(bus).path(path).build().await?;
    let mut settings = connection.get_settings().await?;
    let section = settings.remove(ADDRESS_SECTION).unwrap_or_default();
    settings.insert(ADDRESS_SECTION.to_owned(), with_address(section, address)?);
    connection.update(settings).await?;
    let nothing = OwnedObjectPath::try_from(NO_OBJECT)?;
    let manager = NetworkManagerProxy::new(bus).await?;
    manager
        .activate_connection(path, &device.path, &nothing)
        .await
        .map(drop)
}

impl Service for Wired {
    const BUS: Bus = Bus::Computer;
    const BUS_NAME: &'static str = "org.freedesktop.NetworkManager";
    const WATCHED_PATH: Option<&'static str> = None;
    type State = WiredState;
    type Request = WiredRequest;

    async fn read(bus: &Connection) -> zbus::Result<WiredState> {
        let manager = NetworkManagerProxy::new(bus).await?;
        let mut devices = Vec::new();
        for path in manager.get_devices().await? {
            devices.extend(read_device(bus, path).await?);
        }
        Ok(WiredState {
            devices,
            tunnels: read_tunnels(bus, &manager).await?,
        })
    }

    async fn apply(bus: &Connection, request: &WiredRequest) -> zbus::Result<()> {
        let manager = NetworkManagerProxy::new(bus).await?;
        let nothing = OwnedObjectPath::try_from(NO_OBJECT)?;
        match request {
            // The service picks the settings that fit the device.
            WiredRequest::Connect(device) => {
                let started = manager.activate_connection(&nothing, &device.path, &nothing).await;
                started.map(drop)
            }
            WiredRequest::Disconnect(device) => {
                let device = DeviceProxy::builder(bus).path(&device.path).build().await?;
                device.disconnect().await
            }
            WiredRequest::SetAddress(device, address) => set_address(bus, device, address.as_ref()).await,
            WiredRequest::Tunnel(tunnel, true) => {
                let started = manager.activate_connection(&tunnel.path, &nothing, &nothing).await;
                started.map(drop)
            }
            WiredRequest::Tunnel(tunnel, false) => match &tunnel.active {
                Some(active) => manager.deactivate_connection(active).await,
                None => Ok(()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(value: Variant<'_>) -> OwnedVariant {
        OwnedVariant::try_from(value).expect("the value holds no files")
    }

    #[test]
    fn a_new_address_replaces_the_old_one_and_keeps_routes() {
        let section = Section::from([
            ("method".to_owned(), owned(Variant::from("auto"))),
            ("dns".to_owned(), owned(Variant::from(vec![1_u32]))),
            ("route-metric".to_owned(), owned(Variant::from(7_i64))),
        ]);
        let manual = ManualAddress {
            address: Ipv4Addr::new(192, 0, 2, 7),
            prefix_bits: 24,
            gateway: None,
            name_servers: vec![Ipv4Addr::new(192, 0, 2, 1)],
        };
        let changed = with_address(section, Some(&manual)).expect("the address can be written");
        assert_eq!(text(&changed, "method").as_deref(), Some("manual"));
        assert!(changed.contains_key("route-metric") && changed.contains_key("dns-data"));
        assert!(!changed.contains_key("dns") && !changed.contains_key("gateway"));
        let automatic = with_address(changed, None).expect("the address can be written");
        assert_eq!(text(&automatic, "method").as_deref(), Some("auto"));
        assert!(!automatic.contains_key("address-data") && !automatic.contains_key("dns-data"));
    }

    #[test]
    fn addresses_are_shown_with_their_network() {
        let entry = Section::from([
            ("address".to_owned(), owned(Variant::from("192.0.2.7"))),
            ("prefix".to_owned(), owned(Variant::from(24_u32))),
        ]);
        assert_eq!(address_text(&entry).as_deref(), Some("192.0.2.7/24"));
    }
}
