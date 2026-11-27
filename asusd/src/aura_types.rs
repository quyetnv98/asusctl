use std::sync::Arc;

use log::{debug, error, info};
use rog_aura::AuraDeviceType;
use rog_platform::hid_raw::HidRaw;
use rog_platform::keyboard_led::KeyboardBacklight;
use tokio::sync::Mutex;

use crate::aura_laptop::Aura;
use crate::aura_laptop::config::AuraConfig;
use crate::error::RogError;

/// GA502IU only has the pre-2021 0x1866 N-KEY keyboard (single colour
/// backlight), so the only device this daemon manages is laptop Aura.
#[derive(Clone)]
pub enum DeviceHandle {
    Aura(Aura),
}

impl DeviceHandle {
    pub async fn maybe_laptop_aura(
        device: Option<Arc<Mutex<HidRaw>>>,
        prod_id: &str,
    ) -> Result<Self, RogError> {
        debug!("Testing for laptop aura");
        let aura_type = AuraDeviceType::from(prod_id);
        if !matches!(aura_type, AuraDeviceType::LaptopKeyboardPre2021) {
            log::info!("Unknown or invalid laptop aura: {prod_id:?}, skipping");
            return Err(RogError::NotFound("No laptop aura device".to_string()));
        }
        info!("Found laptop aura type {prod_id:?}");

        let backlight = KeyboardBacklight::new()
            .map_err(|e| error!("Keyboard backlight error: {e:?}"))
            .map_or(None, |k| {
                info!("Found sysfs backlight control");
                Some(Arc::new(Mutex::new(k)))
            });

        // Load saved mode, colours, brightness, power from disk; apply on reload
        let mut config = AuraConfig::load_and_update_config(prod_id);
        config.led_type = aura_type;
        let aura = Aura {
            hid: device,
            backlight,
            config: Arc::new(Mutex::new(config)),
        };
        aura.do_initialization().await?;
        Ok(Self::Aura(aura))
    }
}
