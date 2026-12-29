//! `audiovek-gui` — launch the GTK4 application.

use std::sync::Arc;

use adw::prelude::*;
use gtk::glib;
use once_cell::sync::OnceCell;

use audiovek::session_count::{JoinError, OpenError};
use audiovek::DeviceChanges;
use audiovek_gui::app::model::{
    AppModel, AppMsg, ConnectionState, LostDevice, Page, SettingsChange, TICK_INTERVAL_MS,
};
use audiovek_gui::app::profiles::profile_title;
use audiovek_gui::app::view::{build_root, RenderHandle};
use audiovek_gui::services::bluetooth::PairedBose;
use audiovek_gui::services::device::{
    DeviceService, DeviceSnapshot, MockScenario, MockService, RealService, SettingsAccepted,
};
use audiovek_gui::services::icon::{app_id, DEVEL_ID};
use audiovek_gui::services::notifications::{NotificationLevel, Notifications};
use audiovek_gui::services::sessions::{self, ResetFailure, ResetState};
use audiovek_gui::services::tray::{TrayCommand, TrayService, TraySnapshot};
use audiovek_gui::services::{PersistedState, ProfileSettings};
use audiovek_gui::t;
use audiovek_gui::transport;

/// How often the GUI re-reads a real device.
const REAL_REFRESH_MS: u64 = 60_000;
/// How often to look for a change the device sent by itself.
const CHANGES_POLL: Duration = Duration::from_millis(300);
/// How often the device page re-reads what plays.
const MUSIC_REFRESH: Duration = Duration::from_secs(10);
/// Wait after a playback key before reading the music again: the
/// source takes a moment to act on it.
const MUSIC_AFTER_KEY: Duration = Duration::from_millis(1500);
/// How long after a player's signal the music is read again: long
/// enough to read once for the burst a track change sends.
const MUSIC_AFTER_PLAYER_SIGNAL: Duration = Duration::from_millis(300);

/// Set to one of [`MockScenario::ENV_VALUES`] to run against a simulated
/// device instead of a real one, in that scenario. For tests and
/// screenshots only, so it is not in `--help`.
const SIMULATOR_ENV: &str = "AUDIOVEK_GUI_SIMULATOR";

static RUNTIME: OnceCell<Arc<tokio::runtime::Runtime>> = OnceCell::new();

fn runtime() -> &'static Arc<tokio::runtime::Runtime> {
    RUNTIME.get_or_init(|| {
        Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .worker_threads(2)
                .thread_name("audiovek-gui")
                .build()
                .expect("tokio runtime"),
        )
    })
}

#[derive(Debug, Default, Clone)]
struct CliArgs {
    /// Use the simulated device (developers only): set by
    /// [`SIMULATOR_ENV`] or implied by `--low-battery-test`.
    simulator: Option<MockScenario>,
    headless: bool,
    screenshot: Option<String>,
    address: Option<String>,
    /// Override the simulator's battery-drain interval (hidden
    /// developer flag, used by the `--low-battery-test` smoke).
    mock_tick_ms: Option<u64>,
    /// If set, the app keeps running for this many seconds and then
    /// exits cleanly. Used to drive notification flows without a
    /// window manager.
    run_secs: Option<u64>,
    /// Hidden developer flag: spawn a fresh simulator seeded with battery=10
    /// and a fast tick so the app fires a low-battery libnotify
    /// notification within a couple of seconds, then exits. The
    /// GUI is fully painted but the notification is the deliverable
    /// being tested.
    low_battery_test: bool,
    /// Go through every page once, on a fixed interval, and log the
    /// widget tree after each step. Only with `--headless` or
    /// `--run-secs`, and cut short when the run ends before. Used to
    /// verify that `AppMsg::NavigateTo` actually swaps the content
    /// area without a click; it still needs a display server.
    tour: bool,
    /// Print the GTK widget tree to stdout once the window is built.
    dump_tree: bool,
    /// Start on a specific page: overview or mybose
    page: Option<String>,
    light: bool,
    dark: bool,
}

/// The scenario that a value of [`SIMULATOR_ENV`] asks for; an empty one
/// counts as not set. The error is the line to print for an unknown one.
fn parse_simulator(value: &str) -> Result<Option<MockScenario>, String> {
    if value.is_empty() {
        return Ok(None);
    }
    MockScenario::from_env_value(value)
        .map(Some)
        .ok_or_else(|| {
            let valid = MockScenario::ENV_VALUES.map(|(name, _)| name).join(", ");
            format!("unknown {SIMULATOR_ENV} value {value:?}; valid values: {valid}")
        })
}

fn parse_cli() -> CliArgs {
    let simulator = std::env::var_os(SIMULATOR_ENV).unwrap_or_default();
    let simulator = parse_simulator(&simulator.to_string_lossy());
    let mut cli = CliArgs {
        simulator: simulator.as_ref().copied().unwrap_or_default(),
        ..CliArgs::default()
    };

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--headless" => cli.headless = true,
            "--screenshot" => cli.screenshot = args.next(),
            "--address" => cli.address = args.next(),
            "--mock-tick-ms" => cli.mock_tick_ms = args.next().and_then(|s| s.parse().ok()),
            "--run-secs" => cli.run_secs = args.next().and_then(|s| s.parse().ok()),
            "--low-battery-test" => {
                cli.low_battery_test = true;
                cli.simulator = cli.simulator.or(Some(MockScenario::Connected));
            }
            "--tour" => cli.tour = true,
            "--dump-tree" => cli.dump_tree = true,
            "--page" => cli.page = args.next(),
            "--light" => cli.light = true,
            "--dark" => cli.dark = true,
            "-h" | "--help" => {
                println!("audiovek-gui — GTK4 GUI for Bose headphones and speakers");
                println!();
                println!("Usage: audiovek-gui [OPTIONS]");
                println!();
                println!("Options:");
                println!("  --headless                Render once and exit (smoke tests)");
                println!("  --screenshot PATH         Save a PPM of the first frame (headless)");
                println!("  --address AA:BB:CC:DD:EE:FF  Override the persisted address");
                println!("  --run-secs SECONDS        After running for N s, exit cleanly");
                println!("  --version, -V             Print version and exit");
                println!("  --dump-tree               Print the GTK widget tree to stdout");
                println!(
                    "  --tour                    Dump page trees (needs --headless or --run-secs)"
                );
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other => eprintln!("warning: unknown argument: {other}"),
        }
    }

    // After the options: `--help` and `--version` answer anyway.
    if let Err(problem) = simulator {
        eprintln!("error: {problem}");
        std::process::exit(2);
    }
    cli
}

fn main() -> anyhow::Result<()> {
    let _rt = runtime();

    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .try_init();

    // Versions up to 0.6.0 wrote a `hicolor/index.theme` into the
    // user's data directory that hid other applications' icons.
    match audiovek_gui::services::assets::remove_legacy_icon_index() {
        Ok(true) => tracing::info!(
            target: "assets",
            "removed the icon-theme index that older versions wrote under $XDG_DATA_HOME",
        ),
        Ok(false) => {}
        Err(err) => tracing::warn!(
            target: "assets",
            "could not remove the old icon-theme index: {err}",
        ),
    }

    // Versions up to 0.10.0 saved their settings under the old
    // project name; move them before anything reads them.
    match audiovek_gui::services::state::migrate_legacy_config() {
        Ok(moved) => {
            for path in moved {
                tracing::info!(target: "state", "moved the settings of the old name to {}", path.display());
            }
        }
        Err(err) => {
            tracing::warn!(target: "state", "could not move the settings of the old name: {err}")
        }
    }

    // Register the compiled GResource bundle (icons, CSS, GMenu)
    // with gio so `gtk::gio::resources_lookup_data(...)` resolves
    // the URI of the SVG the SNI IconPixmap property reads.
    // The registration is a one-shot, idempotent refcount bump.
    audiovek_gui::register_resources();

    let cli = parse_cli();

    // The app always talks to real devices. The simulated device
    // is for tests and screenshots only.
    let mut _simulator_ticker = None;
    let _service: Arc<dyn DeviceService> = if let Some(scenario) = cli.simulator {
        // The simulator needs a Tokio runtime for its background
        // battery-drain tick task. The `--low-battery-test` flag
        // seeds the device with a 10 % charge so the libnotify
        // threshold-crossing fires within a few seconds of
        // `activate`.
        let seed = if cli.low_battery_test {
            Some(audiovek_gui::transport::MockSeed {
                battery: 10,
                ..Default::default()
            })
        } else if scenario == MockScenario::Speaker {
            Some(audiovek_gui::transport::MockSeed::speaker())
        } else if scenario == MockScenario::QcUltra {
            Some(audiovek_gui::transport::MockSeed::qc_ultra())
        } else if scenario == MockScenario::QcHeadphones2ndGen {
            Some(audiovek_gui::transport::MockSeed::qc_headphones_2nd_gen())
        } else if scenario == MockScenario::NoVolume {
            Some(audiovek_gui::transport::MockSeed {
                volume: None,
                ..Default::default()
            })
        } else {
            None
        };
        let tick = cli.mock_tick_ms.map(Duration::from_millis);
        let (handle, ticker) = runtime().block_on(async { transport::spawn(seed, tick) });
        // Dropping the ticker stops the battery drain.
        _simulator_ticker = Some(ticker);
        Arc::new(MockService::with_scenario(handle, scenario))
    } else {
        Arc::new(RealService::new())
    };

    let _ = gtk::init();

    glib::log_set_writer_func(|level, fields| {
        for field in fields {
            if let Some(val) = field.value_str() {
                if val.contains(
                    "Using GtkSettings:gtk-application-prefer-dark-theme with libadwaita is unsupported",
                ) {
                    return glib::LogWriterOutput::Handled;
                }
            }
        }
        glib::log_writer_default(level, fields)
    });

    let app = adw::Application::builder()
        .application_id(app_id())
        .flags(gtk::gio::ApplicationFlags::empty())
        .build();

    let app_for_app = app.clone();
    let cli_clone = cli.clone();
    let service_for_activate = _service.clone();
    app.connect_activate(move |application| {
        // libadwaita replaces the GTK dark-mode setting with
        // its own `AdwStyleManager::color-scheme`. Setting the
        // legacy property on `GtkSettings` triggers an
        // `Adwaita-WARNING` at startup; we set the modern one
        // here so the application follows the system preference
        // without the warning.
        let style = adw::StyleManager::default();
        if cli_clone.light {
            style.set_color_scheme(adw::ColorScheme::ForceLight);
        } else if cli_clone.dark {
            style.set_color_scheme(adw::ColorScheme::ForceDark);
        } else {
            style.set_color_scheme(adw::ColorScheme::Default);
        }

        activate(
            &app_for_app,
            application.clone(),
            cli_clone.clone(),
            service_for_activate.clone(),
        );
    });

    let _ = app.run_with_args::<&str>(&[]);
    Ok(())
}

