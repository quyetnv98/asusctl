// GA502IU build: the only ASUS USB device managed here is the 0x1866 N-KEY
// keyboard (single colour backlight). A udev monitor tracks hidraw hotplug
// (e.g. after s2idle resume) so the zbus object follows the device.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use log::{debug, error, info, warn};
use mio::{Events, Interest, Poll, Token};
use rog_platform::error::PlatformError;
use rog_platform::hid_raw::HidRaw;
use tokio::sync::Mutex;
use udev::{Device, MonitorBuilder};
use zbus::Connection;
use zbus::zvariant::{ObjectPath, OwnedObjectPath};

use crate::ASUS_ZBUS_PATH;
use crate::aura_laptop::trait_impls::AuraZbus;
use crate::aura_types::DeviceHandle;
use crate::error::RogError;

const MOD_NAME: &str = "aura";

/// Returns only the Device details concatenated in a form usable for
/// adding/appending to a filename
pub fn filename_partial(parent: &Device) -> Option<OwnedObjectPath> {
    if let Some(id_product) = parent.attribute_value("idProduct") {
        let id_product = id_product.to_string_lossy();
        let mut path = if let Some(devnum) = parent.attribute_value("devnum") {
            let devnum = devnum.to_string_lossy();
            if let Some(devpath) = parent.attribute_value("devpath") {
                let devpath = devpath.to_string_lossy();
                format!("{id_product}_{devnum}_{devpath}")
            } else {
                format!("{id_product}_{devnum}")
            }
        } else {
            format!("{id_product}")
        };
        if path.contains('.') {
            warn!("dbus path for {id_product} contains `.`, removing");
            path.replace('.', "").clone_into(&mut path);
        }
        return Some(ObjectPath::from_str_unchecked(&path).into());
    }
    None
}

fn dbus_path_for_dev(parent: &Device) -> Option<OwnedObjectPath> {
    if let Some(filename) = filename_partial(parent) {
        return Some(
            ObjectPath::from_str_unchecked(&format!("{ASUS_ZBUS_PATH}/{MOD_NAME}/{filename}"))
                .into(),
        );
    }
    None
}

/// A device.
///
/// Each controller within should track its dbus path so it can be removed if
/// required.
pub struct AsusDevice {
    device: DeviceHandle,
    dbus_path: OwnedObjectPath,
    hid_key: Option<String>,
}

pub struct DeviceManager {
    _dbus_connection: Connection,
    _hid_handles: Arc<Mutex<HashMap<String, Arc<Mutex<HidRaw>>>>>,
}

impl DeviceManager {
    #[allow(clippy::type_complexity)]
    async fn get_or_create_hid_handle(
        handles: &Arc<Mutex<HashMap<String, Arc<Mutex<HidRaw>>>>>,
        endpoint: &Device,
    ) -> Result<(Arc<Mutex<HidRaw>>, String), RogError> {
        let dev_node = endpoint
            .devnode()
            .ok_or_else(|| RogError::MissingFunction("hidraw devnode missing".to_string()))?;
        let key = dev_node.to_string_lossy().to_string();

        if let Some(existing) = handles.lock().await.get(&key).cloned() {
            return Ok((existing, key));
        }

        let hidraw = HidRaw::from_device(endpoint.clone())?;
        let handle = Arc::new(Mutex::new(hidraw));
        handles.lock().await.insert(key.clone(), handle.clone());
        Ok((handle, key))
    }

