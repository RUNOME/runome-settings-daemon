//! How the computer is held, as reported by iio-sensor-proxy.

use zbus::Connection;

use super::link::{Bus, Service};
use crate::screens::Turn;

#[zbus::proxy(
    interface = "net.hadess.SensorProxy",
    default_service = "net.hadess.SensorProxy",
    default_path = "/net/hadess/SensorProxy"
)]
trait SensorProxy {
    #[zbus(property(emits_changed_signal = "false"))]
    fn has_accelerometer(&self) -> zbus::Result<bool>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn accelerometer_orientation(&self) -> zbus::Result<String>;
    fn claim_accelerometer(&self) -> zbus::Result<()>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OrientationState {
    pub has_sensor: bool,
    /// How to turn the picture so that it is upright, or nothing while the computer lies flat.
    pub turn: Option<Turn>,
}

/// Returns the turn for the edge of the computer that points up.
fn turn_for(orientation: &str) -> Option<Turn> {
    Some(match orientation {
        "normal" => Turn::None,
        "left-up" => Turn::Right,
        "right-up" => Turn::Left,
        "bottom-up" => Turn::UpsideDown,
        _ => return None,
    })
}

pub struct Orientation;

impl Service for Orientation {
    const BUS: Bus = Bus::Computer;
    const BUS_NAME: &'static str = "net.hadess.SensorProxy";
    const WATCHED_PATH: Option<&'static str> = Some("/net/hadess/SensorProxy");
    const STARTS_SERVICE: bool = true;
    type State = OrientationState;
    type Request = ();

    async fn read(bus: &Connection) -> zbus::Result<OrientationState> {
        let sensors = SensorProxyProxy::new(bus).await?;
        if !sensors.has_accelerometer().await? {
            return Ok(OrientationState::default());
        }
        // The service measures only for programs that asked for it, and forgets them when it starts again.
        sensors.claim_accelerometer().await?;
        Ok(OrientationState {
            has_sensor: true,
            turn: turn_for(&sensors.accelerometer_orientation().await?),
        })
    }

    async fn apply(_: &Connection, (): &()) -> zbus::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_of_the_picture_points_up() {
        assert_eq!(turn_for("normal"), Some(Turn::None));
        assert_eq!(turn_for("left-up"), Some(Turn::Right));
        assert_eq!(turn_for("right-up"), Some(Turn::Left));
        assert_eq!(
            turn_for("undefined"),
            None,
            "a computer that lies flat keeps its picture"
        );
    }
}
