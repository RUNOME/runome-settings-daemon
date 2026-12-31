//! Wireless networks, as managed by NetworkManager.

use std::collections::HashMap;

use zbus::{Connection, OwnedObjectPath, OwnedVariant, Variant};

use super::{
    link::{Bus, Service},
    tunnels::text,
};

#[zbus::proxy(
    interface = "org.freedesktop.NetworkManager",
    default_service = "org.freedesktop.NetworkManager",
    default_path = "/org/freedesktop/NetworkManager"
)]
pub trait NetworkManager {
    #[zbus(property(emits_changed_signal = "false"))]
    fn wireless_enabled(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_wireless_enabled(&self, is_on: bool) -> zbus::Result<()>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn wireless_hardware_enabled(&self) -> zbus::Result<bool>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn active_connections(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    fn get_devices(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    fn activate_connection(
        &self,
        connection: &OwnedObjectPath,
        device: &OwnedObjectPath,
        specific_object: &OwnedObjectPath,
    ) -> zbus::Result<OwnedObjectPath>;
    fn add_and_activate_connection(
        &self,
        settings: HashMap<&str, HashMap<&str, Variant<'_>>>,
        device: &OwnedObjectPath,
        specific_object: &OwnedObjectPath,
    ) -> zbus::Result<(OwnedObjectPath, OwnedObjectPath)>;
    fn deactivate_connection(&self, active: &OwnedObjectPath) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.freedesktop.NetworkManager.Settings",
    default_service = "org.freedesktop.NetworkManager",
    default_path = "/org/freedesktop/NetworkManager/Settings"
)]
pub trait KnownConnections {
    fn list_connections(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    fn add_connection(&self, settings: HashMap<&str, HashMap<&str, Variant<'_>>>) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(
    interface = "org.freedesktop.NetworkManager.Settings.Connection",
    default_service = "org.freedesktop.NetworkManager"
)]
pub trait KnownConnection {
    fn get_settings(&self) -> zbus::Result<HashMap<String, Section>>;
    fn get_secrets(&self, section: &str) -> zbus::Result<HashMap<String, Section>>;
    fn update(&self, settings: HashMap<String, Section>) -> zbus::Result<()>;
    fn delete(&self) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.freedesktop.NetworkManager.Connection.Active",
    default_service = "org.freedesktop.NetworkManager"
)]
trait ActiveConnection {
    #[zbus(property(emits_changed_signal = "false"))]
    fn id(&self) -> zbus::Result<String>;
    #[zbus(property(emits_changed_signal = "false"), name = "Type")]
    fn kind(&self) -> zbus::Result<String>;
}

#[zbus::proxy(
    interface = "org.freedesktop.NetworkManager.Device",
    default_service = "org.freedesktop.NetworkManager"
)]
pub trait Device {
    #[zbus(property(emits_changed_signal = "false"))]
    fn device_type(&self) -> zbus::Result<u32>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn interface(&self) -> zbus::Result<String>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn state(&self) -> zbus::Result<u32>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn hw_address(&self) -> zbus::Result<String>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn ip4_config(&self) -> zbus::Result<OwnedObjectPath>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn active_connection(&self) -> zbus::Result<OwnedObjectPath>;
    fn disconnect(&self) -> zbus::Result<()>;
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
pub trait UsedConnection {
    #[zbus(property(emits_changed_signal = "false"))]
    fn connection(&self) -> zbus::Result<OwnedObjectPath>;
}

/// A named part of the settings of a connection.
pub type Section = HashMap<String, OwnedVariant>;

/// Stands for no object in the answers of the service.
pub const NO_OBJECT: &str = "/";
pub const WIRELESS_DEVICE: u32 = 2;
pub const WIRELESS_CONNECTION: &str = "802-11-wireless";

/// Where a device is reached, and what it asks for the addresses of names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Addresses {
    /// Addresses with the bits of the network, such as `192.0.2.7/24`.
    pub own: Vec<String>,
    pub gateway: String,
    pub name_servers: Vec<String>,
}

/// Returns an address with its network bits from what the service lists.
fn address_text(entry: &Section) -> Option<String> {
    let bits: u32 = entry.get("prefix")?.downcast_ref().ok()?;
    Some(format!("{}/{bits}", text(entry, "address")?))
}

pub(super) fn is_real(path: &OwnedObjectPath) -> bool {
    path.as_str() != NO_OBJECT
}

/// Reads what a network gave a device, which is nothing before it is connected.
pub(super) async fn read_addresses(bus: &Connection, config: OwnedObjectPath) -> zbus::Result<Addresses> {
    if !is_real(&config) {
        return Ok(Addresses::default());
    }
    let config = AddressConfigProxy::builder(bus).path(config).build().await?;
    let servers = config.nameserver_data().await?;
    Ok(Addresses {
        own: config.address_data().await?.iter().filter_map(address_text).collect(),
        gateway: config.gateway().await?,
        name_servers: servers.iter().filter_map(|server| text(server, "address")).collect(),
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WirelessState {
    pub has_card: bool,
    pub is_on: bool,
    /// The network in use.
    pub name: Option<String>,
}

pub struct WirelessNetwork;

async fn has_wireless_card(bus: &Connection, manager: &NetworkManagerProxy<'_>) -> zbus::Result<bool> {
    for path in manager.get_devices().await? {
        let device = DeviceProxy::builder(bus).path(path).build().await?;
        if device.device_type().await? == WIRELESS_DEVICE {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn network_name(bus: &Connection, manager: &NetworkManagerProxy<'_>) -> zbus::Result<Option<String>> {
    for path in manager.active_connections().await? {
        let connection = ActiveConnectionProxy::builder(bus).path(path).build().await?;
        if connection.kind().await? == WIRELESS_CONNECTION {
            return connection.id().await.map(Some);
        }
    }
    Ok(None)
}

impl Service for WirelessNetwork {
    const BUS: Bus = Bus::Computer;
    const BUS_NAME: &'static str = "org.freedesktop.NetworkManager";
    const WATCHED_PATH: Option<&'static str> = Some("/org/freedesktop/NetworkManager");
    type State = WirelessState;
    /// Whether the radio is on.
    type Request = bool;

    async fn read(bus: &Connection) -> zbus::Result<WirelessState> {
        let manager = NetworkManagerProxy::new(bus).await?;
        let is_allowed = manager.wireless_hardware_enabled().await?;
        Ok(WirelessState {
            has_card: has_wireless_card(bus, &manager).await?,
            is_on: is_allowed && manager.wireless_enabled().await?,
            name: network_name(bus, &manager).await?,
        })
    }

    async fn apply(bus: &Connection, is_on: &bool) -> zbus::Result<()> {
        NetworkManagerProxy::new(bus).await?.set_wireless_enabled(*is_on).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(value: Variant<'_>) -> OwnedVariant {
        OwnedVariant::try_from(value).expect("the value holds no files")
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