    async fn init_hid_devices(
        connection: &Connection,
        device: Device,
        handles: Arc<Mutex<HashMap<String, Arc<Mutex<HidRaw>>>>>,
    ) -> Result<Vec<AsusDevice>, RogError> {
        let mut devices = Vec::new();
        if let Some(usb_device) = device.parent_with_subsystem_devtype("usb", "usb_device")?
            && let Some(usb_id) = usb_device.attribute_value("idProduct")
            && let Some(vendor_id) = usb_device.attribute_value("idVendor")
        {
            if vendor_id != "0b05" {
                debug!("Not ASUS vendor ID: {}", vendor_id.to_string_lossy());
                return Ok(devices);
            }
            // Almost all devices are identified by the productId.
            // So let's see what we have and:
            // 1. Generate an interface path
            // 2. Create the device
            // Use the top-level endpoint, not the parent
            if let Ok((dev, hid_key)) = Self::get_or_create_hid_handle(&handles, &device).await {
                debug!("Testing device {usb_id:?}");
                // AURA LAPTOP DEVICE
                if let Ok(dev_type) =
                    DeviceHandle::maybe_laptop_aura(Some(dev), usb_id.to_str().unwrap_or_default())
                        .await
                    && let DeviceHandle::Aura(aura) = dev_type.clone()
                {
                    let Some(path) = dbus_path_for_dev(&usb_device) else {
                        warn!("Could not build dbus path for {usb_id:?}");
                        return Ok(devices);
                    };
                    let ctrl = AuraZbus::new(aura);
                    if ctrl
                        .start_tasks(connection, path.clone())
                        .await
                        .map_err(|e| {
                            error!("Failed to start Aura tasks: {e:?}, not adding this device")
                        })
                        .is_ok()
                    {
                        devices.push(AsusDevice {
                            device: dev_type,
                            dbus_path: path,
                            hid_key: Some(hid_key),
                        });
                    }
                }
            } else {
                warn!("Failed to initialise shared hid handle for {usb_id:?}");
            }
        }
        Ok(devices)
    }

    /// To be called on daemon startup
    async fn init_all_hid(
        connection: &Connection,
        handles: Arc<Mutex<HashMap<String, Arc<Mutex<HidRaw>>>>>,
    ) -> Result<Vec<AsusDevice>, RogError> {
        // Ensure we only process one hidraw interface per physical USB device.
        // A USB device can expose multiple HID interfaces (and thus multiple hidraw nodes).
        // Processing more than one causes duplicate device initialisation which can
        // interfere with the kernel's own HID driver and trigger a USB reset loop.
        let mut seen_usb_parents: HashSet<String> = HashSet::new();
        let mut devices: Vec<AsusDevice> = Vec::new();

        let mut enumerator = udev::Enumerator::new().map_err(|err| {
            warn!("{}", err);
            PlatformError::Udev("enumerator failed".into(), err)
        })?;

        enumerator.match_subsystem("hidraw").map_err(|err| {
            warn!("{}", err);
            PlatformError::Udev("match_subsystem failed".into(), err)
        })?;

        for device in enumerator
            .scan_devices()
            .map_err(|e| PlatformError::IoPath("enumerator".to_owned(), e))?
        {
            if let Ok(Some(usb_parent)) = device.parent_with_subsystem_devtype("usb", "usb_device")
            {
                let parent_path = usb_parent.syspath().to_string_lossy().to_string();
                if !seen_usb_parents.insert(parent_path) {
                    debug!("Skipping duplicate ASUS hidraw for USB parent already processed");
                    continue;
                }
            }

            devices.append(&mut Self::init_hid_devices(connection, device, handles.clone()).await?);
        }

        Ok(devices)
    }

    pub async fn find_all_devices(
        connection: &Connection,
        handles: Arc<Mutex<HashMap<String, Arc<Mutex<HidRaw>>>>>,
    ) -> Vec<AsusDevice> {
        let mut devices: Vec<AsusDevice> = Vec::new();
        // HID first, always
        if let Ok(devs) = &mut Self::init_all_hid(connection, handles.clone()).await {
            devices.append(devs);
        }
        devices
    }

