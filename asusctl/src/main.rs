use std::process::Command;

use aura_cli::LedPowerCommand;
use dmi_id::DMIID;
use env_logger::Env;
use fan_curve_cli::FanCurveCommand;
use log::{error, info};
use rog_aura::PowerZones;
use rog_aura::keyboard::AuraPowerState;
use rog_dbus::asus_armoury::AsusArmouryProxyBlocking;
use rog_dbus::find_iface_blocking;
use rog_dbus::list_iface_blocking;
use rog_dbus::zbus_aura::AuraProxyBlocking;
use rog_dbus::zbus_fan_curves::FanCurvesProxyBlocking;
use rog_dbus::zbus_platform::PlatformProxyBlocking;
use rog_platform::platform::{PlatformProfile, Properties};
use rog_profiles::error::ProfileError;
use ron::ser::PrettyConfig;
use zbus::blocking::Connection;

use crate::cli_opts::*;

mod aura_cli;
mod cli_opts;
mod fan_curve_cli;

fn main() {
    // Ensure tracing spans are quiet by default unless user overrides
    env_logger::Builder::from_env(
        Env::default().default_filter_or("warn,tracing=error,zbus=error"),
    )
    .format_timestamp(None)
    .init();

    let parsed: CliStart = argh::from_env();

    let conn = match Connection::system() {
        Ok(c) => c,
        Err(e) => {
            error!("Could not connect to D-Bus system bus: {e}\nIs dbus-daemon running?");
            return;
        }
    };
    if let Ok(platform_proxy) = PlatformProxyBlocking::new(&conn).map_err(|e| {
        check_service("asusd");
        println!("\nError: {e}\n");
        print_info();
    }) {
        let asusd_version = match platform_proxy.version() {
            Ok(version) => version,
            Err(e) => {
                error!(
                    "Could not get asusd version: {e:?}\nIs asusd.service running? {}",
                    check_service("asusd")
                );
                return;
            }
        };

        let self_version = env!("CARGO_PKG_VERSION");
        if asusd_version != self_version {
            println!("Version mismatch: asusctl = {self_version}, asusd = {asusd_version}");
            return;
        }

        let supported_properties = match platform_proxy.supported_properties() {
            Ok(props) => props,
            Err(e) => {
                error!("Could not get supported properties: {e:?}");
                return;
            }
        };
        let supported_interfaces = match list_iface_blocking() {
            Ok(ifaces) => ifaces,
            Err(e) => {
                error!("Could not get supported interfaces: {e:?}");
                return;
            }
        };

        if let Err(err) = do_parsed(&parsed, &supported_interfaces, &supported_properties, conn) {
            print_error_help(&*err, &supported_interfaces, &supported_properties);
        }
    }
}

fn print_error_help(
    err: &dyn std::error::Error,
    supported_interfaces: &[String],
    supported_properties: &[Properties],
) {
    check_service("asusd");
    println!("\nError: {}\n", err);
    print_info();
    println!();
    println!("Supported interfaces:\n\n{:#?}\n", supported_interfaces);
    println!(
        "Supported properties on Platform:\n\n{:#?}\n",
        supported_properties
    );
}

fn print_info() {
    let dmi = DMIID::new().unwrap_or_default();
    let board_name = dmi.board_name;
    let prod_family = dmi.product_family;
    println!("Software version: {}", env!("CARGO_PKG_VERSION"));
    println!("  Product family: {}", prod_family.trim());
    println!("      Board name: {}", board_name.trim());
}

fn check_service(name: &str) -> bool {
    if name != "asusd" && !check_systemd_unit_enabled(name) {
        println!(
            "\n\x1b[0;31m{} is not enabled, enable it with `systemctl enable {}\x1b[0m",
            name, name
        );
        return true;
    } else if !check_systemd_unit_active(name) {
        println!(
            "\n\x1b[0;31m{} is not running, start it with `systemctl start {}\x1b[0m",
            name, name
        );
        return true;
    }
    false
}

fn do_parsed(
    parsed: &CliStart,
    supported_interfaces: &[String],
    supported_properties: &[Properties],
    conn: Connection,
) -> Result<(), Box<dyn std::error::Error>> {
    match &parsed.command {
        CliCommand::Aura(a) => match &a.command {
            crate::cli_opts::AuraSubCommand::Power(pow) => handle_led_power(pow)?,
        },
        CliCommand::Brightness(cmd) => handle_brightness(cmd)?,
        CliCommand::Profile(cmd) => handle_throttle_profile(&conn, supported_properties, cmd)?,
        CliCommand::FanCurve(cmd) => handle_fan_curve(&conn, cmd)?,
        CliCommand::Armoury(cmd) => handle_armoury_command(cmd)?,
        CliCommand::Battery(cmd) => handle_battery(cmd, &conn)?,
        CliCommand::Info(info_opt) => {
            handle_info(info_opt, supported_interfaces, supported_properties)?
        }
    }

    Ok(())
}

