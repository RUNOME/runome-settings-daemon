//! Bluetooth, as managed by BlueZ.

use std::collections::HashMap;

use zbus::{Connection, OwnedObjectPath, OwnedVariant, fdo::ObjectManagerProxy};

use super::link::{Bus, Service};

const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const AGENT_PATH: &str = "/org/runome/BluetoothAgent";
/// Says that this program can neither show nor ask for a code.
const NO_CODES: &str = "NoInputNoOutput";

#[zbus::proxy(interface = "org.bluez.Adapter1", default_service = "org.bluez")]
trait Adapter {
    #[zbus(property)]
    fn set_powered(&self, is_on: bool) -> zbus::Result<()>;
    fn start_discovery(&self) -> zbus::Result<()>;
    fn stop_discovery(&self) -> zbus::Result<()>;
    fn remove_device(&self, device: &OwnedObjectPath) -> zbus::Result<()>;
}

#[zbus::proxy(interface = "org.bluez.Device1", default_service = "org.bluez")]
trait Device {
    fn connect(&self) -> zbus::Result<()>;
    fn disconnect(&self) -> zbus::Result<()>;
    fn pair(&self) -> zbus::Result<()>;
    #[zbus(property)]
    fn set_trusted(&self, is_trusted: bool) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.bluez.AgentManager1",
    default_service = "org.bluez",
    default_path = "/org/bluez"
)]
trait AgentManager {
    fn register_agent(&self, agent: &OwnedObjectPath, capability: &str) -> zbus::Result<()>;
    fn unregister_agent(&self, agent: &OwnedObjectPath) -> zbus::Result<()>;
}

