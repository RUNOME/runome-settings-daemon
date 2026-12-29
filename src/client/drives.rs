//! Disks that can be opened and taken out, as managed by UDisks.

use std::{
    collections::HashMap,
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use tracing::debug;
use zbus::{Connection, OwnedObjectPath, OwnedVariant, Variant, fdo::ObjectManagerProxy};

use super::link::{Bus, Service};

const MANAGER_PATH: &str = "/org/freedesktop/UDisks2";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const FILES: &str = "org.freedesktop.UDisks2.Filesystem";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
/// Where disks appear that belong to the user and not to the system.
pub const DRIVE_FOLDERS: [&str; 3] = ["/run/media", "/media", "/mnt"];

type Options = HashMap<&'static str, Variant<'static>>;

#[zbus::proxy(
    interface = "org.freedesktop.UDisks2.Filesystem",
    default_service = "org.freedesktop.UDisks2"
)]
trait Files {
    fn mount(&self, options: Options) -> zbus::Result<String>;
    fn unmount(&self, options: Options) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.freedesktop.UDisks2.Drive",
    default_service = "org.freedesktop.UDisks2"
)]
trait Device {
    fn eject(&self, options: Options) -> zbus::Result<()>;
}

/// One file system on a disk of the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    path: OwnedObjectPath,
    /// The disk it is on.
    device: Option<OwnedObjectPath>,
    pub name: String,
    pub is_disc: bool,
    can_eject: bool,
    /// Where its files are, unless nobody opened it yet.
    pub folder: Option<PathBuf>,
}