fn handle_battery(
    cmd: &BatteryCommand,
    conn: &Connection,
) -> Result<(), Box<dyn std::error::Error>> {
    match &cmd.command {
        BatterySubCommand::Limit(l) => {
            let proxy = PlatformProxyBlocking::new(conn)?;
            proxy.set_charge_control_end_threshold(l.limit)?;
        }
        BatterySubCommand::OneShot(o) => {
            let proxy = PlatformProxyBlocking::new(conn)?;
            if let Some(p) = o.percent {
                proxy.set_charge_control_end_threshold(p)?;
            }
            proxy.one_shot_full_charge()?;
        }
        BatterySubCommand::Info(_) => {
            let proxy = PlatformProxyBlocking::new(conn)?;
            let limit = proxy.charge_control_end_threshold()?;
            println!("Current battery charge limit: {}%", limit);
        }
    }

    Ok(())
}

fn handle_info(
    info_opt: &InfoCommand,
    supported_interfaces: &[String],
    supported_properties: &[Properties],
) -> Result<(), Box<dyn std::error::Error>> {
    println!("asusctl v{}", env!("CARGO_PKG_VERSION"));
    println!();
    print_info();
    println!();

    if info_opt.show_supported {
        println!("Supported Core Functions:\n{:#?}", supported_interfaces);
        println!(
            "Supported Platform Properties:\n{:#?}",
            supported_properties
        );
        if let Ok(aura) = find_iface_blocking::<AuraProxyBlocking>("xyz.ljones.Aura") {
            if let Some(first_aura) = aura.first() {
                let bright = first_aura.supported_brightness()?;
                let power = first_aura.led_power()?;
                println!("Supported Keyboard Brightness:\n{:#?}", bright);
                println!("Keyboard Power States:\n{:#?}", power.states);
            } else {
                println!("No aura interface found");
            }
        } else {
            println!("No aura interface found");
        }
    }

    Ok(())
}

fn handle_brightness(cmd: &BrightnessCommand) -> Result<(), Box<dyn std::error::Error>> {
    let Ok(aura_proxies) = find_iface_blocking::<AuraProxyBlocking>("xyz.ljones.Aura") else {
        println!("No aura interface found");
        return Ok(());
    };

    match &cmd.command {
        BrightnessSubCommand::Set(s) => {
            for aura in aura_proxies.iter() {
                if let Some(level) = s.level.level() {
                    aura.set_brightness(rog_aura::LedBrightness::from(level))?;
                } else {
                    let current = aura.brightness()?;
                    println!("Current keyboard led brightness: {current:?}");
                }
            }
        }
        BrightnessSubCommand::Get(_) => {
            for aura in aura_proxies.iter() {
                let level = aura.brightness()?;
                println!("Current keyboard led brightness: {level:?}");
            }

            return Ok(());
        }
        BrightnessSubCommand::Next(_) => {
            for aura in aura_proxies.iter() {
                let brightness = aura.brightness()?;
                aura.set_brightness(brightness.next())?;
            }
        }
        BrightnessSubCommand::Prev(_) => {
            for aura in aura_proxies.iter() {
                let brightness = aura.brightness()?;
                aura.set_brightness(brightness.prev())?;
            }
        }
    }

    Ok(())
}

fn handle_led_power(power: &LedPowerCommand) -> Result<(), Box<dyn std::error::Error>> {
    let aura = find_iface_blocking::<AuraProxyBlocking>("xyz.ljones.Aura")?;
    for aura in aura {
        let mut states = aura.led_power()?;
        if power.is_empty() {
            println!("Keyboard power states:");
            for s in &states.states {
                println!(
                    "  {:?}: boot/shutdown={} awake={} sleep={}",
                    s.zone, s.boot, s.awake, s.sleep
                );
            }
            println!("\nRun 'asusctl aura power --help' to change them");
            continue;
        }

        if !states.states.iter().any(|s| s.zone == PowerZones::Keyboard) {
            states.states.push(AuraPowerState {
                zone: PowerZones::Keyboard,
                ..Default::default()
            });
        }
        for state in states
            .states
            .iter_mut()
            .filter(|s| s.zone == PowerZones::Keyboard)
        {
            state.boot = power.boot.unwrap_or(state.boot);
            state.awake = power.awake.unwrap_or(state.awake);
            state.sleep = power.sleep.unwrap_or(state.sleep);
            // The 0x1866 keyboard has no separate shutdown bit; keep it in sync
            state.shutdown = state.boot;
        }
        aura.set_led_power(states)?;
    }
    Ok(())
}

