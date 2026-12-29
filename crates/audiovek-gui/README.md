# `audiovek-gui`

A GTK4 + libadwaita desktop front-end for the
[`audiovek`](../audiovek) RFCOMM library. Lets you drive a
Bose QuietComfort / SoundLink headphone from a modern Linux desktop
without vendor-supplied tooling — same byte-level protocol, modern UX.

> Bose is a trademark of Bose Corporation. AudioVek is not
> affiliated with or endorsed by Bose.

```text
crates/audiovek-gui
├── src
│   ├── lib.rs          public crate surface
│   ├── main.rs         binary entry point + CLI flags + screenshot dump
│   ├── app
│   │   ├── model.rs    AppModel (single source of truth)
│   │   ├── profiles.rs the profiles and the quiet mode
│   │   ├── view.rs     widget tree assembly
│   │   └── widgets.rs  pure functions that paint AdwToolbarView
│   ├── services
│   │   ├── device.rs        DeviceService trait + RealService + MockService (simulator)
│   │   ├── state.rs         PersistedState + the settings of the 4 profiles (Focus/Travel/Home/Quiet)
│   │   ├── tray.rs          Hand-rolled StatusNotifierItem via gio::DBus
│   │   ├── bluetooth.rs     Hand-rolled BlueZ discovery via gio::DBus
│   │   └── notifications.rs notify-rust → org.freedesktop.Notifications
│   ├── i18n            the translation layer (Fluent, `t!`)
│   └── transport.rs    in-process BoseIo simulator with battery-drain tick
├── locales           one Fluent file per language (en.ftl, es.ftl)
└── resources
    ├── style.css        hero-card, tiles, sparkline, quiet-mode
    ├── icons/…          symbolic + full-color app icon (SVG)
    └── menus/app-menu.ui GMenu XML for the header bar
```

## Building

"Build the window" in
[`CONTRIBUTING.md`](../../CONTRIBUTING.md#build-the-window) says what it
needs on each distribution.

```bash
cargo build --workspace --all-targets          # entire workspace
cargo run -p audiovek-gui                   # interactive launch
cargo run -p audiovek-gui -- --headless      # smoke: writes
                                               # /tmp/audiovek-gui.smoke
cargo run -p audiovek-gui -- --dump-tree    # widget tree dump

# Release build (stripped, ready for distribution).
cargo build --workspace --release --locked
# → target/release/audiovek-gui  (3.6 MB, stripped)
# → target/release/audiovek  (868 KB, the CLI)
# → target/release/libaudiovek.so  (380 KB, the C ABI)
```

## Smoke testing on this host

```bash
# 1) Run in headless mode and check the marker.
cargo build -p audiovek-gui --bin audiovek-gui
RUST_LOG=info target/debug/audiovek-gui --headless --run-secs 7 \
    --mock-tick-ms 250 --low-battery-test
# → /tmp/audiovek-gui.smoke = "ok"

# 2) Watch the libnotify traffic while the app runs.
dbus-monitor --session \
    "interface='org.freedesktop.Notifications',member='Notify'"

# 3) Verify the StatusNotifierItem registered with the KDE
#    Plasma watcher on the session bus.
dbus-monitor --session \
    "interface='org.kde.StatusNotifierWatcher'" 2>&1 | tee /tmp/sni.log
# → expect a `RegisterStatusNotifierItem` call on the watcher

# 4) Verify registration of our application on the D-Bus session bus.
gdbus call --session --dest org.freedesktop.DBus --object-path / \
    --method org.freedesktop.DBus.ListNames | grep airvzxf
```

## CLI flags

| Flag | Effect |
| --- | --- |
| `--address AA:BB:CC:DD:EE:FF` | Connect to this device instead of the last one |
| `--headless` | Render once and exit; writes `/tmp/audiovek-gui.smoke` |
| `--run-secs SECONDS` | Exit cleanly after `SECONDS` |
| `--screenshot PATH` | Save the first frame to `PATH` (headless) |
| `--dump-tree` | Print the GTK widget tree, one widget per line, to stdout |

The app always talks to real devices. Its text follows the desktop
language: English by default, Spanish for `es_*` locales (see
"Translating the GUI" in `CONTRIBUTING.md` to add one).

### Simulated device (developers only)

For tests and screenshots, `AUDIOVEK_GUI_SIMULATOR=1` replaces
the real device with an in-process simulator. Its addresses are
locally administered (`02:00:00:00:00:0N`), so they can never be a
real device, and it does not overwrite the address the next launch
reconnects to. Two hidden flags drive it:

| Flag | Effect |
| --- | --- |
| `--mock-tick-ms MS` | Battery-drain interval (default `4000`) |
| `--low-battery-test` | Use the simulator at 10 % to fire a low-battery alert |

The value picks what the simulated computer has paired:

| Value | Window |
| --- | --- |
| `1` or `connected` | A headset, connected, and a speaker that is off |
| `disconnected` | Both paired, neither connected: "connect to a device" |
| `no-devices` | No Bose device paired: how to pair one |
| `qc-ultra` | A QC Ultra, connected: its audio modes |
| `qc-headphones-2nd-gen` | QuietComfort Headphones (2nd Gen), connected: four built-in audio modes and seven free slots |
| `speaker` | A SoundLink Color II, connected, and a second one that is on: party mode and the session count |
| `failing` | A headset, connected, that fails every command after 3 s |
| `no-volume` | A headset, connected, that reports no volume: its volume row is there, disabled |

```bash
AUDIOVEK_GUI_SIMULATOR=disconnected cargo run -p audiovek-gui
```

With an unknown value the program does not open the window: it prints
the valid ones and ends with code 2. An empty value counts as not set.

## KDE Plasma integration

* `org.freedesktop.Notifications` via `notify-rust` — every battery
  threshold crossing emits a real `Notify` call captured by
  `dbus-monitor` (verified end-to-end on this host).
* `io.github.airvzxf.audiovek` registered on the D-Bus session
  bus as a `gtk::Application` (verified with `gdbus call … ListNames`).
* `org.kde.StatusNotifierItem-<pid>-1` registered as the KDE
  Plasma tray icon, hand-rolled on `gio::DBus`. The watcher
  picks the icon up after a real `RegisterStatusNotifierItem` call
  captured by
  `dbus-monitor --session interface='org.kde.StatusNotifierWatcher'`.
  The item registers again when the watcher restarts.
* BlueZ (`org.bluez` over the **system** bus) lists the Bose
  devices paired with this computer (`GetManagedObjects`, a
  `Modalias` with vendor `009E`) for the device menu and the
  "My Bose" page. The list is read again when the menu opens,
  every 60 s, after each connection change and on
  `InterfacesAdded` / `InterfacesRemoved`.
* Custom icons compiled into the binary via `glib-build-tools`
  (hicolor + symbolic SVG).
* CSS injected at startup from the GResource bundle, so the desktop
  theme (`Breeze` here) renders the hero card / tiles / sparkline
  without the user having to restart the session.
* `~/.config/audiovek/state.json` is persisted (last address, last
  page and the settings from before the quiet mode) so the window
  comes back to the same device, and the quiet mode can still be
  turned off after a restart.

## Deferred to a follow-up PR

* An active Bluetooth scan must be triggered once after
  `StartDiscovery` is called; today the discovery list
  populates from `GetManagedObjects` at startup, but a
  user-driven "Scan" button requires the GTK button to be
  wired into `BluetoothDiscovery::start_scan()`.

The protocol module `audiovek::protocol::*` is untouched, so the
on-wire fidelity of the wired transport stays byte-for-byte identical
to the original C / Rust port.