/// Answers questions during pairing, where everything that needs a person is refused.
struct Agent;

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum AgentError {
    Rejected,
}

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}

    fn cancel(&self) {}

    fn request_authorization(&self, _device: OwnedObjectPath) -> Result<(), AgentError> {
        Err(AgentError::Rejected)
    }

    fn request_confirmation(&self, _device: OwnedObjectPath, _code: u32) -> Result<(), AgentError> {
        Err(AgentError::Rejected)
    }

    fn authorize_service(&self, _device: OwnedObjectPath, _service: String) -> Result<(), AgentError> {
        Err(AgentError::Rejected)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BluetoothDevice {
    path: OwnedObjectPath,
    pub name: String,
    icon: String,
    pub is_paired: bool,
    pub is_connected: bool,
}

impl BluetoothDevice {
    pub fn symbol(&self) -> &'static str {
        match self.icon.as_str() {
            "audio-headphones" => "audio-headphones-symbolic",
            "audio-headset" => "audio-headset-symbolic",
            "input-keyboard" => "input-keyboard-symbolic",
            "input-mouse" => "input-mouse-symbolic",
            "audio-card" => "audio-speakers-symbolic",
            _ => "bluetooth-symbolic",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BluetoothState {
    /// The adapter in use, if there is one.
    pub adapter: Option<OwnedObjectPath>,
    pub is_on: bool,
    pub is_searching: bool,
    /// Devices in reach and known ones, the connected first.
    pub devices: Vec<BluetoothDevice>,
}

impl BluetoothState {
    /// Returns the names of the connected devices.
    pub fn connected(&self) -> Vec<&str> {
        let connected = self.devices.iter().filter(|device| device.is_connected);
        connected.map(|device| device.name.as_str()).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BluetoothRequest {
    Power(bool),
    Search(bool),
    /// Connects a device, and pairs it first if it is new.
    Connect(BluetoothDevice),
    Disconnect(BluetoothDevice),
    Forget(BluetoothDevice),
}

pub struct Bluetooth;

type Properties = HashMap<String, OwnedVariant>;

fn is_set(properties: &Properties, name: &str) -> bool {
    properties
        .get(name)
        .is_some_and(|value| value.downcast_ref::<bool>().unwrap_or(false))
}

fn text(properties: &Properties, name: &str) -> Option<String> {
    properties.get(name)?.downcast_ref::<String>().ok()
}

fn read_device(path: &OwnedObjectPath, properties: &Properties) -> Option<BluetoothDevice> {
    let is_paired = is_set(properties, "Paired");
    // A device without a name shows only its address, which tells people nothing.
    let name = text(properties, "Name").and_then(|name| text(properties, "Alias").or(Some(name)));
    let is_connected = is_set(properties, "Connected");
    let name = name.or_else(|| text(properties, "Alias").filter(|_| is_paired || is_connected))?;
    Some(BluetoothDevice {
        path: path.clone(),
        name,
        icon: text(properties, "Icon").unwrap_or_default(),
        is_paired,
        is_connected,
    })
}

async fn device<'a>(bus: &Connection, device: &'a BluetoothDevice) -> zbus::Result<DeviceProxy<'a>> {
    DeviceProxy::builder(bus).path(&device.path).build().await
}

/// Makes a new device known, which needs somebody to answer its questions.
async fn pair(bus: &Connection, new: &DeviceProxy<'_>) -> zbus::Result<()> {
    let agent = OwnedObjectPath::try_from(AGENT_PATH)?;
    let agents = AgentManagerProxy::new(bus).await?;
    bus.object_server().at(&agent, Agent).await?;
    agents.register_agent(&agent, NO_CODES).await?;
    let paired = new.pair().await;
    agents.unregister_agent(&agent).await?;
    paired?;
    // A trusted device may connect by itself when it is switched on.
    new.set_trusted(true).await
}

impl Service for Bluetooth {
    const BUS: Bus = Bus::Computer;
    const BUS_NAME: &'static str = "org.bluez";
    const WATCHED_PATH: Option<&'static str> = None;
    type State = BluetoothState;
    type Request = BluetoothRequest;

    async fn read(bus: &Connection) -> zbus::Result<BluetoothState> {
        let manager = ObjectManagerProxy::builder(bus)
            .destination(Self::BUS_NAME)
            .path("/")
            .build()
            .await?;
        let mut state = BluetoothState::default();
        let mut objects: Vec<_> = manager.get_managed_objects().await?.into_iter().collect();
        objects.sort_by(|(first, _), (second, _)| first.as_str().cmp(second.as_str()));
        for (path, interfaces) in objects {
            for (name, properties) in &interfaces {
                if name.as_str() == ADAPTER && state.adapter.is_none() {
                    state.adapter = Some(path.clone());
                    state.is_on = is_set(properties, "Powered");
                    state.is_searching = is_set(properties, "Discovering");
                } else if name.as_str() == DEVICE {
                    state.devices.extend(read_device(&path, properties));
                }
            }
        }
        let rank = |device: &BluetoothDevice| (!device.is_connected, !device.is_paired, device.name.to_lowercase());
        state.devices.sort_by_key(rank);
        Ok(state)
    }

    async fn apply(bus: &Connection, request: &BluetoothRequest) -> zbus::Result<()> {
        let Some(adapter) = Self::read(bus).await?.adapter else {
            return Ok(());
        };
        let adapter = AdapterProxy::builder(bus).path(adapter).build().await?;
        match request {
            BluetoothRequest::Power(is_on) => adapter.set_powered(*is_on).await,
            BluetoothRequest::Search(true) => adapter.start_discovery().await,
            BluetoothRequest::Search(false) => adapter.stop_discovery().await,
            BluetoothRequest::Connect(wanted) => {
                let proxy = device(bus, wanted).await?;
                if !wanted.is_paired {
                    pair(bus, &proxy).await?;
                }
                proxy.connect().await
            }
            BluetoothRequest::Disconnect(wanted) => device(bus, wanted).await?.disconnect().await,
            BluetoothRequest::Forget(wanted) => adapter.remove_device(&wanted.path).await,
        }
    }
}
