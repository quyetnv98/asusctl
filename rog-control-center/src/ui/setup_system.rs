use std::sync::{Arc, Mutex};

use concat_idents::concat_idents;
use log::{debug, error};
use rog_dbus::asus_armoury::AsusArmouryProxy;
use rog_dbus::zbus_platform::{PlatformProxy, PlatformProxyBlocking};
use rog_platform::asus_armoury::FirmwareAttribute;
use rog_platform::platform::Properties;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::show_toast;
use crate::config::Config;
use crate::zbus_proxies::{AppState, find_iface_async};
use crate::{MainWindow, SystemPageData, set_ui_callbacks};

pub fn setup_system_page(
    ui: &MainWindow,
    _config: Arc<Mutex<Config>>,
    app_state: Arc<Mutex<AppState>>,
) {
    let conn = zbus::blocking::Connection::system()
        .map_err(|e| error!("DBus system connection failed: {e:?}"))
        .unwrap();
    let platform = PlatformProxyBlocking::builder(&conn)
        .build()
        .map_err(|e| error!("PlatformProxy failed: {e:?}"))
        .unwrap();
    // let armoury_attrs =
    // find_iface::<AsusArmouryProxyBlocking>("xyz.ljones.AsusArmoury").unwrap();

    // Null everything before the setup step
    debug!("Defaulting system page values");
    ui.global::<SystemPageData>()
        .set_charge_control_end_threshold(-1.0);
    ui.global::<SystemPageData>()
        .set_charge_control_enabled(false);
    ui.global::<SystemPageData>().set_battery_health(-1);
    ui.global::<SystemPageData>()
        .set_battery_power_consumption(-1.0);
    ui.global::<SystemPageData>()
        .set_battery_status("Unknown".into());
    ui.global::<SystemPageData>()
        .set_battery_time_estimate("".into());
    ui.global::<SystemPageData>().set_platform_profile(-1);
    ui.global::<SystemPageData>().set_panel_overdrive(-1);
    ui.global::<SystemPageData>().set_boot_sound(-1);

    let has_dgpu = {
        let devices = rog_platform::gpu_pci::Device::find().unwrap_or_default();
        devices.iter().any(|d| d.is_dgpu())
            || rog_platform::gpu_pci::asus_dgpu_disable_exists()
            || rog_platform::gpu_pci::asus_gpu_mux_exists()
    };
    ui.global::<SystemPageData>().set_has_dgpu(has_dgpu);

    let cpu_model = rog_platform::cpu::get_cpu_model();
    let (igpu_model, dgpu_model) = rog_platform::gpu_pci::get_gpu_names();
    let has_igpu = igpu_model != "Integrated GPU" && !igpu_model.is_empty();

    ui.global::<SystemPageData>().set_cpu_name(cpu_model.into());
    ui.global::<SystemPageData>()
        .set_igpu_name(igpu_model.into());
    ui.global::<SystemPageData>()
        .set_dgpu_name(dgpu_model.into());
    ui.global::<SystemPageData>().set_has_igpu(has_igpu);

    if let Ok(sys_props) = platform
        .supported_properties()
        .map_err(|e| log::error!("Failed to get supported properties: {}", e))
    {
        log::debug!("Available system properties: {:?}", sys_props);
        if sys_props.contains(&Properties::ChargeControlEndThreshold) {
            ui.global::<SystemPageData>()
                .set_charge_control_end_threshold(60.0);
            ui.global::<SystemPageData>()
                .set_charge_control_enabled(true);
        }
    }

    let handle = ui.as_weak();
    tokio::spawn(async move {
        let mut prev_ticks = rog_platform::cpu::read_cpu_ticks();
        let mut power = rog_platform::power::AsusPower::new().ok();
        // `charge_mode` is read-only and changes with the charger, so poll it
        // from sysfs alongside the battery stats instead of waiting on D-Bus.
        let charge_mode_attr = rog_platform::asus_armoury::FirmwareAttributes::new()
            .charge_mode()
            .cloned();
        loop {
            let visible = app_state
                .try_lock()
                .map(|s| *s == AppState::MainWindowOpen)
                .unwrap_or(false);
            if !visible {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                continue;
            }

            if power.is_none() {
                power = rog_platform::power::AsusPower::new().ok();
            }
            let (has_bat, health, consumption, status, estimate_str) = if let Some(ref p) = power {
                if p.has_battery() {
                    let health = p.get_battery_health().unwrap_or(0) as i32;
                    let consumption = p.get_battery_power_consumption().unwrap_or(-1.0);
                    let status = p
                        .get_battery_status()
                        .unwrap_or_else(|_| "Unknown".to_string());
                    let estimate = p.get_battery_time_estimate().ok().flatten();
                    let est_str = if let Some((_, h, m)) = estimate {
                        if h > 0 {
                            format!("{}h {}m", h, m)
                        } else {
                            format!("{}m", m)
                        }
                    } else {
                        "".to_string()
                    };
                    (true, health, consumption, status, est_str)
                } else {
                    (false, -1, -1.0, "Unknown".to_string(), "".to_string())
                }
            } else {
                (false, -1, -1.0, "Unknown".to_string(), "".to_string())
            };

            let cpu_temp = rog_platform::cpu::get_cpu_temp();
            let gpu_telemetry = rog_platform::gpu_pci::get_gpu_telemetry();
            let gpu_temp = gpu_telemetry.dgpu_temp;
            let igpu_temp = gpu_telemetry.igpu_temp;
            let dgpu_suspended = gpu_telemetry.dgpu_suspended;
            let (cpu_fan, gpu_fan, _) = rog_platform::platform::get_fan_rpms();
            let cpu_freq = rog_platform::cpu::get_cpu_frequency_mhz();
            let ram_usage = rog_platform::cpu::get_ram_usage_pct();
            let gpu_usage = gpu_telemetry.dgpu_usage;
            let igpu_usage = gpu_telemetry.igpu_usage;

            let curr_ticks = rog_platform::cpu::read_cpu_ticks();
            let cpu_usage = if let (Some(p), Some(c)) = (&prev_ticks, &curr_ticks) {
                let idle_diff = c.idle.saturating_sub(p.idle) as f32;
                let total_diff = c.total.saturating_sub(p.total) as f32;
                if total_diff > 0.0 {
                    ((1.0 - (idle_diff / total_diff)) * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                }
            } else {
                0.0
            };
            prev_ticks = curr_ticks;

            let charge_mode = match charge_mode_attr.as_ref().map(|a| a.current_value()) {
                Some(Ok(rog_platform::asus_armoury::AttrValue::Integer(v))) => v,
                _ => -1,
            };

            let success = handle.upgrade_in_event_loop(move |ui| {
                let data = ui.global::<SystemPageData>();
                if has_bat {
                    data.set_battery_health(health);
                    data.set_battery_power_consumption(consumption);
                    data.set_battery_status(status.into());
                    data.set_battery_time_estimate(estimate_str.into());
                data.set_charge_mode(charge_mode);
                } else {
                    data.set_battery_health(-1);
                }
                data.set_cpu_temp_val(cpu_temp);
                data.set_gpu_temp_val(gpu_temp);
                data.set_igpu_temp_val(igpu_temp);
                data.set_dgpu_suspended(dgpu_suspended);
                data.set_cpu_usage_val(cpu_usage);
                data.set_gpu_usage_val(gpu_usage);
                data.set_igpu_usage_val(igpu_usage);
                data.set_ram_usage_val(ram_usage);
                data.set_cpu_freq_mhz(cpu_freq);
                data.set_cpu_fan_rpm(cpu_fan);
                data.set_gpu_fan_rpm(gpu_fan);
            });

            if success.is_err() {
                break;
            }

            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    });
}

macro_rules! init_property {
    ($property:ident, $handle:expr, $value:expr) => {{
        concat_idents!(setter = set_, $property {
            $handle.global::<SystemPageData>().setter($value);
        });
    }};
}

// For handling callbacks from UI value changes
macro_rules! setup_callback {
    ($property:ident, $handle:expr, $attr:expr) => {
        let handle_copy = $handle.as_weak();
        let proxy_copy = $attr.clone();
        concat_idents!(on_callback = on_cb_, $property {
            $handle
                .global::<SystemPageData>()
                .on_callback(move |v| {
                    let handle_copy = handle_copy.clone();
                    let proxy_copy = proxy_copy.clone();
                    tokio::spawn(async move {
                        show_toast(
                            format!("{} successfully set to {}", stringify!($property), v).into(),
                            format!("Setting {} failed", stringify!($property)).into(),
                            handle_copy,
                            proxy_copy.set_current_value(v).await,
                        );
                    });
                });
        });
    };
}

macro_rules! setup_external {
    ($property:ident, $handle:expr, $attr:expr, $value:expr) => {{
        // EXTERNAL CHANGES
        let handle_copy = $handle.as_weak();
        let proxy_copy = $attr.clone();
        concat_idents!(setter = set_, $property {
            tokio::spawn(async move {
                let mut x = proxy_copy.receive_current_value_changed().await;
                use futures_util::StreamExt;
                while let Some(e) = x.next().await {
                    if let Ok(out) = e.get().await {
                        handle_copy
                            .upgrade_in_event_loop(move |handle| {
                                handle
                                    .global::<SystemPageData>()
                                    .setter(out);
                            })
                            .ok();
                    }
                }
            });
        });
    }};
}

// This macro expects are consistent naming between proxy calls and slint
// globals
#[macro_export]
macro_rules! set_ui_props_async {
    ($ui:ident, $proxy:ident, $global:ident, $proxy_fn:ident) => {
        if let Ok(value) = $proxy.$proxy_fn().await {
            $ui.upgrade_in_event_loop(move |handle| {
                concat_idents::concat_idents!(set = set_, $proxy_fn {
                    handle.global::<$global>().set(value.into());
                });
            }).ok();
        }
    };
}

pub fn setup_system_page_callbacks(ui: &MainWindow, _states: Arc<Mutex<Config>>) {
    // This tokio spawn exists only to prevent blocking the UI, and to enable use of
    // async zbus interfaces
    let handle = ui.as_weak();

    tokio::spawn(async move {
        // Create the connections/proxies here to prevent future delays in process
        let conn = match zbus::Connection::system().await {
            Ok(c) => c,
            Err(e) => {
                log::error!("Failed to connect to system bus: {e}");
                return;
            }
        };
        let platform = match PlatformProxy::builder(&conn).build().await {
            Ok(p) => p,
            Err(e) => {
                log::error!("Failed to create platform proxy: {e}");
                return;
            }
        };
        debug!("Setting up system page profile callbacks");
        set_ui_props_async!(
            handle,
            platform,
            SystemPageData,
            charge_control_end_threshold
        );

        let platform_copy = platform.clone();
        if let Ok(mut value) = platform.platform_profile_choices().await {
            debug!("Available platform profile choices: {:?}", value);
            handle
                .upgrade_in_event_loop(move |handle| {
                    value.sort();
                    let translate: Vec<SharedString> = handle
                        .global::<SystemPageData>()
                        .get_platform_profile_choices()
                        .iter()
                        .collect();
                    let mut indexes = Vec::new();
                    let strings: Vec<SharedString> = value
                        .iter()
                        .filter_map(|p| {
                            let index = i32::from(*p) as usize;
                            if index < translate.len() {
                                indexes.push(index as i32);
                                Some(translate[index].clone())
                            } else {
                                None
                            }
                        })
                        .collect();
                    let choices = ModelRc::new(VecModel::from(strings));
                    handle
                        .global::<SystemPageData>()
                        .set_platform_profile_choices(choices);
                    handle
                        .global::<SystemPageData>()
                        .set_platform_profile_indexes(ModelRc::from(indexes.as_slice()));

                    // Set current only after setting the choices up
                    let handle = handle.as_weak();
                    tokio::spawn(async move {
                        if let Ok(value) = platform_copy.platform_profile().await {
                            let profile_value = <i32>::from(value);
                            handle
                                .upgrade_in_event_loop(move |handle| {
                                    if let Some(position) =
                                        indexes.iter().position(|&index| index == profile_value)
                                    {
                                        handle
                                            .global::<SystemPageData>()
                                            .set_platform_profile(position as i32);
                                    }
                                })
                                .ok();
                        }
                    });
                })
                .ok();
        }

        set_ui_props_async!(
            handle,
            platform,
            SystemPageData,
            platform_profile_linked_epp
        );
        set_ui_props_async!(handle, platform, SystemPageData, profile_balanced_epp);
        set_ui_props_async!(handle, platform, SystemPageData, profile_performance_epp);
        set_ui_props_async!(handle, platform, SystemPageData, profile_quiet_epp);
        set_ui_props_async!(
            handle,
            platform,
            SystemPageData,
            platform_profile_on_battery
        );
        set_ui_props_async!(
            handle,
            platform,
            SystemPageData,
            change_platform_profile_on_battery
        );
        set_ui_props_async!(handle, platform, SystemPageData, platform_profile_on_ac);
        set_ui_props_async!(
            handle,
            platform,
            SystemPageData,
            change_platform_profile_on_ac
        );


        let platform_copy = platform.clone();
        handle
            .upgrade_in_event_loop(move |handle| {
                debug!("Setting up system page standard callbacks");

                let handle_copy = handle.as_weak();
                let proxy_copy = platform_copy.clone();
                handle
                    .global::<SystemPageData>()
                    .on_cb_platform_profile(move |value| {
                        let proxy_copy = proxy_copy.clone();
                        let handle_copy = handle_copy.clone();
                        tokio::spawn(async move {
                            show_toast(
                                format!("Throttle policy set to {}", value).into(),
                                "Setting Throttle policy failed".into(),
                                handle_copy,
                                proxy_copy.set_platform_profile(value.into()).await,
                            );
                        });
                    });

                let handle_copy = handle.as_weak();
                let proxy_copy = platform_copy.clone();
                // spawn required since the while let never exits
                tokio::spawn(async move {
                    let mut x = proxy_copy.receive_platform_profile_changed().await;
                    use futures_util::StreamExt;
                    while let Some(e) = x.next().await {
                        if let Ok(out) = e.get().await {
                            handle_copy
                                .upgrade_in_event_loop(move |handle| {
                                    let indexes = handle
                                        .global::<SystemPageData>()
                                        .get_platform_profile_indexes();
                                    handle
                                        .global::<SystemPageData>()
                                        .set_platform_profile(out as i32);
                                    let profile_value = <i32>::from(out);
                                    if let Some(position) =
                                        indexes.iter().position(|index| index == profile_value)
                                    {
                                        handle
                                            .global::<SystemPageData>()
                                            .set_platform_profile(position as i32);
                                    }
                                })
                                .ok();
                        }
                    }
                });

                set_ui_callbacks!(handle,
                    SystemPageData(as f32),
                    platform_copy.charge_control_end_threshold(as u8),
                    "Charge limit successfully set to {}",
                    "Setting Charge limit failed"
                );
                // set_ui_callbacks!(handle,
                //     SystemPageData(as i32),
                //     platform_copy.platform_profile(.into()),
                //     "Throttle policy set to {}",
                //     "Setting Throttle policy failed"
                // );
                set_ui_callbacks!(handle,
                    SystemPageData(as i32),
                    platform_copy.profile_balanced_epp(.into()),
                    "Throttle policy EPP set to {}",
                    "Setting Throttle policy EPP failed"
                );
                set_ui_callbacks!(handle,
                    SystemPageData(as i32),
                    platform_copy.profile_performance_epp(.into()),
                    "Throttle policy EPP set to {}",
                    "Setting Throttle policy EPP failed"
                );
                set_ui_callbacks!(handle,
                    SystemPageData(as i32),
                    platform_copy.profile_quiet_epp(.into()),
                    "Throttle policy EPP set to {}",
                    "Setting Throttle policy EPP failed"
                );
                set_ui_callbacks!(
                    handle,
                    SystemPageData(),
                    platform_copy.platform_profile_linked_epp(),
                    "Throttle policy linked to EPP: {}",
                    "Setting Throttle policy linked to EPP failed"
                );
                set_ui_callbacks!(handle,
                    SystemPageData(as i32),
                    platform_copy.platform_profile_on_ac(.into()),
                    "Throttle policy on AC set to {}",
                    "Setting Throttle policy on AC failed"
                );
                set_ui_callbacks!(handle,
                    SystemPageData(as bool),
                    platform_copy.change_platform_profile_on_ac(.into()),
                    "Throttle policy on AC enabled: {}",
                    "Setting Throttle policy on AC failed"
                );
                set_ui_callbacks!(handle,
                    SystemPageData(as i32),
                    platform_copy.platform_profile_on_battery(.into()),
                    "Throttle policy on battery set to {}",
                    "Setting Throttle policy on battery failed"
                );
                set_ui_callbacks!(handle,
                    SystemPageData(as bool),
                    platform_copy.change_platform_profile_on_battery(.into()),
                    "Throttle policy on battery enabled: {}",
                    "Setting Throttle policy on AC failed"
                );

            })
            .ok();

        let armoury_attrs;
        if let Ok(attrs) = find_iface_async::<AsusArmouryProxy>("xyz.ljones.AsusArmoury").await {
            debug!("Found AsusArmoury interfaces");
            armoury_attrs = attrs;
            handle
                .upgrade_in_event_loop(|ui| {
                    ui.global::<SystemPageData>().set_asus_armoury_loaded(true)
                })
                .ok();
        } else {
            error!(
                "The kernel module asus-armoury is required, if you do not have this you will \
                 need to either build or install a kernel which includes the patchwork. This \
                 driver is in process of being upstreamed"
            );
            return;
        }

        for attr in armoury_attrs {
            if let Ok(value) = attr.current_value().await {
                if let Ok(name) = attr.name().await {
                    debug!("Setting up {} = {value}", <&str>::from(name));
                    handle
                        .upgrade_in_event_loop(move |handle| match name {
                            // GA502IU only exposes these two user-facing toggles
                            FirmwareAttribute::BootSound => {
                                init_property!(boot_sound, handle, value);
                                setup_callback!(boot_sound, handle, attr);
                                setup_external!(boot_sound, handle, attr, value)
                            }
                            FirmwareAttribute::PanelOverdrive => {
                                init_property!(panel_overdrive, handle, value);
                                setup_callback!(panel_overdrive, handle, attr);
                                setup_external!(panel_overdrive, handle, attr, value)
                            }
                            _ => {}
                        })
                        .ok();
                } else {
                    error!("Attribute with no name, skipping");
                }
            }
        }
    });
}