fn handle_throttle_profile(
    conn: &Connection,
    supported: &[Properties],
    cmd: &ProfileCommand,
) -> Result<(), Box<dyn std::error::Error>> {
    if !supported.contains(&Properties::ThrottlePolicy) {
        println!("Profiles not supported by either this kernel or by the laptop.");
        return Err(ProfileError::NotSupported.into());
    }

    let proxy = PlatformProxyBlocking::new(conn)?;
    let current = proxy.platform_profile()?;
    let choices = proxy.platform_profile_choices()?;

    match &cmd.command {
        crate::cli_opts::ProfileSubCommand::Next(_) => {
            proxy.set_platform_profile(PlatformProfile::next(current, &choices))?;
        }
        crate::cli_opts::ProfileSubCommand::Set(s) => {
            if !s.ac && !s.battery {
                proxy.set_platform_profile(s.profile)?;
            } else {
                if s.ac {
                    proxy.set_platform_profile_on_ac(s.profile)?;
                }
                if s.battery {
                    proxy.set_platform_profile_on_battery(s.profile)?;
                }
            }
        }
        crate::cli_opts::ProfileSubCommand::List(_) => {
            for p in &choices {
                println!("{:?}", p);
            }
        }
        crate::cli_opts::ProfileSubCommand::Get(_) => {
            println!("Active profile: {current:?}");
            println!();
            println!("AC profile {:?}", proxy.platform_profile_on_ac()?);
            println!("Battery profile {:?}", proxy.platform_profile_on_battery()?);
        }
    }

    Ok(())
}

fn handle_fan_curve(
    conn: &Connection,
    cmd: &FanCurveCommand,
) -> Result<(), Box<dyn std::error::Error>> {
    let Ok(fan_proxy) = FanCurvesProxyBlocking::new(conn).map_err(|e| {
        println!("Fan-curves not supported by either this kernel or by the laptop: {e:?}");
    }) else {
        return Err(ProfileError::NotSupported.into());
    };

    if !cmd.get_enabled && !cmd.default && cmd.mod_profile.is_none() {
        println!("Missing arg or command; run 'asusctl fan-curve --help' for usage");
        return Ok(());
    }

    if (cmd.enable_fan_curves.is_some() || cmd.fan.is_some() || cmd.data.is_some())
        && cmd.mod_profile.is_none()
    {
        println!(
            "--enable-fan-curves, --enable-fan-curve, --fan, and --data options require \
             --mod-profile"
        );
        return Ok(());
    }

    let plat_proxy = PlatformProxyBlocking::new(conn)?;
    if cmd.get_enabled {
        let profile = plat_proxy.platform_profile()?;
        let curves = fan_proxy.fan_curve_data(profile)?;
        for curve in curves.iter() {
            println!("{}", String::from(curve));
        }
    }

    if cmd.default {
        let active = plat_proxy.platform_profile()?;
        fan_proxy.set_curves_to_defaults(active)?;
    }

    if let Some(profile) = cmd.mod_profile {
        if cmd.enable_fan_curves.is_none() && cmd.data.is_none() {
            let data = fan_proxy.fan_curve_data(profile)?;
            let ron = ron::ser::to_string_pretty(&data, PrettyConfig::new().depth_limit(4))?;
            println!("\nFan curves for {:?}\n\n{}", profile, ron);
        }

        if let Some(enabled) = cmd.enable_fan_curves {
            fan_proxy.set_fan_curves_enabled(profile, enabled)?;
        }

        if let Some(enabled) = cmd.enable_fan_curve {
            if let Some(fan) = cmd.fan {
                fan_proxy.set_profile_fan_curve_enabled(profile, fan, enabled)?;
            } else {
                println!(
                    "--enable-fan-curves, --enable-fan-curve, --fan, and --data options require \
                     --mod-profile"
                );
            }
        }

        if let Some(mut curve) = cmd.data.clone() {
            let fan = cmd.fan.unwrap_or_default();
            curve.set_fan(fan);
            fan_proxy.set_fan_curve(profile, curve)?;
        }
    }

    Ok(())
}

fn check_systemd_unit_active(name: &str) -> bool {
    if let Ok(out) = Command::new("systemctl")
        .arg("is-active")
        .arg(name)
        .output()
    {
        let buf = String::from_utf8_lossy(&out.stdout);
        return !buf.contains("inactive") && !buf.contains("failed");
    }
    false
}

fn check_systemd_unit_enabled(name: &str) -> bool {
    if let Ok(out) = Command::new("systemctl")
        .arg("is-enabled")
        .arg(name)
        .output()
    {
        let buf = String::from_utf8_lossy(&out.stdout);
        return buf.contains("enabled") || buf.contains("linked");
    }
    false
}

