use std::env;
use std::sync::{Arc, Mutex};
use std::thread::{self, sleep};
use std::time::Duration;

use config_traits::{StdConfig, StdConfigLoad1};
use dmi_id::DMIID;
use env_logger::Env;
use log::{debug, error, info, warn};
use rog_control_center::cli_options::CliStart;
use rog_control_center::config::Config;
use rog_control_center::error::Result;
use rog_control_center::notify::start_notifications;
use rog_control_center::print_versions;
use rog_control_center::shortcuts::EnableMode;
use rog_control_center::tray::init_tray;
use rog_control_center::window::{WindowCommand, WindowController};
use rog_control_center::zbus_proxies::{
    AppState, ROGCCZbus, ROGCCZbusProxyBlocking, ZBUS_IFACE, ZBUS_PATH,
};
use tokio::runtime::Runtime;

fn main() -> Result<()> {
    // Ensure tracing spans are quiet by default unless user overrides
    env_logger::Builder::from_env(
        Env::default().default_filter_or("warn,tracing=error,zbus=error"),
    )
    .format_timestamp(None)
    .init();

    let cli_parsed: CliStart = argh::from_env();

    if cli_parsed.version {
        print_versions();
        return Ok(());
    }

    // If we're running under gamescope we have to set WAYLAND_DISPLAY for winit to
    // use
    if let Ok(gamescope) = env::var("GAMESCOPE_WAYLAND_DISPLAY") {
        debug!("Gamescope detected");
        if !gamescope.is_empty() {
            debug!("Setting WAYLAND_DISPLAY to {}", gamescope);
            unsafe { env::set_var("WAYLAND_DISPLAY", gamescope) };
        }
        // gamescope-0
        else if let Ok(wayland) = env::var("WAYLAND_DISPLAY") {
            debug!("Wayland display detected");
            if wayland.is_empty() {
                debug!("Setting WAYLAND_DISPLAY to gamescope-0");
                unsafe { env::set_var("WAYLAND_DISPLAY", "gamescope-0") };
            }
        }
    }

    // Try to open a proxy and check for app state first
    {
        let user_con = zbus::blocking::Connection::session()?;
        if let Ok(proxy) = ROGCCZbusProxyBlocking::new(&user_con)
            && let Ok(state) = proxy.state()
        {
            info!("App is already running: {state:?}, opening the window");
            // if there is a proxy connection assume the app is already running
            proxy.set_state(AppState::MainWindowShouldOpen)?;
            std::process::exit(0);
        }
    }

    // version checks
    let self_version = env!("CARGO_PKG_VERSION");
    let zbus_con = zbus::blocking::Connection::system()?;
    let platform_proxy = rog_dbus::zbus_platform::PlatformProxyBlocking::new(&zbus_con)?;
    let asusd_version = match platform_proxy.version() {
        Ok(v) => v,
        Err(e) => {
            error!("Could not get asusd version: {e:?}\nIs asusd.service running?");
            std::process::exit(1);
        }
    };
    if asusd_version != self_version {
        warn!("Version mismatch: asusctl = {self_version}, asusd = {asusd_version}");
        // return Ok(());
    }

    // start tokio
    let rt = Runtime::new().expect("Unable to create Runtime");
    // Enter the runtime so that `tokio::spawn` is available immediately.
    let _enter = rt.enter();

    #[cfg(feature = "tokio-debug")]
    console_subscriber::init();

    let state_zbus = ROGCCZbus::new();
    let app_state = state_zbus.clone_state();
    // Keep the connection alive for the lifetime of the app (holds the
    // served ROGCCZbus interface and its well-known name).
    let _conn = rt
        .block_on(async {
            zbus::connection::Builder::session()?
                .name(ZBUS_IFACE)?
                .serve_at(ZBUS_PATH, state_zbus)?
                .build()
                .await
        })
        .map_err(|err| {
            warn!("{}: add_to_server {}", ZBUS_PATH, err);
            err
        })?;

    let dmi = DMIID::new().unwrap_or_default();
    let board_name = dmi.board_name;
    let prod_family = dmi.product_family;
    info!("Running on {board_name}, product: {prod_family}");

    let supported_properties = platform_proxy.supported_properties().unwrap_or_default();

    // Startup
    let mut config = Config::new().load();
    if cli_parsed.fullscreen {
        config.start_fullscreen = true;
        if cli_parsed.width_fullscreen != 0 {
            config.fullscreen_width = cli_parsed.width_fullscreen;
        }
        if cli_parsed.height_fullscreen != 0 {
            config.fullscreen_height = cli_parsed.height_fullscreen;
        }
    } else if cli_parsed.windowed {
        config.start_fullscreen = false;
    }

    config.write();

    let enable_tray_icon = config.enable_tray_icon;
    let startup_in_background = if cli_parsed.autostart {
        cli_parsed.background
    } else {
        cli_parsed.background || config.startup_in_background
    };
    let config = Arc::new(Mutex::new(config));

    // GPU power status channel: written by the dGPU status monitor in
    // notify.rs, read by the tray to color its icon
    let (gpu_status_tx, gpu_status_rx) =
        tokio::sync::watch::channel(rog_platform::gpu_pci::get_gpu_power_status());

    start_notifications(config.clone(), &rt, gpu_status_tx)?;

    if !startup_in_background && let Ok(mut app_state) = app_state.lock() {
        *app_state = AppState::MainWindowShouldOpen;
    }

    if std::env::var("RUST_TRANSLATIONS").is_ok() {
        // don't care about content
        log::debug!("---- Using local-dir translations");
        slint::init_translations!(env!("ROGCC_TRANSLATIONS_DIR"));
    } else {
        log::debug!("Using system installed translations");
        slint::init_translations!("/usr/share/locale/");
    }

    let window = WindowController::new(config.clone(), app_state.clone());

    let shortcut_service = {
        let service = rog_control_center::shortcuts::start(rt.handle(), &window);
        let handle = service.handle();
        window.set_shortcuts(handle.clone());
        if config.lock().is_ok_and(|c| c.enable_global_shortcut) {
            let restore = handle.clone();
            rt.spawn(async move {
                restore.enable(EnableMode::Restore).await;
            });
        }
        Some(service)
    };

    if enable_tray_icon {
        init_tray(
            supported_properties,
            config.clone(),
            window.clone(),
            gpu_status_rx,
        );
    }

    let shortcuts = shortcut_service.as_ref().map(|service| service.handle());
    thread::spawn(move || {
        let mut state = AppState::StartingUp;
        loop {
            // save as a var, don't hold the lock the entire time or deadlocks happen
            if let Ok(app_state) = app_state.lock() {
                state = *app_state;
            }

            // This sleep is required to give the event loop time to react
            sleep(Duration::from_millis(300));
            if state == AppState::MainWindowShouldOpen {
                window.request(WindowCommand::Show);
            } else if state == AppState::QuitApp {
                window.request(WindowCommand::Quit);
                break;
            } else if state != AppState::MainWindowOpen
                && let Ok(config) = config.lock()
            {
                let shortcut_alive = shortcuts
                    .as_ref()
                    .is_some_and(|s| s.status().keeps_alive(config.enable_global_shortcut));
                if !config.run_in_background && !shortcut_alive {
                    window.request(WindowCommand::Quit);
                    break;
                }
            }
        }
    });

    if let Err(e) = slint::run_event_loop_until_quit() {
        error!("Slint event loop error: {e:?}");
    }
    // Restore the outer Tokio context before awaiting a task owned by the
    // application runtime, then stop that runtime only after the portal
    // session has been closed.
    drop(_enter);
    if let Some(service) = shortcut_service {
        rt.block_on(service.shutdown());
    }
    rt.shutdown_background();
    Ok(())
}
