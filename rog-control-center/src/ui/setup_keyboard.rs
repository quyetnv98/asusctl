//! Keyboard backlight page for the GA502IU (0x1866 single-colour keyboard).
//!
//! Only brightness and the `Keyboard` zone power states are exposed; the
//! hardware has no RGB modes, zones or per-key lighting.

use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use log::{debug, error, info};
use rog_aura::PowerZones;
use rog_aura::keyboard::{AuraPowerState, LaptopAuraPower};
use rog_dbus::zbus_aura::AuraProxy;
use slint::{ComponentHandle, Weak};

use crate::config::Config;
use crate::ui::show_toast;
use crate::{KeyboardPageData, MainWindow, set_ui_callbacks};

async fn find_aura_iface() -> Result<AuraProxy<'static>, Box<dyn std::error::Error>> {
    let conn = zbus::Connection::system().await?;
    let mgr = zbus::fdo::ObjectManagerProxy::new(&conn, "xyz.ljones.Asusd", "/").await?;
    let objs = mgr.get_managed_objects().await?;
    let path = objs
        .iter()
        .find(|(_, ifaces)| ifaces.keys().any(|k| k.as_str() == "xyz.ljones.Aura"))
        .map(|(p, _)| p.clone())
        .ok_or("No Aura interface")?;
    AuraProxy::builder(&conn)
        .path(path)?
        .destination("xyz.ljones.Asusd")?
        .build()
        .await
        .map_err(Into::into)
}

fn keyboard_state(power: &LaptopAuraPower) -> Option<AuraPowerState> {
    power
        .states
        .iter()
        .find(|s| s.zone == PowerZones::Keyboard)
        .or_else(|| power.states.first())
        .copied()
}

fn push_power_to_ui(handle: &Weak<MainWindow>, power: &LaptopAuraPower) {
    let Some(state) = keyboard_state(power) else {
        return;
    };
    handle
        .upgrade_in_event_loop(move |h| {
            let g = h.global::<KeyboardPageData>();
            g.set_power_boot(state.boot);
            g.set_power_awake(state.awake);
            g.set_power_sleep(state.sleep);
            g.set_power_available(true);
        })
        .map_err(|e| error!("{e}"))
        .ok();
}

pub fn setup_keyboard_page(ui: &MainWindow, _config: Arc<Mutex<Config>>) {
    let handle = ui.as_weak();
    tokio::spawn(async move {
        let Ok(aura) = find_aura_iface().await else {
            info!("No keyboard aura interface");
            return;
        };

        if let Ok(value) = aura.brightness().await {
            handle
                .upgrade_in_event_loop(move |h| {
                    h.global::<KeyboardPageData>().set_brightness(value.into());
                })
                .ok();
        }
        if let Ok(power) = aura.led_power().await {
            push_power_to_ui(&handle, &power);
        }

        let proxy = aura.clone();
        let weak = handle.clone();
        handle
            .upgrade_in_event_loop(move |h| {
                set_ui_callbacks!(h,
                    KeyboardPageData(.into()),
                    proxy.brightness(.into()),
                    "Keyboard brightness set to {}",
                    "Setting keyboard brightness failed"
                );

                let proxy_power = proxy.clone();
                h.global::<KeyboardPageData>()
                    .on_cb_led_power(move |boot, awake, sleep| {
                        let w = weak.clone();
                        let p = proxy_power.clone();
                        tokio::spawn(async move {
                            let mut power = p.led_power().await.unwrap_or_default();
                            if !power.states.iter().any(|s| s.zone == PowerZones::Keyboard) {
                                power.states.push(AuraPowerState::default());
                            }
                            for s in power
                                .states
                                .iter_mut()
                                .filter(|s| s.zone == PowerZones::Keyboard)
                            {
                                s.boot = boot;
                                // No separate shutdown bit on 0x1866, keep in sync
                                s.shutdown = boot;
                                s.awake = awake;
                                s.sleep = sleep;
                            }
                            show_toast(
                                "Keyboard power states updated".into(),
                                "Setting keyboard power states failed".into(),
                                w,
                                p.set_led_power(power).await,
                            );
                        });
                    });
            })
            .map_err(|e| error!("{e}"))
            .ok();

        // Follow changes made elsewhere (asusctl, hotkeys)
        let mut stream = aura.receive_led_power_changed().await;
        while let Some(e) = stream.next().await {
            if let Ok(power) = e.get().await {
                push_power_to_ui(&handle, &power);
            }
        }
        debug!("Keyboard power stream ended");
    });
}