impl Drive {
    /// Returns whether both are the same disk, opened or not.
    pub fn is_same(&self, other: &Self) -> bool {
        self.path == other.path
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriveRequest {
    Open(Drive),
    /// Writes everything to the disk and lets the user take it out.
    Eject(Drive),
}

pub struct Drives;

type Properties = HashMap<String, OwnedVariant>;
type Interfaces = HashMap<String, Properties>;

fn is_set(properties: &Properties, name: &str) -> bool {
    let value = properties.get(name).and_then(|value| value.downcast_ref::<bool>().ok());
    value.unwrap_or_default()
}

fn text(properties: &Properties, name: &str) -> Option<String> {
    let value = properties.get(name)?.downcast_ref::<String>().ok()?;
    Some(value).filter(|text| !text.is_empty())
}

/// Returns the first folder of a file system, which ends with an empty byte.
fn first_folder(properties: &Properties) -> Option<PathBuf> {
    let folders: Vec<Vec<u8>> = properties.get("MountPoints")?.try_clone().ok()?.try_into().ok()?;
    let bytes = folders.into_iter().next()?;
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    Some(PathBuf::from(OsStr::from_bytes(&bytes[..end])))
}

/// Returns a size as people say it, such as 16 GB.
fn size_name(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["kB", "MB", "GB", "TB"];
    const STEP: f64 = 1000.0;
    let mut size = bytes as f64 / STEP;
    let mut unit = 0;
    while size.round() >= STEP && unit + 1 < UNITS.len() {
        size /= STEP;
        unit += 1;
    }
    format!("{size:.0} {}", UNITS[unit])
}

fn read_drive(path: &OwnedObjectPath, objects: &HashMap<OwnedObjectPath, Interfaces>) -> Option<Drive> {
    let interfaces = objects.get(path)?;
    let (block, files) = (interfaces.get(BLOCK)?, interfaces.get(FILES)?);
    let folder = first_folder(files);
    let is_shown = match &folder {
        Some(folder) => DRIVE_FOLDERS.iter().any(|parent| folder.starts_with(parent)),
        None => !is_set(block, "HintSystem"),
    };
    if !is_shown || is_set(block, "HintIgnore") {
        return None;
    }
    let device = block
        .get("Drive")
        .and_then(|value| value.try_clone().ok())
        .and_then(|value| OwnedObjectPath::try_from(value).ok());
    let device_facts = device.as_ref().and_then(|device| objects.get(device)?.get(DRIVE));
    let knows = |fact: &str| device_facts.is_some_and(|facts| is_set(facts, fact));
    let size = block.get("Size").and_then(|size| size.downcast_ref::<u64>().ok());
    Some(Drive {
        path: path.clone(),
        name: text(block, "HintName")
            .or_else(|| text(block, "IdLabel"))
            .unwrap_or_else(|| format!("{} Disk", size_name(size.unwrap_or_default()))),
        is_disc: knows("Optical"),
        can_eject: knows("Ejectable"),
        folder,
        device,
    })
}

async fn eject(bus: &Connection, drive: &Drive) -> zbus::Result<()> {
    if drive.folder.is_some() {
        let files = FilesProxy::builder(bus).path(&drive.path).build().await?;
        files.unmount(Options::new()).await?;
    }
    let is_in_use = |other: &Drive| other.device == drive.device && other.folder.is_some();
    let Some(device) = drive.device.as_ref().filter(|_| drive.can_eject) else {
        return Ok(());
    };
    if Drives::read(bus).await?.iter().any(is_in_use) {
        return Ok(());
    }
    let device = DeviceProxy::builder(bus).path(device).build().await?;
    // Everything is written by now, so the disk can be taken out even if it cannot let go by itself.
    if let Err(error) = device.eject(Options::new()).await {
        debug!(%error, "A disk stays connected");
    }
    Ok(())
}

impl Service for Drives {
    const BUS: Bus = Bus::Computer;
    const BUS_NAME: &'static str = "org.freedesktop.UDisks2";
    const WATCHED_PATH: Option<&'static str> = None;
    const STARTS_SERVICE: bool = true;
    type State = Vec<Drive>;
    type Request = DriveRequest;

    async fn read(bus: &Connection) -> zbus::Result<Vec<Drive>> {
        let manager = ObjectManagerProxy::builder(bus)
            .destination(Self::BUS_NAME)
            .path(MANAGER_PATH)
            .build()
            .await?;
        let objects = manager.get_managed_objects().await?.into_iter();
        let objects = objects.map(|(path, interfaces)| {
            let named = interfaces.into_iter().map(|(name, facts)| (name.to_string(), facts));
            (path, named.collect())
        });
        Ok(read_drives(&objects.collect()))
    }

    async fn apply(bus: &Connection, request: &DriveRequest) -> zbus::Result<()> {
        match request {
            DriveRequest::Open(drive) => {
                let files = FilesProxy::builder(bus).path(&drive.path).build().await?;
                files.mount(Options::new()).await.map(|_| ())
            }
            DriveRequest::Eject(drive) => eject(bus, drive).await,
        }
    }
}

fn read_drives(objects: &HashMap<OwnedObjectPath, Interfaces>) -> Vec<Drive> {
    let mut drives: Vec<Drive> = objects.keys().filter_map(|path| read_drive(path, objects)).collect();
    drives.sort_by_key(|drive| (drive.name.to_lowercase(), drive.path.to_string()));
    drives
}

/// Returns whether a folder is on one of the disks.
pub fn is_on(folder: &Path, drive: &Drive) -> bool {
    drive.folder.as_ref().is_some_and(|start| folder.starts_with(start))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISK: &str = "/disk";

    fn value(value: impl Into<Variant<'static>>) -> OwnedVariant {
        value.into().try_to_owned().expect("the value holds no file")
    }

    fn path(text: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(text).expect("the path is valid")
    }

    fn files(label: &str, folder: Option<&str>, is_system: bool) -> Interfaces {
        let folders: Vec<Vec<u8>> = folder.iter().map(|folder| format!("{folder}\0").into_bytes()).collect();
        let block = [
            ("IdLabel", value(label.to_owned())),
            ("HintSystem", value(is_system)),
            ("Size", value(16_008_609_792_u64)),
            ("Drive", value(path(DISK).into_inner())),
        ];
        let named = |facts: Vec<(&str, OwnedVariant)>| -> Properties {
            facts.into_iter().map(|(name, fact)| (name.to_owned(), fact)).collect()
        };
        HashMap::from([
            (BLOCK.to_owned(), named(block.into())),
            (FILES.to_owned(), named(vec![("MountPoints", value(folders))])),
        ])
    }

    #[test]
    fn disks_of_the_user_are_listed_and_those_of_the_system_are_not() {
        let disk = HashMap::from([(DRIVE.to_owned(), HashMap::from([("Ejectable".to_owned(), value(true))]))]);
        let objects = HashMap::from([
            (path(DISK), disk),
            (path("/a"), files("Photos", Some("/run/media/me/Photos"), false)),
            (path("/b"), files("", None, false)),
            (path("/c"), files("root", Some("/"), true)),
            (path("/d"), files("Windows", None, true)),
        ]);
        let drives = read_drives(&objects);
        let names: Vec<&str> = drives.iter().map(|drive| drive.name.as_str()).collect();
        assert_eq!(names, ["16 GB Disk", "Photos"]);
        assert_eq!(drives[1].folder, Some(PathBuf::from("/run/media/me/Photos")));
        assert!(drives[1].can_eject && drives[0].folder.is_none());
        assert!(is_on(Path::new("/run/media/me/Photos/2026"), &drives[1]));
        assert!(!is_on(Path::new("/run"), &drives[0]));
    }
}