    pub async fn new(connection: Connection) -> Result<Self, RogError> {
        let conn_copy = connection.clone();
        let hid_handles = Arc::new(Mutex::new(HashMap::new()));
        let devices = Self::find_all_devices(&conn_copy, hid_handles.clone()).await;
        info!("Found {} valid devices on startup", devices.len());
        let devices = Arc::new(Mutex::new(devices));
        let manager = Self {
            _dbus_connection: connection,
            _hid_handles: hid_handles.clone(),
        };

        // TODO: The /sysfs/ LEDs don't cause events, so they need to be manually
        // checked for and added

        let hid_handles_thread = hid_handles.clone();
        std::thread::spawn(move || {
            let mut monitor = MonitorBuilder::new()?.listen()?;
            let mut poll = Poll::new()?;
            let mut events = Events::with_capacity(1024);
            poll.registry()
                .register(&mut monitor, Token(0), Interest::READABLE)?;

            let rt = tokio::runtime::Runtime::new().expect("Unable to create Runtime");
            let _enter = rt.enter();
            loop {
                if poll.poll(&mut events, None).is_err() {
                    continue;
                }
                for event in monitor.iter() {
                    let action = event
                        .action()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();

                    let subsys = if let Some(subsys) = event.subsystem() {
                        subsys.to_string_lossy().to_string()
                    } else {
                        continue;
                    };

                    let devices = devices.clone();
                    let conn_copy = conn_copy.clone();
                    let hid_handles = hid_handles_thread.clone();
                    rt.block_on(async move {
                        if subsys == "hidraw" {
                            if action == "remove" {
                                // Key cleanup off the removed hidraw node itself, NOT the
                                // USB parent. By the time a `remove` uevent arrives the USB
                                // parent is usually already detached from sysfs, so
                                // `parent_with_subsystem_devtype` returns None; gating the
                                // cleanup on it meant we kept the `Arc<Mutex<HidRaw>>` (held
                                // by both the handle map and the live zbus object) alive, so
                                // the open hidraw `File` was never dropped. The kernel only
                                // frees a hidraw minor once no fd remains open on it, so every
                                // re-enumeration (s2idle resume, dock/undock) leaked one
                                // minor until the 64-entry pool was exhausted system-wide.
                                // The uevent always carries DEVNAME, so the devnode is the
                                // stable key (and is exactly what we store as `hid_key`).
                                let removed_node = event
                                    .device()
                                    .devnode()
                                    .map(|n| n.to_string_lossy().to_string());
                                if let Some(removed_node) = removed_node {
                                    // Tear down any zbus objects backed by this node.
                                    let removals: Vec<usize> = devices
                                        .lock()
                                        .await
                                        .iter()
                                        .enumerate()
                                        .filter_map(|(i, dev)| {
                                            if dev.hid_key.as_deref() == Some(removed_node.as_str())
                                            {
                                                Some(i)
                                            } else {
                                                None
                                            }
                                        })
                                        .collect();
                                    // Iter in reverse so as to not screw up indexing
                                    for index in removals.iter().rev() {
                                        let dev = devices.lock().await.remove(*index);
                                        let path = dev.dbus_path.clone();
                                        let res = match dev.device {
                                            DeviceHandle::Aura(_) => {
                                                conn_copy
                                                    .object_server()
                                                    .remove::<AuraZbus, _>(&path)
                                                    .await?
                                            }
                                        };
                                        info!("AuraManager removed: {path:?}, {res}");
                                    }
                                    // Always drop the shared handle for this node, even if no
                                    // AsusDevice referenced it, so the fd (and minor) is freed.
                                    if hid_handles.lock().await.remove(&removed_node).is_some() {
                                        info!("Dropped hid handle for {removed_node}");
                                    }
                                }
                            } else if action == "add"
                                && let Some(parent) =
                                    event.parent_with_subsystem_devtype("usb", "usb_device")?
                            {
                                // Guard against initialising a second hidraw interface for a
                                // USB device we already track. Without this, a USB reset
                                // (e.g. triggered by an earlier duplicate init) fires
                                // remove+add events that cause another duplicate init and a
                                // permanent reset loop.
                                if let Some(path) = dbus_path_for_dev(&parent)
                                    && devices.lock().await.iter().any(|d| d.dbus_path == path)
                                {
                                    debug!(
                                        "Hotplug add: device {path:?} already registered, skipping"
                                    );
                                    return Ok(());
                                }
                                let evdev = event.device();
                                if let Ok(mut new_devs) =
                                    Self::init_hid_devices(&conn_copy, evdev, hid_handles.clone())
                                        .await
                                        .map_err(|e| error!("Couldn't add new device: {e:?}"))
                                {
                                    devices.lock().await.append(&mut new_devs);
                                }
                            }
                        }
                        Ok::<(), RogError>(())
                    })
                    .map_err(|e| error!("{e:?}"))
                    .ok();
                }
            }
            // Required for return type on spawn
            #[allow(unreachable_code)]
            Ok::<(), RogError>(())
        });
        Ok(manager)
    }
}
