use std::fmt;
use std::str::FromStr;

use argh::FromArgs;
use rog_aura::error::Error;

/// GA502IU (0x1866 keyboard) exposes a single `Keyboard` power zone. Options
/// that are not given keep their current value. On this keyboard the boot bit
/// also covers shutdown, so there is no separate shutdown option.
#[derive(FromArgs, Debug, Clone, Default)]
#[argh(
    subcommand,
    name = "power",
    description = "keyboard backlight power states"
)]
pub struct LedPowerCommand {
    #[argh(option, description = "backlight on while awake <true/false>")]
    pub awake: Option<bool>,

    #[argh(option, description = "backlight on during boot/shutdown <true/false>")]
    pub boot: Option<bool>,

    #[argh(option, description = "backlight on while suspended <true/false>")]
    pub sleep: Option<bool>,
}

impl LedPowerCommand {
    pub fn is_empty(&self) -> bool {
        self.awake.is_none() && self.boot.is_none() && self.sleep.is_none()
    }
}

/// Keyboard brightness argument helper
#[derive(Debug, Clone)]
pub struct LedBrightness {
    level: Option<u8>,
}

impl LedBrightness {
    pub fn new(level: Option<u8>) -> Self {
        LedBrightness { level }
    }

    pub fn level(&self) -> Option<u8> {
        self.level
    }
}

impl FromStr for LedBrightness {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.to_lowercase();
        match s.as_str() {
            "off" => Ok(Self::new(Some(0x00))),
            "low" => Ok(Self::new(Some(0x01))),
            "med" => Ok(Self::new(Some(0x02))),
            "high" => Ok(Self::new(Some(0x03))),
            _ => Err(Error::ParseBrightness),
        }
    }
}

impl fmt::Display for LedBrightness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self.level {
            Some(0x00) => "off",
            Some(0x01) => "low",
            Some(0x02) => "med",
            Some(0x03) => "high",
            _ => "unknown",
        };
        write!(f, "{}", s)
    }
}