fn print_firmware_attr(attr: &AsusArmouryProxyBlocking) -> Result<(), Box<dyn std::error::Error>> {
    let name = attr.name()?;
    println!("{}:", <&str>::from(name));

    // Be resilient to DBus read failures: if any read fails, show "unavailable"
    let attrs = attr.available_attrs().unwrap_or_default();

    let has_min = attrs.contains(&"min_value".to_string());
    let has_max = attrs.contains(&"max_value".to_string());
    let has_current = attrs.contains(&"current_value".to_string());
    let has_possible = attrs.contains(&"possible_values".to_string());
    let has_default = attrs.contains(&"default_value".to_string());

    if has_current && (has_min || has_max) {
        let c = attr.current_value().ok();
        let min = if has_min { attr.min_value().ok() } else { None };
        let max = if has_max { attr.max_value().ok() } else { None };
        match (min, c, max) {
            (Some(min), Some(c), Some(max)) => println!("  current: {min}..[{c}]..{max}"),
            (Some(min), Some(c), None) => println!("  current: {min}..[{c}]"),
            (None, Some(c), Some(max)) => println!("  current: [{c}]..{max}"),
            _ => println!("  current: unavailable"),
        }

        if has_default {
            match attr.default_value().ok() {
                Some(d) => println!("  default: {}\n", d),
                None => println!("  default: unavailable\n"),
            }
        } else {
            println!();
        }
    } else if has_possible && has_current {
        let c = attr.current_value().ok();
        let v = attr.possible_values().ok();
        if let (Some(c), Some(v)) = (c, v) {
            for p in v.iter().enumerate() {
                if p.0 == 0 {
                    print!("  current: [");
                }
                if *p.1 == c {
                    print!("({c})");
                } else {
                    print!("{}", p.1);
                }
                if p.0 < v.len() - 1 {
                    print!(",");
                }
                if p.0 == v.len() - 1 {
                    print!("]");
                }
            }
            if has_default {
                match attr.default_value().ok() {
                    Some(d) => println!("  default: {}\n", d),
                    None => println!("  default: unavailable\n"),
                }
            } else {
                println!("\n");
            }
        } else {
            println!("  current: unavailable\n");
        }
    } else if has_current {
        match attr.current_value().ok() {
            Some(c) => println!("  current: {c}\n"),
            None => println!("  current: unavailable\n"),
        }
    } else {
        println!("  unavailable\n");
    }

    Ok(())
}

// `unknown_lints` is silenced first so older toolchains (rustc 1.85) don't
// reject the newer lint names while newer ones still honor them.
#[allow(unknown_lints, clippy::manual_is_multiple_of, clippy::nonminimal_bool)]
fn handle_armoury_command(cmd: &ArmouryCommand) -> Result<(), Box<dyn std::error::Error>> {
    // If nested subcommand provided, handle set/get/list.
    match &cmd.command {
        ArmourySubCommand::List(_) => {
            if let Ok(attrs) =
                find_iface_blocking::<AsusArmouryProxyBlocking>("xyz.ljones.AsusArmoury")
            {
                for attr in attrs.iter() {
                    print_firmware_attr(attr)?;
                }
            }
            Ok(())
        }
        ArmourySubCommand::Get(g) => {
            let mut found = false;
            let attrs = find_iface_blocking::<AsusArmouryProxyBlocking>("xyz.ljones.AsusArmoury")
                .map_err(|e| format!("Could not reach asusd armoury interface: {e}"))?;
            for attr in attrs.iter() {
                let name = attr.name()?;
                if <&str>::from(name) == g.property {
                    print_firmware_attr(attr)?;
                    found = true;
                }
            }
            if !found {
                return Err(format!("Firmware attribute '{}' not found", g.property).into());
            }
            Ok(())
        }
        ArmourySubCommand::Set(s) => {
            let mut found = false;
            let attrs = find_iface_blocking::<AsusArmouryProxyBlocking>("xyz.ljones.AsusArmoury")
                .map_err(|e| format!("Could not reach asusd armoury interface: {e}"))?;
            for attr in attrs.iter() {
                let name = attr.name()?;
                if <&str>::from(name) == s.property {
                    let mut value: i32 = s.value;
                    if value == -1 {
                        info!("Setting to default");
                        value = attr.default_value()?;
                    }
                    attr.set_current_value(value)?;

                    print_firmware_attr(attr)?;
                    found = true;
                }
            }
            if !found {
                return Err(format!("Firmware attribute '{}' not found", s.property).into());
            }
            Ok(())
        }
    }
}