fn activate(
    app: &adw::Application,
    application: adw::Application,
    cli: CliArgs,
    _service: Arc<dyn DeviceService>,
) {
    // Install CSS from the GResource bundle so the styling
    // matches the production app.
    let provider = gtk::CssProvider::new();
    if let Ok(bytes) = gtk::gio::resources_lookup_data(
        "/com/airvzxf/audiovek-gui/style.css",
        gtk::gio::ResourceLookupFlags::NONE,
    ) {
        if let Ok(text) = std::str::from_utf8(&bytes) {
            provider.load_from_string(text);
        }
    }
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
    }

    let mut model = AppModel::new(_service.clone());
    _service.set_experimental(model.persisted.experimental);
    model.simulator = cli.simulator.is_some();
    if !model.simulator {
        model.state_path = PersistedState::path();
    }
    match _service.known_devices() {
        Ok(devices) => model.host_devices = Some(devices),
        Err(e) => {
            tracing::warn!(target: "bluez", "paired devices: {e}");
            model.log_error(format!("paired devices: {e}"));
        }
    }
    // Resume on the last page the user was on, if any. Defaults
    // to Page::Overview for a fresh install.
    if let Some(last_page) = model
        .persisted
        .last_page
        .as_deref()
        .and_then(Page::from_key)
    {
        model.current_page = last_page;
    }
    if let Some(page) = cli.page.as_deref().and_then(Page::from_key) {
        model.current_page = page;
    }
    // The model starts empty and fills in from the device once
    // `AppMsg::Connect` (sent below) answers.
    let real_device = cli.simulator.is_none();
    if !real_device {
        model.log_info("Simulated device (developer mode)");
    }
    let connect_to = cli
        .address
        .clone()
        .or_else(|| startup_device(model.persisted.last_address.as_deref(), &model.host_devices));
    match &connect_to {
        Some(address) => model.connection = ConnectionState::Connecting(address.clone()),
        None => model.log_info("No device address yet: pick one or pass --address"),
    }

    // Set up a self-peeking channel so widgets can dispatch
    // messages back to the AppModel. We use a plain `flume`
    // sender here because the GUI is a one-writer / one-reader
    // pump.
    let (tx, rx) = flume::unbounded::<AppMsg>();
    if let Some(address) = connect_to {
        let _ = tx.send(AppMsg::Connect(address));
    }

    // Tray icon — hand-rolled StatusNotifierItem. We always start
    // it (even when running headless) so the smoke test can
    // verify that the `RegisterStatusNotifierItem` call goes out:
    // once at the start, and again each time a watcher appears on
    // the session bus. When there is no session bus we log a
    // warning and the GUI continues without a tray icon.
    // The item starts without a device, like the model; the battery
    // tick below keeps it up to date.
    let (tray, tray_rx) = match TrayService::start() {
        Ok((tray, tray_rx)) => (Some(tray), Some(tray_rx)),
        Err(err) => {
            tracing::warn!(
                target: "tray",
                "status-notifier-item unavailable: {err}; running without tray icon",
            );
            (None, None)
        }
    };

    let model_holder: std::rc::Rc<std::cell::RefCell<AppModel>> =
        std::rc::Rc::new(std::cell::RefCell::new(model));
    let model_for_pump = model_holder.clone();
    let service_clone = _service.clone();

    // Render-trigger — a handle the loops below call to rebuild the
    // page after the model changes (e.g. on `NavigateTo`); `None`
    // until `build_root` returns it. We put a new page in the
    // content box in place of the old one, and update the header
    // bar, rather than rebuilding the whole window, so the header
    // bar and the toast overlay survive.
    let render_state: std::rc::Rc<std::cell::RefCell<Option<RenderHandle>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));

    // Widget pump — drains the `flume` channel into the model.
    // Messages that only change the window (switching pages) are
    // applied at once; messages that talk to the device go to the
    // device queue below, so a slow device never delays a page
    // switch.
    let (device_tx, device_rx) = flume::unbounded::<AppMsg>();
    // The newest volume the slider asked for and the device has not
    // been sent yet; at most one `SetVolume` waits in the queue.
    let pending_volume: std::rc::Rc<std::cell::Cell<Option<u8>>> = Default::default();
    let front_volume = pending_volume.clone();
    let repeated: std::rc::Rc<Repeated> = Default::default();
    let front_repeated = repeated.clone();
    let front_model = model_for_pump.clone();
    let front_render = render_state.clone();
    glib::MainContext::default().spawn_local(async move {
        while let Ok(msg) = rx.recv_async().await {
            if window_only(&msg) {
                let prev = Shown::of(&front_model.borrow());
                apply(&mut front_model.borrow_mut(), msg, Outcome::None);
                if Shown::of(&front_model.borrow()) != prev {
                    if let Some(handle) = front_render.borrow().as_ref() {
                        handle.rebuild();
                    }
                }
                continue;
            }
            if !front_repeated.admit(&msg) {
                continue;
            }
            // Show "connecting" or "waiting for the device" (and
            // disable the controls) before the device call, which can
            // wait behind another one.
            if before_call(&mut front_model.borrow_mut(), &msg) {
                if let Some(handle) = front_render.borrow().as_ref() {
                    handle.rebuild();
                }
            }
            if let AppMsg::SetVolume(level) = msg {
                // The slider already shows the level: keep the model in
                // step, so the answer does not redraw the page (a redraw
                // takes the keyboard focus away from the slider).
                if let Some(volume) = front_model
                    .borrow_mut()
                    .snapshot
                    .as_mut()
                    .and_then(|s| s.volume.as_mut())
                {
                    volume.level = level;
                }
                // Only the newest level waits for the device, which
                // takes about 0.6 s per request.
                if front_volume.replace(Some(level)).is_some() {
                    continue;
                }
            }
            let _ = device_tx.send(msg);
        }
    });

    // Follow the volume and the noise cancelling the device reports by
    // itself (its own buttons, or the phone's) between two reads of the
    // whole device.
    if real_device {
        let changes_model = model_for_pump.clone();
        let changes_render = render_state.clone();
        let changes_service = service_clone.clone();
        let newer_volume = pending_volume.clone();
        glib::MainContext::default().spawn_local(async move {
            loop {
                glib::timeout_future(CHANGES_POLL).await;
                if changes_model.borrow().connection != ConnectionState::Connected {
                    continue;
                }
                let service = changes_service.clone();
                let Ok(changes) = gtk::gio::spawn_blocking(move || service.take_changes()).await
                else {
                    continue;
                };
                let volume_asked = newer_volume.get().is_some();
                let redraw = apply_reported(&mut changes_model.borrow_mut(), changes, volume_asked);
                let rebuild = match redraw {
                    Redraw::Nothing => false,
                    Redraw::Volume(volume) => !audiovek_gui::app::widgets::show_volume(volume),
                    // Also while the pointer holds the volume slider, like
                    // the read of the whole device.
                    Redraw::Page => true,
                };
                if rebuild {
                    if let Some(handle) = changes_render.borrow().as_ref() {
                        handle.rebuild();
                    }
                }
            }
        });
    }

    // Device queue — one message at a time, so device calls never
    // interleave on the single connection.
    let pump_model = model_for_pump.clone();
    let pump_service = service_clone.clone();
    let pump_render = render_state.clone();
    let pump_tx = tx.clone();
    glib::MainContext::default().spawn_local(async move {
        while let Ok(msg) = device_rx.recv_async().await {
            let msg = match msg {
                AppMsg::SetVolume(_) => match pending_volume.take() {
                    Some(level) => AppMsg::SetVolume(level),
                    None => continue,
                },
                msg => msg,
            };
            repeated.taken(&msg);
            // Capture the state *before* applying the message so
            // we know whether what the window shows changed.
            let prev = Shown::of(&pump_model.borrow());
            let skip = stale(&msg, &pump_model.borrow());
            let reload_after = !skip
                && matches!(
                    msg,
                    AppMsg::Connect(_)
                        | AppMsg::Disconnect
                        | AppMsg::Refresh
                        | AppMsg::ResetSessions
                );
            let playback_after = matches!(msg, AppMsg::Playback { .. } | AppMsg::SendMediaKey(_));
            let connect_after = matches!(msg, AppMsg::Connect(_));
            // Now, not when it was asked: from what the device reported
            // after the messages before this one.
            let change = pump_model.borrow().settings_change(&msg);
            let kind = msg_kind(&msg);
            let started = std::time::Instant::now();
            let (msg, outcome, open) = if skip {
                tracing::debug!(target: "pump", "{kind} skipped: no device connected");
                // Not connected, so whether it is open does not matter.
                (msg, Outcome::None, true)
            } else {
                let call = async |msg: AppMsg, change: Option<SettingsChange>| {
                    let service = pump_service.clone();
                    gtk::gio::spawn_blocking(move || {
                        let outcome = call_service(&service, &msg, change);
                        (msg, outcome, service.is_open())
                    })
                    .await
                    .ok()
                };
                let keep = |change, before| {
                    let mut model = pump_model.borrow_mut();
                    model.keep_before_quiet_mode(change, before)
                };
                match device_calls(msg, change, call, keep).await {
                    Some(done) => done,
                    None => {
                        tracing::error!(target: "device", "device call panicked");
                        continue;
                    }
                }
            };
            let took = started.elapsed();
            if took >= Duration::from_millis(500) {
                tracing::info!(
                    target: "pump",
                    "{kind} took {} ms; {} more messages waiting",
                    took.as_millis(),
                    device_rx.len()
                );
            }
            // A failed setter leaves the snapshot as it was, but the
            // widget the user touched already shows the new value:
            // redraw to put it back.
            let refresh_after = asks_for_refresh(&outcome);
            let device_failed = refresh_after
                || matches!(outcome, Outcome::Snapshot(Err(_)) | Outcome::Volume(Err(_)));
            let (reconnect, command_error) = {
                let mut guard = pump_model.borrow_mut();
                let address = guard.active_address();
                if !skip {
                    apply(&mut guard, msg, outcome);
                }
                // The command failed and closed the connection: the
                // device switched itself off or went out of range.
                if !open && guard.connection == ConnectionState::Connected {
                    lose_device(&mut guard, address);
                }
                if device_rx.is_empty() {
                    guard.device_busy = false;
                    guard.asked = None;
                }
                let reconnect = guard
                    .connect_next
                    .take()
                    .or_else(|| reconnect_lost(&mut guard));
                (reconnect, guard.command_error.take())
            };
            if let Some(address) = reconnect {
                let _ = pump_tx.send(AppMsg::Connect(address));
            }
            let changed = Shown::of(&pump_model.borrow()) != prev;
            // A connection change can change which devices BlueZ
            // reports as connected.
            if reload_after {
                let _ = pump_tx.send(AppMsg::ReloadDevices);
            }
            // Dropped if the connection closed (see `stale`).
            if refresh_after {
                let _ = pump_tx.send(AppMsg::Refresh);
            }
            // Read the music again once the source has acted on a key,
            // and right after connecting.
            if playback_after {
                let tx = pump_tx.clone();
                glib::timeout_add_local_once(MUSIC_AFTER_KEY, move || {
                    let _ = tx.send(AppMsg::RefreshMusic);
                });
            } else if connect_after && pump_model.borrow().connection == ConnectionState::Connected
            {
                let _ = pump_tx.send(AppMsg::RefreshMusic);
            }
            // Redraw only when what the page shows changed: rebuilding
            // the page after every device answer made it flicker (the
            // 60 s refresh of a real device usually returns the same
            // snapshot).
            if let Some(handle) = pump_render.borrow().as_ref() {
                if changed || (real_device && device_failed) {
                    handle.rebuild();
                }
                if let Some(error) = command_error {
                    handle.toast(&error);
                }
            }
        }
    });

    // BlueZ device events. Connects to the system bus and
    // subscribes to its object and property changes. The
    // mpsc is polled on a slow (500 ms) glib timer so we can stay
    // on the main thread. If BlueZ is not running,
    // `BluetoothDiscovery::connect` still returns a handle and
    // no events arrive.
    let (bt_handle, bt_rx) = match runtime()
        .block_on(audiovek_gui::services::bluetooth::BluetoothDiscovery::connect())
    {
        Ok(pair) => pair,
        Err(err) => {
            tracing::warn!(target: "bluez", "discovery disabled: {err}");
            // Synthetic empty receiver: no events.
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<
                audiovek_gui::services::bluetooth::DiscoveryEvent,
            >();
            let _ = tx;
            (
                audiovek_gui::services::bluetooth::BluetoothDiscovery::empty(),
                rx,
            )
        }
    };
    // A device paired, removed, connected or disconnected meanwhile,
    // or audio that started or stopped, re-reads the list and the
    // audio link, at most once per poll.
    let mut bt_rx = bt_rx;
    let tx_for_bt = tx.clone();
    glib::source::timeout_add_local(Duration::from_millis(500), move || {
        use audiovek_gui::services::bluetooth::DiscoveryEvent;
        // Dropping the handle ends its signal subscriptions.
        let _subscribed = &bt_handle;
        let mut reload = false;
        while let Ok(ev) = bt_rx.try_recv() {
            reload |= match ev {
                DiscoveryEvent::DeviceFound(d) => d.paired && d.is_bose,
                DiscoveryEvent::DeviceRemoved(_) | DiscoveryEvent::LinkChanged => true,
                DiscoveryEvent::AdapterPowered(_) => false,
            };
        }
        if reload {
            let _ = tx_for_bt.send(AppMsg::ReloadDevices);
        }
        glib::ControlFlow::Continue
    });

    // Periodic battery tick — fires desktop notifications when the battery crosses low /
    // critical thresholds (the KDE Plasma info-bar via libnotify).
    let tick_model = model_holder.clone();
    let tick_tx = tx.clone();
    // Use a tighter tick when running the low-battery smoke so
    // the threshold-crossing fires before the headless timer
    // shuts the binary down. The default 4 s cadence is right
    // for an interactive session; the mock drains at 250 ms in
    // the smoke path, so the GUI needs to sample at least that
    // often to see each threshold crossing.
    let tick_period_ms: u64 = if cli.low_battery_test {
        250
    } else {
        TICK_INTERVAL_MS
    };
    let tick_service = _service.clone();
    glib::timeout_add_local(Duration::from_millis(tick_period_ms), move || {
        // Pull the live battery from the service so the mock's
        // background drain actually reaches the GUI. The model
        // only knows about the last *refreshed* battery; the
        // mock can change faster than the user can press
        // Refresh, and we want the threshold-crossing to fire
        // without manual interaction.
        // The real transport is read through `AppMsg::Refresh`
        // instead (see below): a device call here would block the
        // main thread.
        let live_battery = if real_device {
            None
        } else {
            tick_service
                .refresh()
                .ok()
                .map(|s| (s.battery, s.name.clone()))
        };
        let prev = {
            let g = tick_model.borrow();
            g.history.last().copied().unwrap_or(100)
        };
        let _ = tick_tx.send(AppMsg::BatteryTick(0));
        // Mirror the latest battery into the history.
        let now = live_battery
            .as_ref()
            .map(|(b, _)| *b)
            .or_else(|| tick_model.borrow().snapshot.as_ref().map(|s| s.battery));
        if let Some(b) = now {
            {
                let mut g = tick_model.borrow_mut();
                g.history.push(b);
                if g.history.len() > 32 {
                    g.history.remove(0);
                }
            }
            // Fire notifications on threshold crossings.
            let prev_band = band(prev);
            let now_band = band(b);
            if prev_band != now_band && now_band >= 0 {
                let level = if now_band <= 1 {
                    NotificationLevel::Critical
                } else {
                    NotificationLevel::Warning
                };
                let body = match now_band {
                    0 => audiovek_gui::t!("notify-battery-critical"),
                    1 => audiovek_gui::t!("notify-battery-low"),
                    _ => audiovek_gui::t!("notify-battery-threshold"),
                };
                let title = "AudioVek";
                tracing::info!(
                    target: "battery",
                    "cross band {prev_band} -> {now_band} (battery={b}%); notifying"
                );
                let _ = Notifications::notify(title, &body, level);
            }
        }

        // The tray icon shows the battery while a device is
        // connected (`Active`), and hides without one (`Passive`).
        if let Some(tray) = &tray {
            let shown = match (&tick_model.borrow().snapshot, now) {
                (Some(device), Some(battery)) => TraySnapshot {
                    connected: true,
                    battery,
                    name: device.name.clone(),
                },
                _ => TraySnapshot::default(),
            };
            tray.update(shown);
        }
        glib::ControlFlow::Continue
    });

    // Re-read the real device now and then (battery, paired
    // sources), over the open connection and off the main thread.
    if real_device {
        let refresh_model = model_holder.clone();
        let refresh_tx = tx.clone();
        glib::timeout_add_local(Duration::from_millis(REAL_REFRESH_MS), move || {
            // `Refresh` re-reads the paired list too.
            let msg = if refresh_model.borrow().connection == ConnectionState::Connected {
                AppMsg::Refresh
            } else {
                AppMsg::ReloadDevices
            };
            let _ = refresh_tx.send(msg);
            glib::ControlFlow::Continue
        });
    }

    // Re-read what plays while the device page is open.
    {
        let music_model = model_holder.clone();
        let music_tx = tx.clone();
        glib::timeout_add_local(MUSIC_REFRESH, move || {
            let m = music_model.borrow();
            if m.connection == ConnectionState::Connected && m.current_page == Page::Overview {
                let _ = music_tx.send(AppMsg::RefreshMusic);
            }
            glib::ControlFlow::Continue
        });
    }

    // Read it again as soon as this computer's player pauses, plays
    // or changes track (Spotify's own buttons, say), instead of on
    // the next 10 s read. Only while that player is what the page
    // shows: a phone's music is read from the device.
    let player_watch = std::cell::RefCell::new(if real_device {
        let watch_model = model_holder.clone();
        let watch_tx = tx.clone();
        let pending = std::rc::Rc::new(std::cell::Cell::new(false));
        audiovek_gui::services::mpris::watch_players(move || {
            use audiovek_gui::services::MusicSource;
            let m = watch_model.borrow();
            let shows_player = m
                .music
                .as_ref()
                .is_none_or(|music| matches!(music.source, MusicSource::Computer(_)));
            if pending.get()
                || !shows_player
                || m.connection != ConnectionState::Connected
                || m.current_page != Page::Overview
            {
                return;
            }
            // A track change sends several signals: read once.
            pending.set(true);
            let pending = pending.clone();
            let tx = watch_tx.clone();
            glib::timeout_add_local_once(MUSIC_AFTER_PLAYER_SIGNAL, move || {
                pending.set(false);
                let _ = tx.send(AppMsg::RefreshMusic);
            });
        })
        .inspect_err(|e| tracing::debug!(target: "music", "no MPRIS watch: {e:#}"))
        .ok()
    } else {
        None
    });

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("AudioVek")
        .default_width(780)
        .default_height(840)
        .build();
    // libadwaita draws stripes in the header bar of a window with this
    // class: it tells this one apart from a release that is open too.
    if app_id() == DEVEL_ID {
        window.add_css_class("devel");
    }
    // The watch lasts as long as the window.
    window.connect_destroy(move |_| drop(player_watch.borrow_mut().take()));

    // Register window actions for header bar and kebab menu
    let act_refresh = gtk::gio::SimpleAction::new("refresh", None);
    let tx_refresh = tx.clone();
    act_refresh.connect_activate(move |_, _| {
        let _ = tx_refresh.send(AppMsg::Refresh);
    });
    window.add_action(&act_refresh);

    let act_mybose = gtk::gio::SimpleAction::new("mybose", None);
    let tx_mybose = tx.clone();
    act_mybose.connect_activate(move |_, _| {
        use audiovek_gui::app::widgets::SenderExt;
        tx_mybose.send_app(AppMsg::NavigateTo(Page::MyBose));
    });
    window.add_action(&act_mybose);

    let act_about = gtk::gio::SimpleAction::new("about", None);
    let win_about = window.clone();
    act_about.connect_activate(move |_, _| {
        audiovek_gui::app::widgets::show_about_dialog(&win_about);
    });
    window.add_action(&act_about);

    // A check box in the app menu.
    let act_experimental = gtk::gio::SimpleAction::new_stateful(
        "experimental",
        None,
        &model_holder.borrow().persisted.experimental.to_variant(),
    );
    let tx_experimental = tx.clone();
    act_experimental.connect_change_state(move |action, state| {
        let Some(on) = state.and_then(bool::from_variant) else {
            return;
        };
        action.set_state(&on.to_variant());
        let _ = tx_experimental.send(AppMsg::SetExperimental(on));
    });
    window.add_action(&act_experimental);

    let act_quit = gtk::gio::SimpleAction::new("quit", None);
    let app_quit = application.clone();
    act_quit.connect_activate(move |_, _| {
        app_quit.quit();
    });
    window.add_action(&act_quit);

    // Build the full widget tree on top of the seeded model.
    // We split the tree into the chrome (toolbar view, header bar
    // and toast overlay) and the content box, which holds the page,
    // so `RenderHandle::rebuild` can swap pages without re-creating
    // the chrome.
    let (root_widget, content_box, render_handle) =
        build_root(&application, &model_holder.borrow(), &tx, &model_holder);
    *render_state.borrow_mut() = Some(render_handle);

    window.set_content(Some(&root_widget));
    window.set_visible(true);

    // Tray pump — a click on the tray icon shows the window, also
    // when it is minimised or behind other windows, and never hides
    // it.
    if let Some(tray_rx) = tray_rx {
        let window = window.downgrade();
        glib::MainContext::default().spawn_local(async move {
            while let Ok(TrayCommand::Activate { token }) = tray_rx.recv_async().await {
                let Some(window) = window.upgrade() else {
                    break;
                };
                if let Some(token) = token {
                    window.set_startup_id(&token);
                }
                window.present();
            }
        });
    }

    // Debug keyboard shortcuts for verifying the navigation pump
    // when we can't simulate real mouse clicks. Ctrl+1/2 jump
    // straight to the corresponding page.
    let key_tx = tx.clone();
    let key_controller = gtk::EventControllerKey::new();
    key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    key_controller.connect_key_pressed(move |_controller, _key, keycode, state| {
        if !(state == gtk::gdk::ModifierType::CONTROL_MASK) {
            return glib::Propagation::Proceed;
        }
        let page = match keycode {
            v if v == b'1' as u32 => Some(Page::Overview),
            v if v == b'2' as u32 => Some(Page::MyBose),
            _ => None,
        };
        let _ = _controller;
        if let Some(p) = page {
            tracing::info!(
                target: "debug-keys",
                "Ctrl+{} (scancode={}) → NavigateTo({})",
                char::from_u32(keycode).unwrap_or('?'),
                keycode,
                p.title()
            );
            let _ = key_tx.send(AppMsg::NavigateTo(p));
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(key_controller);

    // Optional tree dump for smoke tests / debugging.
    if cli.dump_tree {
        let mut out = String::new();
        dump_widget_tree(&root_widget, 0, &mut out);
        println!("{}", out);
    }

    let _ = content_box;

    let _ = application;

    if cli.headless || cli.run_secs.is_some() {
        // `application` is the owned `adw::Application`; cloning
        // it bumps the underlying `glib::Object` refcount so we
        // can move the clone into the `'static` closure below
        // without dropping the only reference.
        let app_for_quit = application.clone();
        let screenshot = cli.screenshot.clone();
        let run_for = cli.run_secs.unwrap_or(0);
        // Compute the exit delay up-front so the closure can be
        // moved onto the glib main context (where calling
        // `app.quit()` is safe). The smoke test cases need at
        // least 7 s when the low-battery mock is doing its
        // 250 ms tick so the threshold-crossing fires before
        // the binary shuts down.
        let delay = if cli.low_battery_test {
            std::time::Duration::from_secs(run_for.max(7))
        } else if run_for > 0 {
            std::time::Duration::from_secs(run_for)
        } else if screenshot.is_some() {
            std::time::Duration::from_millis(2500)
        } else if cli.tour {
            std::time::Duration::from_millis(5000)
        } else {
            std::time::Duration::from_millis(700)
        };
        let headless = cli.headless;

        // The screenshot must run on the glib main thread — its
        // widget tree isn't `Send`. We schedule a separate
        // one-shot for the screenshot path and a one-shot for the
        // exit / smoke marker so each runs on the right context.
        if let Some(path) = screenshot.clone() {
            let widget = root_widget.clone();
            let path_clone = std::path::PathBuf::from(path);
            glib::source::timeout_add_local_once(Duration::from_millis(1500), move || {
                capture_widget_ppm(&widget, &path_clone);
            });
        }

        // `--tour` goes through every page once and logs the widget
        // tree after each step, unless the run ends before (the
        // delay above). This proves the `AppMsg::NavigateTo`
        // plumbing actually swaps the content area, without a click.
        if cli.tour {
            let tour_tx = tx.clone();
            let tour_widget = root_widget.clone();
            let mut iter = Page::ALL.iter().copied().cycle();
            let step_count = std::rc::Rc::new(std::cell::Cell::new(0usize));
            glib::source::timeout_add_local(Duration::from_millis(1500), move || {
                let next = iter.next().unwrap_or(Page::Overview);
                let _ = tour_tx.send(AppMsg::NavigateTo(next));
                let n = step_count.get() + 1;
                step_count.set(n);
                let widget_clone = tour_widget.clone();
                let page_label = next.title().to_string();
                glib::source::timeout_add_local_once(Duration::from_millis(500), move || {
                    tracing::info!(
                        target: "tour",
                        "tour step {n}: navigated to {page_label}; widget tree:"
                    );
                    let mut out = String::new();
                    dump_widget_tree(&widget_clone, 0, &mut out);
                    for line in out.lines() {
                        tracing::info!(target: "tour-tree", "{line}");
                    }
                });
                if n >= Page::ALL.len() {
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            });
        }

        // Exit / smoke marker — also on the glib main thread so
        // we can call `app.quit()`. After `app.quit()` returns,
        // the GTK main loop ends but the runtime's worker
        // threads and the `spawn_local` pump may still be alive
        // long enough to keep the process around; we follow up
        // with a hard `exit(0)` so the smoke test is reliable
        // on CI.
        glib::source::timeout_add_local_once(delay, move || {
            if screenshot.is_some() {
                tracing::info!("screenshot scheduled; see stdout for the path it landed at");
            }
            if headless {
                tracing::info!("smoke test: window painted, exiting");
            } else {
                tracing::info!("smoke test: run_secs elapsed, exiting");
            }
            let _ = std::fs::write("/tmp/audiovek-gui.smoke", b"ok\n");
            app_for_quit.quit();
            std::thread::sleep(std::time::Duration::from_millis(50));
            std::process::exit(0);
        });
    }
}

use std::time::Duration;

/// Bucket battery levels for notification thresholds.
/// Returns `-1` when unknown, `0` for critical (≤5%), `1` for low
/// (≤25%), and `2` for OK.
fn band(battery: u8) -> i32 {
    match battery {
        0..=5 => 0,
        6..=25 => 1,
        _ => 2,
    }
}

/// The device to connect to at startup: the last one, while it is
/// still paired and BlueZ has it connected, else the first paired
/// Bose device BlueZ has connected. A device that is off is not
/// tried, so the window opens on "connect to a device" at once.
fn startup_device(last: Option<&str>, devices: &Option<Vec<PairedBose>>) -> Option<String> {
    let connected: Vec<&PairedBose> = devices.iter().flatten().filter(|d| d.connected).collect();
    last.and_then(|last| {
        connected
            .iter()
            .find(|d| d.address.eq_ignore_ascii_case(last))
    })
    .or_else(|| connected.first())
    .map(|d| d.address.clone())
}

/// Update the model before the blocking call behind `msg`; true when
/// the window must be redrawn. Switching devices drops the old one's
/// data at once, so it is never shown as the new device's.
fn before_call(model: &mut AppModel, msg: &AppMsg) -> bool {
    match msg {
        AppMsg::Connect(address) => {
            // A swap that stopped on this device already shows it as
            // connecting: keep its error.
            if model.connection != ConnectionState::Connecting(address.clone()) {
                model.party_error = None;
            }
            model.snapshot = None;
            model.history.clear();
            model.modes_error = None;
            model.last_session_refused = None;
            model.connection = ConnectionState::Connecting(address.clone());
            true
        }
        AppMsg::ResetSessions => {
            // Here, not on the device thread: a stop asked before the
            // reset starts is heard, and an earlier reset's end is not
            // shown.
            sessions::begin();
            model.sessions_resetting = true;
            true
        }
        AppMsg::JoinParty { .. }
        | AppMsg::LeaveParty(_)
        | AppMsg::SetPartyMode(_)
        | AppMsg::SwapStereo { .. } => {
            model.party_busy = true;
            model.party_error = None;
            true
        }
        // systemd can take seconds to start the service.
        AppMsg::EnableAvrcpPlayer => {
            model.avrcp_player_busy = true;
            true
        }
        // Settings the user changed: keep the controls disabled until
        // the device answers. Not the volume slider (it sends while it
        // moves) and not the media keys (nothing to wait for).
        AppMsg::SetNoiseCancelling(_)
        | AppMsg::SetAutoOff(_)
        | AppMsg::SetLanguage { .. }
        | AppMsg::SetVoicePrompts(_)
        | AppMsg::SetPairing(_)
        | AppMsg::SetName(_)
        | AppMsg::SetSelfVoice(_)
        | AppMsg::SetShortcut(_)
        | AppMsg::PairedConnect(_)
        | AppMsg::PairedDisconnect(_)
        | AppMsg::PairedRemove(_)
        | AppMsg::ApplyProfile(_)
        | AppMsg::SetQuietMode(_)
        | AppMsg::SetAudioMode(_)
        | AppMsg::SaveAudioMode { .. }
        | AppMsg::DeleteAudioMode(_)
        | AppMsg::SetAudioModeFavorite { .. }
            if model.connection == ConnectionState::Connected =>
        {
            model.modes_error = None;
            model.ask(msg);
            model.device_busy = true;
            true
        }
        _ => false,
    }
}

/// A volume the device sent by itself, on the scale read before: a QC
/// Ultra (firmware 1.6.7) sends 32 as the top of its scale there and 31
/// when asked.
fn on_known_scale(known: Option<audiovek::Volume>, sent: audiovek::Volume) -> audiovek::Volume {
    let max = known.map_or(sent.max, |v| v.max);
    audiovek::Volume {
        level: sent.level.min(max),
        max,
    }
}

/// What the window has to draw again after [`apply_reported`].
#[derive(Debug, PartialEq)]
enum Redraw {
    Nothing,
    /// The volume alone: its slider moves without a new page.
    Volume(audiovek::Volume),
    /// The page.
    Page,
}

/// Put in the model what the device reported by itself. `volume_asked`:
/// the slider asked for a newer volume that the device has not been sent
/// yet, so the one it reported is old.
///
/// A level the user picked stays on screen until the device answers (see
/// [`AppModel::shown_snapshot`]). The quiet mode does not end here, even
/// with the settings from before it: only a read of the whole device
/// tells that.
fn apply_reported(model: &mut AppModel, changes: DeviceChanges, volume_asked: bool) -> Redraw {
    let shown_level = |model: &AppModel| model.shown_snapshot().map(|s| s.status.level);
    let level_before = shown_level(model);
    let Some(snapshot) = model.snapshot.as_mut() else {
        return Redraw::Nothing;
    };
    let new_volume = changes
        .volume
        .filter(|_| !volume_asked)
        .map(|volume| on_known_scale(snapshot.volume, volume))
        .filter(|volume| snapshot.volume.replace(*volume) != Some(*volume));
    if let Some(level) = changes.noise_cancelling {
        snapshot.status.level = level;
    }
    if model.current_page != Page::Overview {
        Redraw::Nothing
    } else if shown_level(model) != level_before {
        Redraw::Page
    } else {
        new_volume.map_or(Redraw::Nothing, Redraw::Volume)
    }
}

/// Messages that do not talk to the device; they skip the device
/// queue. The battery tick comes every few seconds: in the queue it
/// would pile up behind a device call that takes minutes (a swap of
/// left and right).
fn window_only(msg: &AppMsg) -> bool {
    matches!(
        msg,
        AppMsg::NavigateTo(_) | AppMsg::Acknowledge | AppMsg::BatteryTick(_)
    )
}

/// The reads the timers repeat: at most one of each waits in the
/// device queue, so a device call that takes minutes (a swap of left
/// and right) does not pile them up behind it.
#[derive(Default)]
struct Repeated(std::cell::Cell<u8>);

impl Repeated {
    fn bit(msg: &AppMsg) -> u8 {
        match msg {
            AppMsg::Refresh => 1,
            AppMsg::RefreshMusic => 2,
            AppMsg::ReloadDevices => 4,
            _ => 0,
        }
    }

    /// Whether `msg` goes to the device queue: not when the same read
    /// already waits there.
    fn admit(&self, msg: &AppMsg) -> bool {
        let waiting = self.0.get();
        self.0.set(waiting | Self::bit(msg));
        waiting & Self::bit(msg) == 0
    }

    /// `msg` left the device queue.
    fn taken(&self, msg: &AppMsg) {
        self.0.set(self.0.get() & !Self::bit(msg));
    }
}

/// A read of the device that waited in the queue while the connection
/// closed or moved to another device: it would open the connection
/// again, to a device that may not answer. A `Connect` reads it all.
fn stale(msg: &AppMsg, model: &AppModel) -> bool {
    matches!(msg, AppMsg::Refresh | AppMsg::RefreshMusic)
        && model.connection != ConnectionState::Connected
}

/// A profile or the quiet mode failed: the settings before the one that
/// failed did change, so read what the device has now.
fn asks_for_refresh(outcome: &Outcome) -> bool {
    matches!(outcome, Outcome::Settings { result: Err(_), .. })
}

/// The connection to the device closed after a failed command: show
/// the device as not answering instead of its last known state.
fn lose_device(model: &mut AppModel, address: Option<String>) {
    let Some(address) = address else { return };
    let name = model.device_name(&address);
    tracing::warn!(target: "device", "{address} stopped answering; connection closed");
    model.log_error(format!(
        "{name} stopped answering (switched off or out of range)"
    ));
    model.snapshot = None;
    // The device card says it already.
    model.command_error = None;
    model.history.clear();
    model.music = None;
    model.connection = ConnectionState::Lost(LostDevice::new(address));
}

/// What the device card says about a connection that failed: the
/// library's message, or a translated one when the device did not
/// answer the connection, or accepted it and does not answer, or when
/// this computer already has a connection to it.
fn connect_error_text(e: &anyhow::Error) -> String {
    if is_no_sessions_left(e) {
        return t!("hero-no-sessions-left");
    }
    match e.downcast_ref::<audiovek::BoseError>() {
        Some(audiovek::BoseError::Unreachable { .. }) => t!("hero-failed-unreachable"),
        Some(e) if e.is_no_answer() => t!("hero-failed-no-answer"),
        Some(e) if e.is_channel_busy() => t!("hero-failed-busy"),
        _ => e.to_string(),
    }
}

/// What the page says when the session count refused a join, or a swap,
/// which ends with one: the speakers without the places for it, and the
/// way out. `None` for any other error.
fn no_places_text(model: &AppModel, e: &anyhow::Error) -> Option<String> {
    let Some(JoinError::NoPlaces(speakers)) = e.downcast_ref::<JoinError>() else {
        return None;
    };
    let texts = speakers.iter().map(|speaker| {
        let address = audiovek_gui::i18n::format_address(*speaker);
        let name = model.device_name(&address);
        t!("party-no-places", name = name, address = address)
    });
    Some(texts.collect::<Vec<_>>().join("\n"))
}

/// `e` and its causes, as `{e:#}` shows them, without the OS error
/// behind a device that did not answer in time, or a busy channel: it
/// says nothing more.
fn swap_error_text(e: &anyhow::Error) -> String {
    let mut causes = Vec::new();
    for cause in e.chain() {
        causes.push(cause.to_string());
        if cause
            .downcast_ref::<audiovek::BoseError>()
            .is_some_and(|e| e.is_no_answer() || e.is_channel_busy())
        {
            break;
        }
    }
    causes.join(": ")
}

/// The window refused the connection: the session would switch a
/// SoundLink Color II off.
fn is_no_sessions_left(e: &anyhow::Error) -> bool {
    matches!(
        e.downcast_ref::<OpenError>(),
        Some(OpenError::NoSessionsLeft)
    )
}

/// Whether BlueZ's view of a lost device says it is time to open the
/// control connection again; the address to connect to if so.
fn reconnect_lost(model: &mut AppModel) -> Option<String> {
    let connected = {
        let ConnectionState::Lost(lost) = &model.connection else {
            return None;
        };
        model
            .host_devices
            .iter()
            .flatten()
            .find(|d| d.address.eq_ignore_ascii_case(&lost.address))
            .is_some_and(|d| d.connected)
    };
    let ConnectionState::Lost(lost) = &mut model.connection else {
        return None;
    };
    let address = lost
        .observe(connected, std::time::Instant::now())
        .then(|| lost.address.clone())?;
    tracing::info!(target: "device", "{address} is back; connecting again");
    model.auto_reconnect = Some(address.clone());
    Some(address)
}

/// What the window shows; a change triggers a full redraw.
#[derive(PartialEq)]
struct Shown {
    page: Page,
    snapshot: Option<DeviceSnapshot>,
    connection: ConnectionState,
    /// Not in the snapshot: the device does not know about it.
    quiet_mode: bool,
    devices: Option<Vec<PairedBose>>,
    party_busy: bool,
    party_error: Option<String>,
    modes_error: Option<String>,
    device_busy: bool,
    avrcp_player_busy: bool,
    sessions_resetting: bool,
    last_session_refused: Option<String>,
    /// What plays, without the position: the window advances that by
    /// itself, so a new position alone does not redraw the page.
    music: Option<audiovek_gui::services::NowPlaying>,
}

impl Shown {
    fn of(model: &AppModel) -> Self {
        Self {
            page: model.current_page,
            snapshot: model.snapshot.clone(),
            connection: model.connection.clone(),
            quiet_mode: model.quiet_mode(),
            devices: model.host_devices.clone(),
            party_busy: model.party_busy,
            party_error: model.party_error.clone(),
            modes_error: model.modes_error.clone(),
            device_busy: model.device_busy,
            avrcp_player_busy: model.avrcp_player_busy,
            sessions_resetting: model.sessions_resetting,
            last_session_refused: model.last_session_refused.clone(),
            music: model.music.clone().map(|mut m| {
                m.position = None;
                m
            }),
        }
    }
}

/// Dump the GTK widget tree rooted at `widget` to a `String`.
fn dump_widget_tree(widget: &gtk::Widget, depth: usize, out: &mut String) {
    use std::fmt::Write as _;
    let indent = "  ".repeat(depth);
    let type_name = widget.type_().name().to_string();
    let name = widget.widget_name().to_string();
    let classes: Vec<String> = widget
        .css_classes()
        .iter()
        .map(|c| c.as_str().to_string())
        .collect();
    let classes_str = classes.join(",");
    let label_summary = if let Ok(label) = widget.clone().downcast::<gtk::Label>() {
        format!("  «{}»", label.text())
    } else {
        String::new()
    };
    let _ = writeln!(
        out,
        "{indent}{type_name}#{name} [{classes_str}]{label_summary}",
    );
    let mut cursor = widget.first_child();
    while let Some(child) = cursor {
        dump_widget_tree(&child, depth + 1, out);
        match child.next_sibling() {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
}

/// Result of the blocking device call behind one [`AppMsg`].
enum Outcome {
    /// The message does not talk to the device.
    None,
    /// What plays, and when it was asked for: the position is from
    /// about then, not from when the answer arrived.
    Music(
        std::time::Instant,
        anyhow::Result<Option<audiovek_gui::services::NowPlaying>>,
    ),
    Snapshot(anyhow::Result<Box<DeviceSnapshot>>),
    /// A profile or the quiet mode, and what it was to change.
    Settings {
        change: SettingsChange,
        result: anyhow::Result<Box<DeviceSnapshot>>,
    },
    /// The settings the device has before `change` turns the quiet mode
    /// on; nothing was sent yet. Only [`device_calls`] sees it.
    BeforeQuietMode {
        change: SettingsChange,
        before: ProfileSettings,
    },
    Unit(anyhow::Result<()>),
    /// The paired devices, and the audio link to the current one.
    Devices {
        devices: anyhow::Result<Vec<PairedBose>>,
        audio: Option<audiovek::AudioState>,
    },
    /// A party-mode change, and the restart of this computer's audio
    /// stream that follows a successful one.
    Party {
        result: anyhow::Result<Box<DeviceSnapshot>>,
        restart: Option<anyhow::Result<bool>>,
    },
    Text(anyhow::Result<String>),
    /// The volume just set, and the top of the device's scale.
    Volume(anyhow::Result<audiovek::Volume>),
}

impl Outcome {
    fn snapshot(self) -> anyhow::Result<DeviceSnapshot> {
        match self {
            Outcome::Snapshot(r) | Outcome::Settings { result: r, .. } => r.map(|b| *b),
            Outcome::Unit(r) => r.and_then(|()| anyhow::bail!("no snapshot returned")),
            Outcome::Party { result, .. } => result.map(|b| *b),
            Outcome::Music(_, r) => r.and_then(|_| anyhow::bail!("no snapshot returned")),
            Outcome::Devices { .. }
            | Outcome::BeforeQuietMode { .. }
            | Outcome::Text(_)
            | Outcome::Volume(_)
            | Outcome::None => {
                anyhow::bail!("no device call was made")
            }
        }
    }

    fn unit(self) -> anyhow::Result<()> {
        match self {
            Outcome::Snapshot(r) | Outcome::Settings { result: r, .. } => r.map(|_| ()),
            Outcome::Unit(r) => r,
            Outcome::Party { result, .. } => result.map(|_| ()),
            Outcome::Music(_, r) => r.map(|_| ()),
            Outcome::Devices { .. }
            | Outcome::BeforeQuietMode { .. }
            | Outcome::Text(_)
            | Outcome::Volume(_)
            | Outcome::None => {
                anyhow::bail!("no device call was made")
            }
        }
    }
}

/// A device can report "stopped" while the music plays (a QC Ultra
/// did, right after connecting, until the phone reported a change),
/// but its position still moves: playing when it advanced since the
/// last read, paused when it did not.
fn infer_play_state(
    now: &mut audiovek_gui::services::NowPlaying,
    before: Option<&audiovek_gui::services::NowPlaying>,
) {
    use audiovek::PlayState;
    use audiovek_gui::services::MusicSource;
    if now.state != PlayState::Stopped || now.source != MusicSource::Device {
        return;
    }
    let (Some(position), Some(previous)) = (now.position, before.and_then(|b| b.position)) else {
        return;
    };
    now.state = if position == previous {
        PlayState::Paused
    } else {
        PlayState::Playing
    };
}

/// Short name of a message for the pump's timing log.
fn msg_kind(msg: &AppMsg) -> String {
    let text = format!("{msg:?}");
    let end = text.find(['(', ' ', '{']).unwrap_or(text.len());
    text[..end].to_owned()
}

/// Run the device calls behind `msg`, each with `call`, and return what
/// the last one did; `None` when one panicked.
///
/// It is one call, but for turning the quiet mode on. There the first
/// one only reads the settings to give back, `keep` puts them in the
/// model and in the file, and only then the second one changes the
/// device: the app can close at any moment and still have the way back.
/// The pump runs no other message in between, so both go to the same
/// device, also when the user has just picked another one.
async fn device_calls(
    msg: AppMsg,
    change: Option<SettingsChange>,
    call: impl AsyncFn(AppMsg, Option<SettingsChange>) -> Option<(AppMsg, Outcome, bool)>,
    keep: impl FnOnce(SettingsChange, ProfileSettings) -> SettingsChange,
) -> Option<(AppMsg, Outcome, bool)> {
    match call(msg, change).await? {
        (msg, Outcome::BeforeQuietMode { change, before }, _) => {
            call(msg, Some(keep(change, before))).await
        }
        done => Some(done),
    }
}

/// Run one device call behind `msg` (see [`device_calls`]); `change` is
/// the model's [`AppModel::settings_change`] for it. It blocks on socket
/// I/O with the real service, so the pump runs it with
/// `gio::spawn_blocking`, never on the GTK main thread.
fn call_service(
    service: &Arc<dyn DeviceService>,
    msg: &AppMsg,
    change: Option<SettingsChange>,
) -> Outcome {
    use audiovek_gui::app::model::AppMsg as M;
    let snap = |r: anyhow::Result<DeviceSnapshot>| Outcome::Snapshot(r.map(Box::new));
    match msg {
        M::Connect(address) => snap(service.connect(address)),
        M::Disconnect => {
            service.disconnect();
            Outcome::None
        }
        M::AllowLastSession => {
            service.allow_last_session();
            Outcome::None
        }
        M::ResetSessions => {
            if let Err(e) = service.reset_sessions() {
                tracing::warn!(target: "sessions", "reset: {e}");
                // It failed before it ran: the progress dialog waits for
                // an end.
                if matches!(sessions::state(), Some(ResetState::Running { .. })) {
                    sessions::set_state(ResetState::Done(Err(ResetFailure::Other(e.to_string()))));
                }
            }
            Outcome::None
        }
        M::ReloadDevices => Outcome::Devices {
            devices: service.known_devices(),
            audio: service.audio_state(),
        },
        M::Refresh => snap(service.refresh()),
        M::SetExperimental(on) => {
            service.set_experimental(*on);
            // Read the features it shows or hides, when connected.
            if service.is_open() {
                snap(service.refresh())
            } else {
                Outcome::None
            }
        }
        M::SetNoiseCancelling(level) => snap(service.set_noise_cancelling(*level)),
        M::SetAutoOff(min) => snap(service.set_auto_off(*min)),
        M::SetLanguage {
            language,
            voice_prompts,
        } => snap(service.set_language(*language, *voice_prompts)),
        M::SetVoicePrompts(on) => snap(service.set_voice_prompts(*on)),
        M::SetPairing(on) => snap(service.set_pairing(*on)),
        M::SetName(name) => snap(service.set_name(name)),
        M::SetVolume(level) => Outcome::Volume(service.set_volume(*level)),
        M::SendMediaKey(key) => Outcome::Unit(service.send_media_key(*key)),
        M::RefreshMusic => Outcome::Music(std::time::Instant::now(), service.now_playing()),
        M::Playback { source, key } => Outcome::Unit(service.playback(source, *key)),
        M::SetSelfVoice(level) => snap(service.set_self_voice(*level)),
        M::SetShortcut(action) => snap(service.set_shortcut(*action)),
        M::PairedConnect(addr) => snap(service.connect_device(*addr)),
        M::PairedDisconnect(addr) => snap(service.disconnect_device(*addr)),
        M::PairedRemove(addr) => snap(service.remove_device(*addr)),
        M::JoinParty { peer, source } => party(service, service.join_party(*peer, *source)),
        M::LeaveParty(peer) => party(service, service.leave_party(*peer)),
        M::SetPartyMode(mode) => party(service, service.set_party_mode(*mode)),
        M::SwapStereo { peer, source } => {
            let result = service.swap_stereo(*peer, *source);
            audiovek_gui::services::swap::finish();
            party(service, result)
        }
        M::SetAudioMode(slot) => snap(service.set_audio_mode(*slot)),
        M::SaveAudioMode { slot, mode } => snap(service.save_audio_mode(*slot, mode)),
        M::DeleteAudioMode(slot) => snap(service.delete_audio_mode(*slot)),
        M::SetAudioModeFavorite { slot, favorite } => {
            snap(service.set_audio_mode_favorite(*slot, *favorite))
        }
        M::Use44100 => Outcome::Text(
            audiovek_gui::services::audio::use_44100_for_bluetooth()
                .map(|path| path.display().to_string()),
        ),
        M::EnableAvrcpPlayer => snap(
            audiovek_gui::services::mpris::enable_avrcp_player().and_then(|()| service.refresh()),
        ),
        M::ApplyProfile(_) | M::SetQuietMode(_) => match change {
            // Nothing is sent before the settings to give back are kept.
            Some(change) if change.quiet_mode && change.before_quiet_mode.is_none() => {
                read_before_quiet_mode(service, change)
            }
            Some(change) => Outcome::Settings {
                result: service.apply_settings(change.settings).map(Box::new),
                change,
            },
            None => Outcome::None,
        },
        _ => Outcome::None,
    }
}

/// Read the settings that the quiet mode `change` turns on gives back.
/// From the device: the snapshot of the window can be a minute old, and
/// the button on the earcup changes the noise cancelling without the
/// window knowing.
fn read_before_quiet_mode(service: &Arc<dyn DeviceService>, change: SettingsChange) -> Outcome {
    let before = service.status().and_then(|status| {
        ProfileSettings::from_status(&status)
            .ok_or_else(|| anyhow::anyhow!(t!("quiet-mode-unavailable")))
    });
    match before {
        Ok(before) => Outcome::BeforeQuietMode { change, before },
        Err(e) => Outcome::Settings {
            change,
            result: Err(e),
        },
    }
}

/// After a party-mode change the speaker stays silent until this
/// computer restarts its audio stream; give it a moment first (it
/// announces the new mode).
fn party(service: &Arc<dyn DeviceService>, result: anyhow::Result<DeviceSnapshot>) -> Outcome {
    let restart = result.is_ok().then(|| {
        std::thread::sleep(PARTY_RESTART_DELAY);
        service.restart_audio_stream()
    });
    Outcome::Party {
        result: result.map(Box::new),
        restart,
    }
}

/// Wait between a party-mode change and the audio-stream restart.
const PARTY_RESTART_DELAY: Duration = Duration::from_secs(2);

/// Log the audio-stream restart that follows a party-mode change.
fn log_restart(model: &mut AppModel, outcome: &Outcome) {
    if let Outcome::Party {
        restart: Some(restart),
        ..
    } = outcome
    {
        match restart {
            Ok(true) => model.log_info("restarted the audio stream from this computer"),
            Ok(false) => {}
            Err(e) => model.log_error(format!(
                "restart the audio stream: {e}; pause and play the music"
            )),
        }
    }
}

/// The name of a source paired with the Bose device, else its address.
fn source_name(model: &AppModel, address: audiovek::BdAddr) -> String {
    model
        .snapshot
        .iter()
        .flat_map(|s| &s.devices)
        .find(|d| d.address == address)
        .and_then(|d| std::str::from_utf8(&d.name[..d.name_len]).ok())
        .map_or_else(
            || audiovek_gui::i18n::format_address(address),
            str::to_owned,
        )
}

/// The answer to a profile or to the quiet mode; `command` names it in
/// the log, `what` on screen.
fn apply_change(model: &mut AppModel, outcome: Outcome, command: &str, what: &str) {
    let Outcome::Settings { change, result } = outcome else {
        return;
    };
    // The window can be connecting to another device by now.
    let shown = model.connection == ConnectionState::Connected;
    match result {
        Ok(snap) => {
            model.log_success(command);
            if shown {
                model.snapshot = Some(*snap);
            }
        }
        // Only the read failed, and the pump asks for another one. The
        // settings are in the device: without the ones from before, the
        // quiet mode would have no way back.
        Err(e) if e.is::<SettingsAccepted>() => {
            model.log_error(format!("{command}: {e:#}"));
            if let Some(snap) = model.snapshot.as_mut().filter(|_| shown) {
                change.settings.write_to(&mut snap.status);
            }
        }
        Err(e) => {
            model.command_failed(command, what, &e);
            return model.change_failed(change);
        }
    }
    model.accept_change(change);
}

fn apply(model: &mut AppModel, msg: AppMsg, outcome: Outcome) {
    use audiovek_gui::app::model::AppMsg as M;
    match msg {
        M::Connect(address) => match outcome.snapshot() {
            Ok(snap) => {
                tracing::info!(target: "device", "connected to {address} ({})", snap.name);
                model.log_success(format!("connected to {}", snap.name));
                model.snapshot = Some(snap);
                model.connection = ConnectionState::Connected;
                model.auto_reconnect = None;
                model.check_quiet_mode();
                // The simulator must not replace the real device
                // the next launch reconnects to.
                if !model.simulator {
                    model.persisted.last_address = Some(address);
                    model.save_state();
                }
            }
            Err(e) => {
                tracing::warn!(target: "device", "connect {address}: {e}");
                model.log_error(format!("connect {address}: {e}"));
                model.snapshot = None;
                model.connection = if is_no_sessions_left(&e) {
                    // Never by itself: the card offers to connect anyway.
                    model.auto_reconnect = None;
                    model.last_session_refused = Some(address);
                    ConnectionState::Error(connect_error_text(&e))
                } else if model.auto_reconnect.take().as_deref() == Some(&address) {
                    // Still not answering: wait for the link again.
                    let mut lost = LostDevice::new(address);
                    lost.link_dropped = true;
                    ConnectionState::Lost(lost)
                } else {
                    ConnectionState::Error(connect_error_text(&e))
                };
            }
        },
        M::AllowLastSession => {
            model.log_info("the next connection may switch the speaker off");
        }
        M::ResetSessions => {
            model.sessions_resetting = false;
            match sessions::state() {
                Some(ResetState::Done(Ok(end))) => {
                    // Its count starts from zero; the page shows it
                    // until the window sees the speaker go. One that was
                    // not saved is unknown until the next read.
                    if let Some(count) = model.snapshot.as_mut().and_then(|s| s.sessions.as_mut()) {
                        count.used = end.saved.then_some(0);
                        // Switched off: no channel is open.
                        count.open_places = 0;
                    }
                    if end.saved {
                        model.log_success(format!(
                            "session count reset: the speaker had {} sessions left",
                            end.left
                        ))
                    } else {
                        model.log_error(format!(
                            "session count reset: the speaker had {} sessions left and switched \
                             itself off, but its count could not be saved as zero",
                            end.left
                        ))
                    }
                }
                Some(ResetState::Done(Err(failure))) => {
                    // The page was out of date: show what the next read
                    // of the count will. After any other failure it keeps
                    // its count and its button: the cause may pass.
                    if let ResetFailure::NoFolder(reason) = &failure {
                        if let Some(count) =
                            model.snapshot.as_mut().and_then(|s| s.sessions.as_mut())
                        {
                            count.used = None;
                            count.no_folder = Some(*reason);
                        }
                    }
                    model.log_error(format!("session count reset: {failure:?}"))
                }
                _ => {}
            }
        }
        M::Disconnect => {
            if let Some(snap) = model.snapshot.take() {
                tracing::info!(target: "device", "disconnected from {}", snap.name);
                model.log_info(format!("disconnected from {}", snap.name));
            }
            model.history.clear();
            model.music = None;
            model.connection = ConnectionState::NotStarted;
        }
        M::ReloadDevices => {
            if let Outcome::Devices { devices, audio } = outcome {
                if let (Some(snapshot), Some(audio)) = (model.snapshot.as_mut(), audio) {
                    snapshot.audio = Some(audio);
                }
                match devices {
                    Ok(devices) => model.host_devices = Some(devices),
                    Err(e) => {
                        tracing::warn!(target: "bluez", "paired devices: {e}");
                        model.host_devices = None;
                    }
                }
            }
        }
        M::Refresh => match outcome.snapshot() {
            Ok(snap) => {
                tracing::info!(target: "device", "refreshed {}", snap.name);
                model.snapshot = Some(snap.clone());
                model.connection = ConnectionState::Connected;
                model.check_quiet_mode();
                model.log_success(format!("refreshed: {}", snap.name));
            }
            Err(e) => model.log_error(format!("refresh: {e}")),
        },
        M::SetExperimental(on) => {
            model.persisted.experimental = on;
            model.save_state();
            model.log_info(format!(
                "experimental features {}",
                if on { "on" } else { "off" }
            ));
            match outcome {
                Outcome::None => {}
                outcome => match outcome.snapshot() {
                    Ok(snap) if model.connection == ConnectionState::Connected => {
                        model.snapshot = Some(snap);
                    }
                    Ok(_) => {}
                    Err(e) => model.log_error(format!("refresh: {e}")),
                },
            }
        }
        M::SetNoiseCancelling(_) => match outcome.snapshot() {
            Ok(snap) => {
                model.log_success("set noise cancelling");
                model.snapshot = Some(snap);
                model.connection = ConnectionState::Connected;
            }
            Err(e) => model.command_failed("set NC", &t!("anc-title"), &e),
        },
        M::SetAutoOff(_) => match outcome.snapshot() {
            Ok(snap) => {
                model.log_success("set auto-off");
                model.snapshot = Some(snap);
                model.connection = ConnectionState::Connected;
            }
            Err(e) => model.command_failed("set auto-off", &t!("auto-off-title"), &e),
        },
        M::SetLanguage { .. } => match outcome.snapshot() {
            Ok(snap) => {
                model.log_success("set language");
                model.snapshot = Some(snap);
                model.connection = ConnectionState::Connected;
            }
            Err(e) => model.command_failed("set lang", &t!("prompt-language-title"), &e),
        },
        M::SetVoicePrompts(_) => match outcome.snapshot() {
            Ok(snap) => {
                model.log_success("set voice prompts");
                model.snapshot = Some(snap);
                model.connection = ConnectionState::Connected;
            }
            Err(e) => model.command_failed("set voice prompts", &t!("voice-prompts-title"), &e),
        },
        M::SetPairing(_) => match outcome.snapshot() {
            Ok(snap) => {
                model.log_success("toggle pairing");
                model.snapshot = Some(snap);
                model.connection = ConnectionState::Connected;
            }
            Err(e) => model.command_failed("set pairing", &t!("pairing-title"), &e),
        },
        M::SetName(name) => match outcome.snapshot() {
            Ok(snap) => {
                model.log_success(format!("renamed to {name}"));
                model.snapshot = Some(snap);
                model.connection = ConnectionState::Connected;
            }
            Err(e) => model.command_failed("set name", &t!("hero-rename"), &e),
        },
        M::SetVolume(level) => match outcome {
            Outcome::Volume(Ok(volume)) => {
                model.log_success(format!("volume set to {level} / {}", volume.max));
                // The level shown is the newest one the slider asked for
                // (a newer one may be waiting), on the scale already known.
                if let Some(snap) = model.snapshot.as_mut() {
                    snap.volume.get_or_insert(volume);
                }
                model.connection = ConnectionState::Connected;
            }
            Outcome::Volume(Err(e)) => model.command_failed("set volume", &t!("volume-title"), &e),
            _ => {}
        },
        M::SendMediaKey(key) => match outcome.unit() {
            Ok(()) => {
                model.log_success(format!("media key sent: {key:?}"));
            }
            Err(e) => model.command_failed("media key", &t!("media-title"), &e),
        },
        M::RefreshMusic => {
            if let Outcome::Music(asked_at, result) = outcome {
                match result {
                    Ok(mut music) => {
                        tracing::debug!(target: "music", "{music:?}");
                        if let Some(now) = music.as_mut() {
                            infer_play_state(now, model.music.as_ref());
                        }
                        model.music = music;
                        model.music_read_at = Some(asked_at);
                    }
                    Err(e) => {
                        tracing::debug!(target: "music", "music status: {e}");
                        model.music = None;
                    }
                }
            }
        }
        M::Playback { .. } => {
            if let Err(e) = outcome.unit() {
                model.command_failed("media key", &t!("media-title"), &e);
            }
        }
        M::SetSelfVoice(_) => match outcome.snapshot() {
            Ok(snap) => {
                model.log_success("set self-voice");
                model.snapshot = Some(snap);
                model.connection = ConnectionState::Connected;
            }
            Err(e) => model.command_failed("set self-voice", &t!("self-voice-title"), &e),
        },
        M::SetShortcut(action) => match outcome.snapshot() {
            Ok(snap) => {
                model.log_success(format!("set shortcut: {action:?}"));
                model.snapshot = Some(snap);
                model.connection = ConnectionState::Connected;
            }
            Err(e) => model.command_failed("set shortcut", &t!("shortcut-title"), &e),
        },
        M::PairedConnect(addr) => match outcome.snapshot() {
            Ok(snap) => {
                let formatted = audiovek_gui::i18n::format_address(addr);
                model.log_success(format!("connecting source {formatted}"));
                model.snapshot = Some(snap);
                model.connection = ConnectionState::Connected;
            }
            Err(e) => model.command_failed("connect device", &source_name(model, addr), &e),
        },
        M::PairedDisconnect(addr) => match outcome.snapshot() {
            Ok(snap) => {
                let formatted = audiovek_gui::i18n::format_address(addr);
                model.log_success(format!("disconnecting source {formatted}"));
                model.snapshot = Some(snap);
                model.connection = ConnectionState::Connected;
            }
            Err(e) => model.command_failed("disconnect device", &source_name(model, addr), &e),
        },
        M::PairedRemove(addr) => match outcome.snapshot() {
            Ok(snap) => {
                let formatted = audiovek_gui::i18n::format_address(addr);
                model.log_success(format!("removed source {formatted}"));
                model.snapshot = Some(snap);
                model.connection = ConnectionState::Connected;
            }
            Err(e) => model.command_failed("remove device", &source_name(model, addr), &e),
        },
        M::JoinParty { peer, .. } => {
            model.party_busy = false;
            log_restart(model, &outcome);
            let formatted = audiovek_gui::i18n::format_address(peer);
            match outcome.snapshot() {
                Ok(snap) => {
                    model.log_success(format!("joined {formatted}: party mode"));
                    model.snapshot = Some(snap);
                    if !model.simulator {
                        model.persisted.party_peer = Some(formatted);
                        model.save_state();
                    }
                }
                Err(e) => {
                    let refused = no_places_text(model, &e);
                    model.party_error = Some(refused.unwrap_or_else(|| e.to_string()));
                    model.log_error(format!("join {formatted}: {e}"));
                }
            }
        }
        M::LeaveParty(peer) => {
            model.party_busy = false;
            log_restart(model, &outcome);
            let formatted = audiovek_gui::i18n::format_address(peer);
            match outcome.snapshot() {
                Ok(snap) => {
                    model.log_success(format!("separated {formatted}"));
                    model.snapshot = Some(snap);
                    if !model.simulator {
                        model.persisted.party_peer = None;
                        model.save_state();
                    }
                }
                Err(e) => {
                    model.party_error = Some(e.to_string());
                    model.log_error(format!("separate {formatted}: {e}"));
                }
            }
        }
        M::SwapStereo { peer, .. } => {
            model.party_busy = false;
            log_restart(model, &outcome);
            let new = audiovek_gui::i18n::format_address(peer);
            let old = model.active_address();
            match outcome.snapshot() {
                Ok(snap) => {
                    model.log_success(format!(
                        "swapped left and right: {new} plays the left channel"
                    ));
                    model.snapshot = Some(snap);
                    model.connection = ConnectionState::Connected;
                    if !model.simulator {
                        model.persisted.last_address = Some(new);
                        // The speaker joined to it now.
                        model.persisted.party_peer = old;
                        model.save_state();
                    }
                }
                Err(e) => {
                    let error = swap_error_text(&e);
                    model.log_error(format!("swap left and right: {error}"));
                    model.party_error = Some(no_places_text(model, &e).unwrap_or(error));
                    // It stopped on the other speaker: show that one.
                    let moved = e
                        .downcast_ref::<audiovek_gui::services::swap::MovedTo>()
                        .map(|m| m.0.clone());
                    if let Some(moved) = moved {
                        model.snapshot = None;
                        model.connection = ConnectionState::Connecting(moved.clone());
                        // If it does not answer, show it as lost and
                        // connect again once it is back.
                        model.auto_reconnect = Some(moved.clone());
                        model.connect_next = Some(moved);
                    }
                }
            }
        }
        M::SetPartyMode(mode) => {
            model.party_busy = false;
            log_restart(model, &outcome);
            match outcome.snapshot() {
                Ok(snap) => {
                    model.log_success(format!("party mode: {mode:?}"));
                    model.snapshot = Some(snap);
                }
                Err(e) => {
                    model.party_error = Some(e.to_string());
                    model.log_error(format!("party mode {mode:?}: {e}"));
                }
            }
        }
        M::SetAudioMode(_)
        | M::SaveAudioMode { .. }
        | M::DeleteAudioMode(_)
        | M::SetAudioModeFavorite { .. } => {
            let done = match &msg {
                M::SaveAudioMode { mode, .. } => format!("saved audio mode {}", mode.name),
                M::DeleteAudioMode(slot) => format!("deleted the audio mode in slot {slot}"),
                M::SetAudioModeFavorite { slot, favorite } => format!(
                    "the audio mode in slot {slot} is {} a favourite",
                    if *favorite { "now" } else { "no longer" }
                ),
                _ => "switched the audio mode".to_owned(),
            };
            match outcome.snapshot() {
                Ok(snap) => {
                    model.log_success(done);
                    model.snapshot = Some(snap);
                    model.connection = ConnectionState::Connected;
                }
                Err(e) => {
                    model.asked = None;
                    model.modes_error = Some(e.to_string());
                    model.log_error(format!("audio mode: {e}"));
                }
            }
        }
        M::Use44100 => match outcome {
            Outcome::Text(Ok(path)) => model.log_success(format!(
                "wrote {path}; Bluetooth audio links opened from now on use 44.1 kHz"
            )),
            Outcome::Text(Err(e)) => model.command_failed("44.1 kHz", &t!("party-rate-fix"), &e),
            _ => {}
        },
        M::EnableAvrcpPlayer => {
            model.avrcp_player_busy = false;
            match outcome.snapshot() {
                Ok(snap) => {
                    model.log_success("started mpris-proxy, now and at every login");
                    model.snapshot = Some(snap);
                    model.connection = ConnectionState::Connected;
                }
                Err(e) => model.command_failed("mpris-proxy", &t!("avrcp-player-enable"), &e),
            }
        }
        M::ApplyProfile(profile) => apply_change(
            model,
            outcome,
            &format!("apply profile {}", profile.label()),
            &profile_title(profile),
        ),
        M::SetQuietMode(on) => apply_change(
            model,
            outcome,
            &format!("quiet mode {}", if on { "on" } else { "off" }),
            &t!("quiet-mode-title"),
        ),
        M::Acknowledge => model.log.clear(),
        M::BatteryTick(_) => {
            tracing::trace!("battery tick");
        }
        M::NavigateTo(page) if model.current_page != page => {
            // Only mark the page as dirty when it actually
            // changes, so a duplicate NavigateTo doesn't trigger
            // a no-op render.
            model.current_page = page;
            model.persisted.last_page = Some(page.key().to_string());
            model.save_state();
            model.log_info(format!("navigated to {}", page.title()));
        }
        _ => {}
    }
}

/// Best-effort screenshot: render the widget tree onto an
/// off-screen `Snapshot`, paint the resulting `gsk::RenderNode`
/// onto a `cairo::ImageSurface`, then dump the premultiplied
/// ARGB32 bytes to disk as PPM.
///
/// Why PPM and not PNG? `cairo-rs 0.22` does not re-export
/// `Surface::write_to_png` for every feature combination, and the
/// `png` crate's public API churns between releases; PPM is plain
/// enough to write by hand (header line + raw RGB), avoiding yet
/// another moving target. ImageMagick / `display` / `gimp` open
/// PPM files out of the box.
///
/// Triggered only by `--screenshot PATH`; falls back silently to a
/// log line on any error.
fn capture_widget_ppm(widget: &gtk::Widget, path: &std::path::Path) {
    use std::fs;
    use std::io::Write as _;

    let width = (widget.width().max(780) as u32).clamp(780, 1920);
    let height = (widget.height().max(840) as u32).clamp(840, 3000);

    // Off-screen image surface and cairo context.
    let surface =
        match cairo::ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(target: "screenshot", "cairo surface: {e:?}");
                return;
            }
        };
    let cr = match cairo::Context::new(&surface) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(target: "screenshot", "cairo context: {e:?}");
            return;
        }
    };

    // Fill the background with the libadwaita canvas color
    // so transparent pixels don't survive.
    if adw::StyleManager::default().is_dark() {
        cr.set_source_rgba(0.14, 0.14, 0.14, 1.0);
    } else {
        cr.set_source_rgba(0.96, 0.96, 0.96, 1.0);
    }
    cr.paint().ok();

    // Render the widget into a fresh `Snapshot` and paint the
    // resulting `RenderNode` onto the cairo surface.
    let snapshot = gtk::Snapshot::new();
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    gtk::gdk::prelude::PaintableExt::snapshot(&paintable, &snapshot, width as f64, height as f64);
    if let Some(node) = snapshot.to_node() {
        node.draw(&cr);
    } else {
        tracing::warn!(target: "screenshot", "snapshot had no RenderNode");
    }
    drop(cr);

    // Read the raw premultiplied ARGB32 buffer.
    let raw = match surface.take_data() {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(target: "screenshot", "could not read surface data: {e:?}");
            return;
        }
    };
    let raw_pixels: &[u8] = raw.as_ref();
    let row_bytes = width as usize * 4;
    if raw_pixels.len() < row_bytes * height as usize {
        tracing::warn!(target: "screenshot", "raw pixel buffer too small");
        return;
    }

    let mut file = match fs::File::create(path) {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(target: "screenshot", "open {}: {e}", path.display());
            return;
        }
    };
    // PPM header (P6 = binary RGB; cairo gives us BGRA premultiplied,
    // so after un-premultiplying per row we emit BGR as PPM expects).
    let header = format!("P6\n{width} {height}\n255\n");
    if let Err(e) = file.write_all(header.as_bytes()) {
        tracing::warn!(target: "screenshot", "write header: {e}");
        return;
    }
    let row_pixels = row_bytes;
    let mut buf: Vec<u8> = Vec::with_capacity(width as usize * 3 * height as usize);
    for chunk in raw_pixels.chunks_exact(row_pixels).take(height as usize) {
        for px in chunk.as_chunks::<4>().0 {
            let b = px[0];
            let g = px[1];
            let r = px[2];
            let a = px[3];
            // Un-premultiply if needed; PPM ignores alpha so the
            // fastest path for fully opaque / transparent pixels
            // is to emit directly.
            let (rr, gg, bb) = if a == 0 || a == 255 {
                (r, g, b)
            } else {
                let inv = 255u32 * 255 / a as u32;
                let rr = ((r as u32 * inv) / 255).min(255) as u8;
                let gg = ((g as u32 * inv) / 255).min(255) as u8;
                let bb = ((b as u32 * inv) / 255).min(255) as u8;
                (rr, gg, bb)
            };
            // PPM `P6` writes RGB in big-endian: order is R, G, B.
            // (Many viewers also accept BGR because PPM is barely
            // a standard, but `display` and ImageMagick parse both.)
            buf.extend_from_slice(&[rr, gg, bb]);
        }
    }
    if let Err(e) = file.write_all(&buf) {
        tracing::warn!(target: "screenshot", "write body: {e}");
        return;
    }
    tracing::info!(
        target: "screenshot",
        "wrote screenshot to {} ({} bytes, PPM P6)",
        path.display(),
        buf.len()
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiovek::session_count::ResetEnd;
    use audiovek_gui::app::model::LogLevel;
    use audiovek_gui::services::{ProfileName, Profiles};
    use audiovek_gui::transport::{demo, MockHandle, NO_ANSWER};

    fn device(address: &str, connected: bool) -> PairedBose {
        PairedBose {
            address: address.to_owned(),
            name: address.to_owned(),
            connected,
            product_id: 0x4066,
        }
    }

    #[test]
    fn an_unknown_simulator_is_refused_with_the_valid_ones() {
        assert_eq!(parse_simulator(""), Ok(None));
        for (name, scenario) in MockScenario::ENV_VALUES {
            assert_eq!(parse_simulator(name), Ok(Some(scenario)));
        }
        for unknown in ["qc-2nd-gen", "QC-Ultra", "0", " ", "two\nlines"] {
            let line = parse_simulator(unknown).expect_err("unknown");
            assert_eq!(line.lines().count(), 1, "{line}");
            assert!(line.contains(&format!("{unknown:?}")), "{line}");
            let (_, valid) = line.split_once("valid values: ").expect("the list");
            let valid: Vec<&str> = valid.split(", ").collect();
            assert_eq!(valid, MockScenario::ENV_VALUES.map(|(name, _)| name));
        }
    }

    #[test]
    fn startup_prefers_the_last_device_while_it_is_connected() {
        let devices = Some(vec![
            device("02:00:00:00:00:01", true),
            device("02:00:00:00:00:02", true),
        ]);
        assert_eq!(
            startup_device(Some("02:00:00:00:00:02"), &devices).as_deref(),
            Some("02:00:00:00:00:02")
        );
        // The last device is off: take a connected one.
        let devices = Some(vec![
            device("02:00:00:00:00:01", true),
            device("02:00:00:00:00:02", false),
        ]);
        assert_eq!(
            startup_device(Some("02:00:00:00:00:02"), &devices).as_deref(),
            Some("02:00:00:00:00:01")
        );
    }

    fn model() -> AppModel {
        let service: Arc<dyn DeviceService> = Arc::new(audiovek_gui::services::RealService::new());
        let mut model = AppModel::new(service);
        model.persisted = Default::default();
        model
    }

    const LOST: &str = "02:00:00:00:00:01";

    #[test]
    fn a_closed_connection_shows_the_device_as_lost() {
        let mut m = model();
        m.connection = ConnectionState::Connected;
        lose_device(&mut m, Some(LOST.to_owned()));
        assert!(m.snapshot.is_none());
        assert!(matches!(&m.connection, ConnectionState::Lost(l) if l.address == LOST));
        // A lost device is not "in use" anywhere in the window.
        assert_eq!(m.active_address(), None);
    }

    #[test]
    fn a_lost_device_reconnects_two_minutes_after_its_link_is_back() {
        let mut m = model();
        m.connection = ConnectionState::Lost(LostDevice::new(LOST.to_owned()));
        // The link dropped: nothing to do while BlueZ says so.
        m.host_devices = Some(vec![device(LOST, false)]);
        assert_eq!(reconnect_lost(&mut m), None);
        // Back, but only just.
        m.host_devices = Some(vec![device(LOST, true)]);
        assert_eq!(reconnect_lost(&mut m), None);
        if let ConnectionState::Lost(l) = &mut m.connection {
            l.link_back_since = Some(
                std::time::Instant::now() - audiovek_gui::app::model::RECONNECT_AFTER_LINK_BACK,
            );
        }
        assert_eq!(reconnect_lost(&mut m).as_deref(), Some(LOST));
        assert_eq!(m.auto_reconnect.as_deref(), Some(LOST));
    }

    #[test]
    fn a_failed_reconnect_keeps_the_device_lost() {
        let mut m = model();
        m.auto_reconnect = Some(LOST.to_owned());
        m.connection = ConnectionState::Connecting(LOST.to_owned());
        apply(
            &mut m,
            AppMsg::Connect(LOST.to_owned()),
            Outcome::Snapshot(Err(anyhow::anyhow!("Host is down"))),
        );
        assert!(matches!(&m.connection, ConnectionState::Lost(l) if l.link_dropped));
        // A connection the user asked for shows the error instead.
        m.connection = ConnectionState::Connecting(LOST.to_owned());
        apply(
            &mut m,
            AppMsg::Connect(LOST.to_owned()),
            Outcome::Snapshot(Err(anyhow::anyhow!("Host is down"))),
        );
        assert!(matches!(m.connection, ConnectionState::Error(_)));
        // One that did not answer says so in the user's language.
        apply(
            &mut m,
            AppMsg::Connect(LOST.to_owned()),
            Outcome::Snapshot(Err(audiovek::BoseError::Unreachable {
                address: LOST.to_owned(),
            }
            .into())),
        );
        assert!(
            matches!(&m.connection, ConnectionState::Error(e) if *e == t!("hero-failed-unreachable"))
        );
        // So does one that accepted the connection and does not answer.
        apply(
            &mut m,
            AppMsg::Connect(LOST.to_owned()),
            Outcome::Snapshot(Err(audiovek::BoseError::Io(
                std::io::ErrorKind::WouldBlock.into(),
            )
            .into())),
        );
        assert!(
            matches!(&m.connection, ConnectionState::Error(e) if *e == t!("hero-failed-no-answer"))
        );
        // And one that this computer already has a connection to: EBUSY.
        let mut shown = |code| {
            let e = audiovek::BoseError::Connect {
                address: LOST.to_owned(),
                source: std::io::Error::from_raw_os_error(code),
            };
            apply(
                &mut m,
                AppMsg::Connect(LOST.to_owned()),
                Outcome::Snapshot(Err(e.into())),
            );
            match &m.connection {
                ConnectionState::Error(e) => e.clone(),
                other => panic!("not an error: {other:?}"),
            }
        };
        assert_eq!(shown(16), t!("hero-failed-busy"));
        // Any other shows the library's text: ECONNREFUSED.
        assert_eq!(
            shown(111),
            format!("failed to connect to {LOST}: Connection refused (os error 111)")
        );
    }

    #[test]
    fn a_refused_last_session_is_not_tried_again_by_itself() {
        let mut m = model();
        m.auto_reconnect = Some(LOST.to_owned());
        before_call(&mut m, &AppMsg::Connect(LOST.to_owned()));
        apply(
            &mut m,
            AppMsg::Connect(LOST.to_owned()),
            Outcome::Snapshot(Err(OpenError::NoSessionsLeft.into())),
        );
        assert!(
            matches!(&m.connection, ConnectionState::Error(e) if *e == t!("hero-no-sessions-left"))
        );
        assert_eq!(m.auto_reconnect, None);
        assert_eq!(m.last_session_refused.as_deref(), Some(LOST));
        // Connecting anyway clears it.
        before_call(&mut m, &AppMsg::Connect(LOST.to_owned()));
        assert_eq!(m.last_session_refused, None);
    }

    #[test]
    fn a_volume_sent_by_the_device_keeps_the_known_scale() {
        let volume = |level, max| audiovek::Volume { level, max };
        assert_eq!(
            on_known_scale(Some(volume(16, 31)), volume(12, 32)),
            volume(12, 31)
        );
        assert_eq!(
            on_known_scale(Some(volume(16, 31)), volume(32, 32)),
            volume(31, 31)
        );
        assert_eq!(on_known_scale(None, volume(5, 100)), volume(5, 100));
    }

    /// A noise-cancelling level the device reported by itself.
    fn level_sent(level: audiovek::NoiseCancelling) -> DeviceChanges {
        let mut changes = DeviceChanges::default();
        changes.noise_cancelling = Some(level);
        changes
    }

    /// A volume the device reported by itself, on the simulated scale.
    fn volume_sent(level: u8) -> DeviceChanges {
        let mut changes = DeviceChanges::default();
        changes.volume = Some(audiovek::Volume { level, max: 25 });
        changes
    }

    #[test]
    fn a_change_sent_by_the_device_redraws_no_more_than_it_needs() {
        use audiovek::NoiseCancelling::{High, Low, Off};
        let volume = |level| audiovek::Volume { level, max: 25 };
        let reported = |m: &AppModel| m.snapshot.as_ref().map(|s| (s.status.level, s.volume));
        let mut m = connected();
        assert_eq!(reported(&m), Some((High, Some(volume(12)))));

        // Nothing, and what the window shows already.
        for changes in [DeviceChanges::default(), level_sent(High), volume_sent(12)] {
            assert_eq!(apply_reported(&mut m, changes, false), Redraw::Nothing);
        }
        // A volume moves the slider, a level draws the page.
        assert_eq!(
            apply_reported(&mut m, volume_sent(13), false),
            Redraw::Volume(volume(13))
        );
        assert_eq!(apply_reported(&mut m, level_sent(Low), false), Redraw::Page);
        assert_eq!(reported(&m), Some((Low, Some(volume(13)))));
        // Both: the page, which has the volume.
        let mut both = level_sent(Off);
        both.volume = Some(volume(14));
        assert_eq!(apply_reported(&mut m, both, false), Redraw::Page);
        assert_eq!(reported(&m), Some((Off, Some(volume(14)))));

        // The slider asked for a newer volume: only the level counts.
        both = level_sent(High);
        both.volume = Some(volume(15));
        assert_eq!(apply_reported(&mut m, both, true), Redraw::Page);
        assert_eq!(reported(&m), Some((High, Some(volume(14)))));
        assert_eq!(
            apply_reported(&mut m, volume_sent(15), true),
            Redraw::Nothing
        );

        // Another page: nothing to draw, and the device page is up to
        // date when the user goes back to it.
        m.current_page = Page::MyBose;
        both = level_sent(Low);
        both.volume = Some(volume(16));
        assert_eq!(apply_reported(&mut m, both, false), Redraw::Nothing);
        assert_eq!(reported(&m), Some((Low, Some(volume(16)))));

        // The connection closed meanwhile.
        m.current_page = Page::Overview;
        m.snapshot = None;
        assert_eq!(apply_reported(&mut m, both, false), Redraw::Nothing);
        assert_eq!(reported(&m), None);
    }

    #[test]
    fn a_level_sent_by_the_device_does_not_replace_the_one_just_picked() {
        use audiovek::NoiseCancelling::{High, Low, Off};
        let levels = |m: &AppModel| {
            let level = |s: Option<&DeviceSnapshot>| s.map(|s| s.status.level);
            (level(m.shown_snapshot()), level(m.snapshot.as_ref()))
        };
        let pick = || AppMsg::SetNoiseCancelling(Low);
        let mut m = connected();
        before_call(&mut m, &pick());
        assert_eq!(levels(&m), (Some(Low), Some(High)));
        // The page shows the same as before: nothing to draw.
        assert_eq!(
            apply_reported(&mut m, level_sent(Off), false),
            Redraw::Nothing
        );
        assert_eq!(levels(&m), (Some(Low), Some(Off)));
        // The volume does not wait for that answer.
        assert_eq!(
            apply_reported(&mut m, volume_sent(13), false),
            Redraw::Volume(audiovek::Volume { level: 13, max: 25 })
        );

        // The device takes the level: it stays.
        let (msg, outcome) = calls(&mut m, pick(), |_| {});
        apply(&mut m, msg, outcome);
        m.device_busy = false;
        assert_eq!(levels(&m), (Some(Low), Some(Low)));

        // It refuses the level: back to the last one it reported.
        before_call(&mut m, &AppMsg::SetNoiseCancelling(High));
        apply_reported(&mut m, level_sent(Off), false);
        assert_eq!(levels(&m), (Some(High), Some(Off)));
        let failed = Outcome::Snapshot(Err(anyhow::anyhow!("no answer")));
        apply(&mut m, AppMsg::SetNoiseCancelling(High), failed);
        m.device_busy = false;
        assert_eq!(levels(&m), (Some(Off), Some(Off)));
    }

    #[test]
    fn settings_wait_for_the_device_but_page_switches_do_not() {
        let mut m = model();
        m.connection = ConnectionState::Connected;
        assert!(before_call(&mut m, &AppMsg::SetVoicePrompts(true)));
        assert!(m.device_busy);
        assert!(window_only(&AppMsg::NavigateTo(Page::MyBose)));
        assert!(window_only(&AppMsg::BatteryTick(0)));
        assert!(!window_only(&AppMsg::Refresh));
        // The volume slider is never disabled: it sends each keyboard
        // step.
        let mut m = model();
        m.connection = ConnectionState::Connected;
        assert!(!before_call(&mut m, &AppMsg::SetVolume(10)));
        assert!(!m.device_busy);
    }

    #[test]
    fn the_picked_value_shows_until_the_device_answers() {
        use audiovek::{NoiseCancelling, SelfVoice, ShortcutAction};
        let (handle, _ticker) =
            runtime().block_on(async { audiovek_gui::transport::spawn(None, None) });
        let mut m = model();
        m.snapshot = MockService::new(handle).refresh().ok();
        m.connection = ConnectionState::Connected;
        let level = |m: &AppModel| m.shown_snapshot().map(|s| s.status.level);
        assert_eq!(level(&m), Some(NoiseCancelling::High));

        let set = || AppMsg::SetNoiseCancelling(NoiseCancelling::Low);
        assert!(before_call(&mut m, &set()));
        assert_eq!(level(&m), Some(NoiseCancelling::Low));
        // A second change keeps the first one on screen.
        before_call(&mut m, &AppMsg::SetVoicePrompts(false));
        assert_eq!(level(&m), Some(NoiseCancelling::Low));

        let shown = |m: &AppModel| m.shown_snapshot().map(|s| (s.self_voice, s.pairing));
        before_call(&mut m, &AppMsg::SetSelfVoice(SelfVoice::High));
        before_call(&mut m, &AppMsg::SetPairing(true));
        assert_eq!(shown(&m), Some((Some(SelfVoice::High), Some(true))));
        let shortcut = |m: &AppModel| m.shown_snapshot().and_then(|s| s.shortcut);
        assert_eq!(shortcut(&m), Some(ShortcutAction::VoiceAssistant));
        before_call(
            &mut m,
            &AppMsg::SetShortcut(ShortcutAction::NoiseCancelling),
        );
        assert_eq!(shortcut(&m), Some(ShortcutAction::NoiseCancelling));

        // It failed: back to what the device reported, and say so.
        let failed = Outcome::Snapshot(Err(anyhow::anyhow!("no answer")));
        apply(&mut m, set(), failed);
        m.device_busy = false;
        assert_eq!(level(&m), Some(NoiseCancelling::High));
        assert_eq!(shown(&m), Some((Some(SelfVoice::Off), Some(false))));
        assert_eq!(shortcut(&m), Some(ShortcutAction::VoiceAssistant));
        assert!(m.command_error.is_some_and(|e| e.contains("no answer")));
    }

    #[test]
    fn a_star_shows_as_asked_and_goes_back_after_an_error() {
        let seed = audiovek_gui::transport::MockSeed::qc_ultra();
        let (handle, _ticker) =
            runtime().block_on(async { audiovek_gui::transport::spawn(Some(seed), None) });
        let service = MockService::with_scenario(handle.clone(), MockScenario::QcUltra);
        let mut m = AppModel::new(Arc::new(service));
        m.persisted = Default::default();
        m.snapshot = m.service.refresh().ok();
        m.connection = ConnectionState::Connected;
        let stars = |snapshot: Option<&DeviceSnapshot>| {
            let modes = snapshot?.audio_modes.as_ref()?;
            Some(modes.favorites.as_ref()?.iter().collect::<Vec<u8>>())
        };
        assert_eq!(stars(m.shown_snapshot()), Some(vec![0, 1, 2]));

        let set = |slot, favorite| AppMsg::SetAudioModeFavorite { slot, favorite };
        m.modes_error = Some("an older error".to_owned());
        assert!(before_call(&mut m, &set(1, false)));
        assert!(m.device_busy);
        assert_eq!(m.modes_error, None);
        assert_eq!(stars(m.shown_snapshot()), Some(vec![0, 2]));
        // A second change keeps the first one on screen.
        before_call(&mut m, &set(3, true));
        assert_eq!(stars(m.shown_snapshot()), Some(vec![0, 2, 3]));
        // The headphones answered nothing yet.
        assert_eq!(stars(m.snapshot.as_ref()), Some(vec![0, 1, 2]));

        // It failed: the star is back, and the group says so.
        let failed = Outcome::Snapshot(Err(anyhow::anyhow!("no answer")));
        apply(&mut m, set(1, false), failed);
        assert_eq!(stars(m.shown_snapshot()), Some(vec![0, 1, 2]));
        m.device_busy = false;
        assert_eq!(stars(m.shown_snapshot()), Some(vec![0, 1, 2]));
        assert_eq!(m.modes_error.as_deref(), Some("no answer"));

        // The headphones take it: the next snapshot has it.
        send(&mut m, set(1, false));
        assert_eq!(stars(m.snapshot.as_ref()), Some(vec![0, 2]));
        assert_eq!(m.modes_error, None);
        // One of the only two is refused.
        send(&mut m, set(2, false));
        assert_eq!(stars(m.shown_snapshot()), Some(vec![0, 2]));
        assert!(m.modes_error.is_some());

        // The headphones refuse a first star, which is not blocked here.
        let clear = |slot| handle.write().audio_modes.mark_favorite(slot, false);
        [0, 2].into_iter().for_each(clear);
        m.snapshot = m.service.refresh().ok();
        assert_eq!(stars(m.shown_snapshot()), Some(vec![]));
        send(&mut m, set(1, true));
        assert_eq!(stars(m.shown_snapshot()), Some(vec![]));
        assert!(m.modes_error.is_some_and(|e| e.contains("error 0x08")));
    }

    /// A model connected to the simulated headset, and the headset.
    fn simulated() -> (AppModel, MockHandle) {
        let (handle, _ticker) =
            runtime().block_on(async { audiovek_gui::transport::spawn(None, None) });
        let mut m = AppModel::new(Arc::new(MockService::new(handle.clone())));
        m.persisted = Default::default();
        m.snapshot = m.service.refresh().ok();
        m.connection = ConnectionState::Connected;
        (m, handle)
    }

    fn connected() -> AppModel {
        simulated().0
    }

    /// The device calls behind `msg`, as the pump makes them, without
    /// giving the model the answer; `at_each` runs when each one starts.
    fn calls(m: &mut AppModel, msg: AppMsg, at_each: impl Fn(&mut AppModel)) -> (AppMsg, Outcome) {
        let service = m.service.clone();
        let change = m.settings_change(&msg);
        let model = std::cell::RefCell::new(m);
        let call = async |msg: AppMsg, change: Option<SettingsChange>| {
            at_each(&mut model.borrow_mut());
            let outcome = call_service(&service, &msg, change);
            Some((msg, outcome, true))
        };
        let keep = |change, before| {
            let mut model = model.borrow_mut();
            model.keep_before_quiet_mode(change, before)
        };
        let done = runtime().block_on(device_calls(msg, change, call, keep));
        let (msg, outcome, _) = done.expect("an answer");
        (msg, outcome)
    }

    /// Send `msg` as the pump does; whether the pump then asks for a
    /// `Refresh`.
    fn send(m: &mut AppModel, msg: AppMsg) -> bool {
        before_call(m, &msg);
        let (msg, outcome) = calls(m, msg, |_| {});
        let refresh = asks_for_refresh(&outcome);
        apply(m, msg, outcome);
        m.device_busy = false;
        m.asked = None;
        refresh
    }

    /// Send `msg` to a headset that answers only `answers` of its
    /// requests.
    fn send_failing(m: &mut AppModel, headset: &MockHandle, msg: AppMsg, answers: u8) {
        headset.write().answers_left = Some(answers);
        assert!(send(m, msg), "a failed change asks for a refresh");
        headset.write().answers_left = None;
    }

    fn reported(m: &AppModel) -> Option<ProfileSettings> {
        ProfileSettings::from_status(&m.snapshot.as_ref()?.status)
    }

    fn profile(m: &AppModel) -> Option<ProfileName> {
        Profiles::in_use(&m.shown_snapshot()?.status)
    }

    /// Settings with nothing in common with the Quiet profile's.
    const BEFORE: ProfileSettings = ProfileSettings {
        noise_cancelling: audiovek::NoiseCancelling::Low,
        voice_prompts: true,
        auto_off: audiovek::AutoOff::Min40,
    };

    /// Give the headset the settings `s`, and read them.
    fn set_up(m: &mut AppModel, s: ProfileSettings) {
        m.snapshot = m.service.apply_settings(s).ok();
        assert_eq!(reported(m), Some(s));
    }

    fn saved(path: &std::path::Path) -> PersistedState {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// The settings the file at `path` has for the simulated headset.
    fn saved_entry(path: &std::path::Path) -> Option<ProfileSettings> {
        let entries = saved(path).before_quiet_mode;
        entries.get(demo::DEVICE).copied()
    }

    /// The model of the next launch, with the file at `path`.
    fn restarted(service: Arc<dyn DeviceService>, path: &std::path::Path) -> AppModel {
        let mut m = AppModel::new(service);
        m.persisted = saved(path);
        m.state_path = Some(path.to_owned());
        m
    }

    #[test]
    fn the_quiet_mode_gives_back_the_settings_from_before() {
        let mut m = connected();
        send(&mut m, AppMsg::ApplyProfile(ProfileName::Travel));
        assert_eq!(profile(&m), Some(ProfileName::Travel));
        // One setting changed by hand: no profile is marked.
        let low = audiovek::NoiseCancelling::Low;
        send(&mut m, AppMsg::SetNoiseCancelling(low));
        assert_eq!(profile(&m), None);
        let before = reported(&m);
        assert!(before.is_some());

        // Asking for it twice does not forget them.
        for _ in 0..2 {
            assert!(!send(&mut m, AppMsg::SetQuietMode(true)));
            assert!(m.quiet_mode());
            assert_eq!(profile(&m), Some(ProfileName::Quiet));
        }
        send(&mut m, AppMsg::SetQuietMode(false));
        assert!(!m.quiet_mode());
        assert_eq!(reported(&m), before);
        assert_eq!(m.command_error, None);
        // Off already: nothing to give back.
        assert_eq!(m.settings_change(&AppMsg::SetQuietMode(false)), None);
    }

    #[test]
    fn the_quiet_mode_gives_back_what_the_headset_had_and_not_an_old_snapshot() {
        let (mut m, headset) = simulated();
        set_up(&mut m, BEFORE);
        // The button on the earcup, after the last snapshot.
        let off = audiovek::NoiseCancelling::Off;
        headset.write().noise_cancelling = off;
        assert_eq!(reported(&m), Some(BEFORE), "the window does not know");
        send(&mut m, AppMsg::SetQuietMode(true));
        send(&mut m, AppMsg::SetQuietMode(false));
        assert_eq!(
            reported(&m),
            Some(ProfileSettings {
                noise_cancelling: off,
                ..BEFORE
            })
        );
    }

    #[test]
    fn a_setting_changed_by_hand_does_not_end_the_quiet_mode() {
        let mut m = connected();
        set_up(&mut m, BEFORE);
        send(&mut m, AppMsg::SetQuietMode(true));
        // Also to what it was before: the other two are still changed.
        send(&mut m, AppMsg::SetNoiseCancelling(BEFORE.noise_cancelling));
        send(&mut m, AppMsg::Refresh);
        assert!(m.quiet_mode());
        send(&mut m, AppMsg::SetQuietMode(false));
        assert_eq!(reported(&m), Some(BEFORE));
    }

    #[test]
    fn a_level_sent_by_the_device_does_not_end_the_quiet_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let (mut m, headset) = simulated();
        m.state_path = Some(path.clone());
        // Only the level is different in the Quiet profile.
        let before = ProfileSettings {
            noise_cancelling: audiovek::NoiseCancelling::Off,
            ..Profiles::resolve(ProfileName::Quiet)
        };
        set_up(&mut m, before);
        send(&mut m, AppMsg::SetQuietMode(true));
        assert_eq!(profile(&m), Some(ProfileName::Quiet));

        // The button gives back the only setting that changed.
        headset.write().noise_cancelling = before.noise_cancelling;
        assert_eq!(
            apply_reported(&mut m, level_sent(before.noise_cancelling), false),
            Redraw::Page
        );
        assert_eq!(reported(&m), Some(before));
        assert!(m.quiet_mode());
        assert_eq!(saved_entry(&path), Some(before));

        // The next read of the whole device ends it, as before.
        send(&mut m, AppMsg::Refresh);
        assert!(!m.quiet_mode());
        assert_eq!(saved_entry(&path), None);
    }

    #[test]
    fn a_profile_ends_the_quiet_mode_once_the_device_accepts_it() {
        let (mut m, headset) = simulated();
        send(&mut m, AppMsg::SetQuietMode(true));
        let home = || AppMsg::ApplyProfile(ProfileName::Home);
        send_failing(&mut m, &headset, home(), 0);
        assert!(m.quiet_mode());
        assert_eq!(profile(&m), Some(ProfileName::Quiet));
        assert!(m.command_error.take().is_some());
        send(&mut m, home());
        assert!(!m.quiet_mode());
        assert_eq!(profile(&m), Some(ProfileName::Home));
        assert!(m.persisted.before_quiet_mode.is_empty());
    }

    #[test]
    fn a_quiet_mode_that_fails_to_end_stays_on() {
        let (mut m, headset) = simulated();
        set_up(&mut m, BEFORE);
        send(&mut m, AppMsg::SetQuietMode(true));
        let (snapshot, persisted) = (m.snapshot.clone(), m.persisted.clone());
        send_failing(&mut m, &headset, AppMsg::SetQuietMode(false), 1);
        assert!(m.quiet_mode() && m.shown_quiet_mode());
        assert_eq!(m.snapshot, snapshot);
        assert_eq!(m.persisted, persisted);
        let error = m.command_error.take().expect("an error to show");
        assert!(error.contains(NO_ANSWER) && error.contains(&t!("quiet-mode-title")));
        // Again, after the refresh, and it works.
        send(&mut m, AppMsg::Refresh);
        assert!(m.quiet_mode());
        send(&mut m, AppMsg::SetQuietMode(false));
        assert!(!m.quiet_mode());
        assert_eq!(reported(&m), Some(BEFORE));
    }

    /// How the window reads the headset again after a failure.
    #[derive(Debug, Clone, Copy)]
    enum ReadAgain {
        Refresh,
        /// The failure closed the connection.
        Connect,
        /// The app was closed in between.
        Restart,
    }

    #[test]
    fn a_quiet_mode_that_fails_half_way_keeps_the_way_back() {
        use ReadAgain::{Connect, Refresh, Restart};
        // The headset reports its status, and takes none, one or two of
        // the settings before it stops answering.
        for changed in [0, 1, 2] {
            for read_again in [Refresh, Connect, Restart] {
                let case = format!("{changed} changed, {read_again:?}");
                let tmp = tempfile::tempdir().unwrap();
                let path = tmp.path().join("state.json");
                let (mut m, headset) = simulated();
                m.state_path = Some(path.clone());
                set_up(&mut m, BEFORE);
                let on = AppMsg::SetQuietMode(true);
                send_failing(&mut m, &headset, on, 1 + changed);
                let error = m.command_error.take().expect("an error to show");
                assert!(error.contains(NO_ANSWER), "{case}: {error}");
                // The failure leaves them in the file, before the window
                // reads the headset again.
                assert_eq!(saved_entry(&path), Some(BEFORE), "{case}");

                match read_again {
                    Refresh => {}
                    Connect => lose_device(&mut m, Some(demo::DEVICE.to_owned())),
                    Restart => m = restarted(m.service.clone(), &path),
                }
                send(
                    &mut m,
                    match read_again {
                        Refresh => AppMsg::Refresh,
                        Connect | Restart => AppMsg::Connect(demo::DEVICE.to_owned()),
                    },
                );
                let kept = changed > 0;
                assert_eq!(m.quiet_mode(), kept, "{case}");
                assert_eq!(saved_entry(&path), kept.then_some(BEFORE), "{case}");
                assert_eq!(reported(&m) == Some(BEFORE), !kept, "{case}");
                if kept {
                    // Trying again does not remember the half-changed ones.
                    send(&mut m, AppMsg::SetQuietMode(true));
                    assert_eq!(profile(&m), Some(ProfileName::Quiet), "{case}");
                    send(&mut m, AppMsg::SetQuietMode(false));
                    assert_eq!(reported(&m), Some(BEFORE), "{case}");
                }
            }
        }
    }

    #[test]
    fn the_way_back_is_in_the_file_before_the_headset_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.json");
        let (mut m, headset) = simulated();
        m.state_path = Some(path.clone());
        m.save_state();
        set_up(&mut m, BEFORE);
        let now = || ProfileSettings::from_status(&transport::snapshot_report(&headset.read()));
        // What the file and the headset have when each call starts: the
        // one that reads, and the one that sends.
        let seen = std::cell::RefCell::new(Vec::new());
        let on = AppMsg::SetQuietMode(true);
        calls(&mut m, on, |_| {
            seen.borrow_mut().push((saved_entry(&path), now()));
        });
        assert_eq!(
            seen.into_inner(),
            [(None, Some(BEFORE)), (Some(BEFORE), Some(BEFORE))]
        );
        assert_eq!(now(), Some(Profiles::resolve(ProfileName::Quiet)));
    }

    #[test]
    fn closing_the_app_before_the_answer_keeps_the_way_back() {
        // The headset takes the three settings, or none.
        for (answers, changed) in [(None, true), (Some(1), false)] {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("state.json");
            let (mut m, headset) = simulated();
            m.state_path = Some(path.clone());
            set_up(&mut m, BEFORE);
            headset.write().answers_left = answers;
            // The answer never reaches the model.
            drop(calls(&mut m, AppMsg::SetQuietMode(true), |_| {}));
            headset.write().answers_left = None;
            assert_eq!(saved_entry(&path), Some(BEFORE));

            let mut next = restarted(m.service.clone(), &path);
            send(&mut next, AppMsg::Connect(demo::DEVICE.to_owned()));
            assert_eq!(next.quiet_mode(), changed);
            assert_eq!(saved_entry(&path), changed.then_some(BEFORE));
            if changed {
                assert_eq!(profile(&next), Some(ProfileName::Quiet));
                send(&mut next, AppMsg::SetQuietMode(false));
                assert!(!next.quiet_mode());
            }
            assert_eq!(reported(&next), Some(BEFORE));
        }
    }

    #[test]
    fn a_change_whose_answer_could_not_be_read_ends_the_quiet_mode() {
        for before in [BEFORE, Profiles::resolve(ProfileName::Quiet)] {
            for (msg, want) in [
                (
                    AppMsg::ApplyProfile(ProfileName::Home),
                    Profiles::resolve(ProfileName::Home),
                ),
                (AppMsg::SetQuietMode(false), before),
            ] {
                let (mut m, headset) = simulated();
                set_up(&mut m, before);
                send(&mut m, AppMsg::SetQuietMode(true));
                assert!(m.quiet_mode());
                // It takes the three settings; only the read after them
                // fails.
                send_failing(&mut m, &headset, msg, 3);
                assert!(!m.quiet_mode());
                send(&mut m, AppMsg::Refresh);
                assert!(!m.quiet_mode());
                assert_eq!(reported(&m), Some(want));
            }
        }
    }

    #[test]
    fn only_a_new_snapshot_ends_the_quiet_mode() {
        let (mut m, headset) = simulated();
        set_up(&mut m, BEFORE);
        send_failing(&mut m, &headset, AppMsg::SetQuietMode(true), 2);
        // The window still has the snapshot from before the failure.
        assert_eq!(reported(&m), Some(BEFORE));
        let failed = Outcome::Snapshot(Err(anyhow::anyhow!("late reply")));
        apply(&mut m, AppMsg::Refresh, failed);
        assert!(m.quiet_mode());
    }

    #[test]
    fn a_quiet_mode_over_the_settings_of_its_own_profile() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.json");
        let (mut m, headset) = simulated();
        m.state_path = Some(path.clone());
        set_up(&mut m, Profiles::resolve(ProfileName::Quiet));
        // It fails: nothing could be lost, so it stays off.
        send_failing(&mut m, &headset, AppMsg::SetQuietMode(true), 2);
        assert!(!m.quiet_mode());
        assert_eq!(saved_entry(&path), None);
        assert!(m.command_error.take().is_some());
        // It works: the headset reports the settings from before all the
        // time, which does not end it.
        send(&mut m, AppMsg::SetQuietMode(true));
        send(&mut m, AppMsg::Refresh);
        assert!(m.quiet_mode());
        // On already: a failure keeps it.
        send_failing(&mut m, &headset, AppMsg::SetQuietMode(true), 0);
        assert!(m.quiet_mode());
        send(&mut m, AppMsg::SetQuietMode(false));
        assert!(!m.quiet_mode());
        assert_eq!(profile(&m), Some(ProfileName::Quiet));
    }

    #[test]
    fn a_quiet_mode_whose_answer_could_not_be_read_is_on() {
        let (mut m, headset) = simulated();
        set_up(&mut m, BEFORE);
        let logged = m.log.len();
        // The status and the three settings; only the read after them
        // fails.
        send_failing(&mut m, &headset, AppMsg::SetQuietMode(true), 4);
        assert!(m.quiet_mode());
        assert_eq!(profile(&m), Some(ProfileName::Quiet));
        assert_eq!(m.command_error, None);
        // One line in the log, not an error and a success.
        let lines = &m.log[logged..];
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].message.starts_with("quiet mode on: "));
        send(&mut m, AppMsg::SetQuietMode(false));
        assert_eq!(reported(&m), Some(BEFORE));
    }

    #[test]
    fn the_quiet_mode_sends_nothing_without_the_settings_to_give_back() {
        let (mut m, headset) = simulated();
        let status = |headset: &MockHandle| transport::snapshot_report(&headset.read());
        let before = status(&headset);
        // The headset does not say what it has.
        send_failing(&mut m, &headset, AppMsg::SetQuietMode(true), 0);
        assert!(!m.quiet_mode());
        assert_eq!(status(&headset), before);
        let error = m.command_error.take().expect("an error to show");
        assert!(error.contains(NO_ANSWER), "{error}");

        // It says something that cannot be sent back.
        headset.write().noise_cancelling = audiovek::NoiseCancelling::Dne;
        let before = status(&headset);
        assert!(m.can_switch_quiet_mode(), "the window does not know yet");
        assert!(send(&mut m, AppMsg::SetQuietMode(true)));
        assert!(!m.quiet_mode());
        assert_eq!(status(&headset), before);
        let error = m.command_error.take().expect("an error to show");
        assert!(error.contains(&t!("quiet-mode-unavailable")), "{error}");
        send(&mut m, AppMsg::Refresh);
        assert!(!m.can_switch_quiet_mode());
    }

    #[test]
    fn only_a_failed_change_asks_for_a_refresh() {
        let mut m = connected();
        assert!(!send(&mut m, AppMsg::ApplyProfile(ProfileName::Focus)));
        assert!(!send(&mut m, AppMsg::SetQuietMode(true)));
        assert!(!send(&mut m, AppMsg::Refresh));
        let failed = || anyhow::anyhow!("no answer");
        let change = m
            .settings_change(&AppMsg::SetQuietMode(false))
            .expect("a change");
        assert!(asks_for_refresh(&Outcome::Settings {
            change,
            result: Err(failed()),
        }));
        // The other settings change one thing or nothing.
        assert!(!asks_for_refresh(&Outcome::Snapshot(Err(failed()))));
        // The connection closed: `Connect` reads it all.
        lose_device(&mut m, Some(demo::DEVICE.to_owned()));
        assert!(stale(&AppMsg::Refresh, &m));
    }

    #[test]
    fn the_picked_profile_and_quiet_mode_show_until_the_device_answers() {
        let mut m = connected();
        let before = reported(&m);
        assert!(before_call(
            &mut m,
            &AppMsg::ApplyProfile(ProfileName::Focus)
        ));
        assert!(m.device_busy);
        assert_eq!(profile(&m), Some(ProfileName::Focus));
        assert!(before_call(&mut m, &AppMsg::SetQuietMode(true)));
        assert!(m.shown_quiet_mode() && !m.quiet_mode());
        assert_eq!(profile(&m), Some(ProfileName::Quiet));
        // A profile takes the switch back to off.
        before_call(&mut m, &AppMsg::ApplyProfile(ProfileName::Home));
        assert!(!m.shown_quiet_mode());
        assert_eq!(profile(&m), Some(ProfileName::Home));
        // The device answered nothing yet.
        assert_eq!(reported(&m), before);
    }

    #[test]
    fn a_quiet_mode_with_the_same_settings_still_redraws_the_page() {
        let mut m = connected();
        send(&mut m, AppMsg::ApplyProfile(ProfileName::Quiet));
        let (off, snapshot) = (Shown::of(&m), m.snapshot.clone());
        send(&mut m, AppMsg::SetQuietMode(true));
        assert_eq!(m.snapshot, snapshot);
        assert!(Shown::of(&m) != off);
    }

    #[test]
    fn the_quiet_mode_belongs_to_the_device_that_answered() {
        let mut m = connected();
        set_up(&mut m, BEFORE);
        let on = AppMsg::SetQuietMode(true);
        before_call(&mut m, &on);
        // The user picks another device while this one is asked for the
        // settings to give back.
        let (on, outcome) = calls(&mut m, on, |m| {
            before_call(m, &AppMsg::Connect(demo::SPEAKER.to_owned()));
        });
        apply(&mut m, on, outcome);
        assert!(m.snapshot.is_none(), "the page does not go back to it");
        assert!(matches!(m.connection, ConnectionState::Connecting(_)));
        // The change went to the device it was read from.
        let entry = (demo::DEVICE.to_owned(), BEFORE);
        assert_eq!(m.persisted.before_quiet_mode, [entry].into());
        let status = m.service.status().expect("a status");
        assert_eq!(Profiles::in_use(&status), Some(ProfileName::Quiet));
        // Another device is not in quiet mode; this one still is.
        let mut other = m.service.refresh().expect("a snapshot");
        other.address = audiovek::BdAddr::from_canonical(demo::SPEAKER).unwrap();
        m.snapshot = Some(other);
        assert!(!m.quiet_mode());
        m.snapshot = m.service.refresh().ok();
        assert!(m.quiet_mode());
    }

    #[test]
    fn the_quiet_mode_is_saved_only_where_the_state_is() {
        // A new model saves nothing, so neither the simulator nor a test
        // writes the settings of this computer.
        let mut m = connected();
        assert_eq!(m.state_path, None);

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.json");
        m.state_path = Some(path.clone());
        let before = reported(&m).expect("settings");
        send(&mut m, AppMsg::SetQuietMode(true));
        assert_eq!(saved_entry(&path), Some(before));

        // The next launch finds it on, and gives the settings back.
        let mut next = restarted(m.service.clone(), &path);
        send(&mut next, AppMsg::Connect(demo::DEVICE.to_owned()));
        assert!(next.quiet_mode());
        send(&mut next, AppMsg::SetQuietMode(false));
        assert_eq!(reported(&next), Some(before));
        assert!(saved(&path).before_quiet_mode.is_empty());
    }

    #[test]
    fn a_state_that_cannot_be_saved_is_logged_and_kept_in_memory() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("log");
        let mut m = connected();
        set_up(&mut m, BEFORE);
        // Its folder is a file.
        m.state_path = Some(log.join("state.json"));
        let subscriber = tracing_subscriber::fmt()
            .with_writer(Arc::new(std::fs::File::create(&log).unwrap()))
            .with_ansi(false)
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            send(&mut m, AppMsg::SetQuietMode(true));
        });
        let logged = std::fs::read_to_string(&log).unwrap();
        assert!(
            logged.contains("WARN") && logged.contains("could not save"),
            "{logged}"
        );
        assert!(m.quiet_mode());
        assert_eq!(profile(&m), Some(ProfileName::Quiet));
        send(&mut m, AppMsg::SetQuietMode(false));
        assert_eq!(reported(&m), Some(BEFORE));
    }

    #[test]
    fn starting_mpris_proxy_shows_until_it_ends() {
        let mut m = model();
        m.connection = ConnectionState::Connected;
        let idle = Shown::of(&m);
        assert!(before_call(&mut m, &AppMsg::EnableAvrcpPlayer));
        assert!(m.avrcp_player_busy);
        assert!(Shown::of(&m) != idle, "the end redraws the page");
        let failed = Outcome::Snapshot(Err(anyhow::anyhow!("no systemd")));
        apply(&mut m, AppMsg::EnableAvrcpPlayer, failed);
        assert!(!m.avrcp_player_busy);
    }

    /// The model once a reset asked from a page with 2 places used and one
    /// channel open ended with `result`, and the count its page shows then.
    fn after_reset(
        result: Result<ResetEnd, ResetFailure>,
    ) -> (AppModel, audiovek_gui::services::sessions::SessionCount) {
        use audiovek_gui::services::sessions::SessionCount;
        // The tests that call it share the state of the reset.
        static STATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _alone = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let mut m = model();
        let (handle, _ticker) =
            runtime().block_on(async { audiovek_gui::transport::spawn(None, None) });
        m.snapshot = MockService::new(handle).refresh().ok();
        m.snapshot.as_mut().expect("a snapshot").sessions = Some(SessionCount {
            used: Some(2),
            open_places: 1,
            no_folder: None,
        });
        assert!(before_call(&mut m, &AppMsg::ResetSessions));
        assert!(m.sessions_resetting);
        sessions::set_state(ResetState::Done(result));
        apply(&mut m, AppMsg::ResetSessions, Outcome::None);
        assert!(!m.sessions_resetting);
        let count = m.snapshot.as_ref().and_then(|s| s.sessions);
        (m, count.expect("a session count"))
    }

    #[test]
    fn a_refused_reset_takes_the_reset_off_an_old_page() {
        use audiovek_gui::services::sessions::NoFolder;
        // The page was read while the folder was there.
        for reason in [NoFolder::NotShared, NoFolder::ReadOnly, NoFolder::Unnamed] {
            let (_, count) = after_reset(Err(ResetFailure::NoFolder(reason)));
            assert_eq!((count.used, count.open_places), (None, 1));
            assert_eq!(count.no_folder, Some(reason));
        }
    }

    #[test]
    fn a_reset_that_cannot_save_leaves_the_page_as_it_was() {
        let (m, count) = after_reset(Err(ResetFailure::NotWritable("no room".into())));
        assert_eq!((count.used, count.open_places), (Some(2), 1));
        assert_eq!(count.no_folder, None);
        let line = m.log.last().expect("a line in the log");
        assert_eq!(line.level, LogLevel::Error, "{}", line.message);
        // It says why the reset did not start.
        assert!(line.message.contains("no room"), "{}", line.message);
    }

    #[test]
    fn the_page_shows_zero_only_when_the_reset_saved_it() {
        for (saved, used, level) in [
            (true, Some(0), LogLevel::Success),
            (false, None, LogLevel::Error),
        ] {
            let (m, count) = after_reset(Ok(ResetEnd {
                left: 3,
                predicted: Some(3),
                saved,
            }));
            // The speaker is off: no channel is open.
            assert_eq!((count.used, count.open_places), (used, 0), "{saved}");
            // The reset is offered again.
            assert_eq!(count.no_folder, None);
            let line = m.log.last().expect("a line in the log");
            assert_eq!(line.level, level, "{}", line.message);
            assert_eq!(line.message.contains("could not be saved"), !saved);
        }
    }

    #[test]
    fn a_moving_position_means_playing() {
        use audiovek::PlayState;
        use audiovek_gui::services::{MusicSource, NowPlaying};
        let at = |position| NowPlaying {
            source: MusicSource::Device,
            state: PlayState::Stopped,
            position: Some(position),
            length: None,
            title: None,
            artist: None,
            album: None,
        };
        let mut now = at(66);
        infer_play_state(&mut now, Some(&at(58)));
        assert_eq!(now.state, PlayState::Playing);
        let mut now = at(66);
        infer_play_state(&mut now, Some(&at(66)));
        assert_eq!(now.state, PlayState::Paused);
        // The first read stays as the device said.
        let mut now = at(66);
        infer_play_state(&mut now, None);
        assert_eq!(now.state, PlayState::Stopped);
    }

    #[test]
    fn one_of_each_repeated_read_waits_in_the_queue() {
        let repeated = Repeated::default();
        assert!(repeated.admit(&AppMsg::Refresh));
        assert!(repeated.admit(&AppMsg::RefreshMusic));
        assert!(repeated.admit(&AppMsg::ReloadDevices));
        // A swap runs: the timers keep sending.
        for _ in 0..10 {
            assert!(!repeated.admit(&AppMsg::Refresh));
            assert!(!repeated.admit(&AppMsg::RefreshMusic));
            assert!(!repeated.admit(&AppMsg::ReloadDevices));
        }
        // What the user asks for always goes.
        assert!(repeated.admit(&AppMsg::SetVolume(10)));
        assert!(repeated.admit(&AppMsg::SetVolume(11)));
        repeated.taken(&AppMsg::RefreshMusic);
        assert!(repeated.admit(&AppMsg::RefreshMusic));
        assert!(!repeated.admit(&AppMsg::Refresh));
    }

    #[test]
    fn reads_queued_before_the_connection_moved_are_skipped() {
        let mut m = model();
        m.connection = ConnectionState::Connected;
        assert!(!stale(&AppMsg::Refresh, &m));
        assert!(!stale(&AppMsg::RefreshMusic, &m));
        m.connection = ConnectionState::Connecting(LOST.to_owned());
        assert!(stale(&AppMsg::Refresh, &m));
        assert!(stale(&AppMsg::RefreshMusic, &m));
        assert!(!stale(&AppMsg::Connect(LOST.to_owned()), &m));
        assert!(!stale(&AppMsg::ReloadDevices, &m));
    }

    #[test]
    fn a_swap_that_stopped_on_a_silent_speaker_shows_it_lost() {
        use audiovek_gui::services::swap::MovedTo;
        let mut m = model();
        m.connection = ConnectionState::Connected;
        let peer = audiovek::BdAddr::from_canonical(LOST).unwrap();
        let failed = anyhow::anyhow!("Host is down")
            .context("open the control connection")
            .context(MovedTo(LOST.to_owned()));
        before_call(&mut m, &AppMsg::SwapStereo { peer, source: None });
        apply(
            &mut m,
            AppMsg::SwapStereo { peer, source: None },
            Outcome::Party {
                result: Err(failed),
                restart: None,
            },
        );
        assert_eq!(m.connect_next.as_deref(), Some(LOST));
        let error = m.party_error.clone();
        assert!(error.as_deref().is_some_and(|e| e.contains("Host is down")));
        // The connection to it keeps the error of the swap.
        let connect = AppMsg::Connect(m.connect_next.take().unwrap());
        before_call(&mut m, &connect);
        assert_eq!(m.party_error, error);
        apply(
            &mut m,
            connect,
            Outcome::Snapshot(Err(anyhow::anyhow!("Host is down"))),
        );
        assert!(matches!(&m.connection, ConnectionState::Lost(l) if l.link_dropped));
        // Once it is back, the old error goes.
        before_call(&mut m, &AppMsg::Connect(LOST.to_owned()));
        assert_eq!(m.party_error, None);
    }

    #[test]
    fn a_failed_swap_shows_every_cause_but_the_os_error_of_a_silent_or_busy_speaker() {
        use audiovek::BoseError;
        use audiovek_gui::services::swap::MovedTo;
        let failed = |e: BoseError| {
            anyhow::Error::from(e)
                .context("join A to B")
                .context(MovedTo(LOST.to_owned()))
        };
        // What the page and the log show.
        let shown = |e: anyhow::Error| {
            let mut m = model();
            let peer = audiovek::BdAddr::from_canonical(LOST).unwrap();
            apply(
                &mut m,
                AppMsg::SwapStereo { peer, source: None },
                Outcome::Party {
                    result: Err(e),
                    restart: None,
                },
            );
            let logged = m.log.last().unwrap().message.clone();
            (m.party_error.unwrap(), logged)
        };
        let silent = || BoseError::Io(std::io::ErrorKind::WouldBlock.into());
        let text = format!(
            "stopped after moving to {LOST}: join A to B: the device did not answer in time"
        );
        assert_eq!(
            shown(failed(silent())),
            (text.clone(), format!("swap left and right: {text}"))
        );
        // EBUSY.
        let busy = || BoseError::Connect {
            address: LOST.to_owned(),
            source: std::io::Error::from_raw_os_error(16),
        };
        let text = format!(
            "stopped after moving to {LOST}: join A to B: failed to connect to {LOST}: this \
             computer already has a connection to the device, open or still closing"
        );
        assert_eq!(
            shown(failed(busy())),
            (text.clone(), format!("swap left and right: {text}"))
        );
        // Every other error reads as `{e:#}`, its causes included.
        let refused = || BoseError::Connect {
            address: LOST.to_owned(),
            source: std::io::Error::other("Connection refused"),
        };
        let text = format!("{:#}", failed(refused()));
        assert!(text.ends_with(": Connection refused: Connection refused"));
        assert_eq!(
            shown(failed(refused())),
            (text.clone(), format!("swap left and right: {text}"))
        );
    }

    #[test]
    fn a_join_or_a_swap_without_places_names_the_speaker_and_the_reset() {
        const OTHER: &str = "02:00:00:00:00:02";
        let address = |text| audiovek::BdAddr::from_canonical(text).unwrap();
        let peer = address(LOST);
        let shown = |msg: AppMsg, error: anyhow::Error| {
            let mut m = model();
            m.host_devices = Some(vec![device(LOST, true)]);
            let result = Err(error);
            let restart = None;
            apply(&mut m, msg, Outcome::Party { result, restart });
            assert!(m.connect_next.is_none());
            m.party_error.expect("an error")
        };
        let text =
            |name: &str, address: &str| t!("party-no-places", name = name, address = address);
        let name = device(LOST, true).name;
        let refused = |speakers| anyhow::Error::from(JoinError::NoPlaces(speakers));
        let join = AppMsg::JoinParty { peer, source: None };
        assert_eq!(shown(join, refused(vec![peer])), text(&name, LOST));
        // Refused before the separation, for both. BlueZ does not list
        // the other one, so its address stands for its name.
        let swap = AppMsg::SwapStereo { peer, source: None };
        let error =
            refused(vec![address(OTHER), peer]).context("refused before separating the speakers");
        assert_eq!(
            shown(swap, error),
            format!("{}\n{}", text(OTHER, OTHER), text(&name, LOST))
        );
    }

    #[test]
    fn startup_tries_nothing_without_a_connected_device() {
        let devices = Some(vec![device("02:00:00:00:00:01", false)]);
        assert_eq!(startup_device(Some("02:00:00:00:00:01"), &devices), None);
        assert_eq!(startup_device(None, &Some(Vec::new())), None);
        assert_eq!(startup_device(Some("02:00:00:00:00:01"), &None), None);
    }
}
