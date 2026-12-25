//! # audiovek-gui
//!
//! GTK4 desktop application that wraps the [`audiovek`]
//! library and adds:
//!
//! * A libadwaita window with the battery, the playback and the
//!   settings of the device in use, and a page with the Bose devices
//!   paired with this computer.
//!
//! * A KDE Plasma / freedesktop StatusNotifierItem tray icon,
//!   wired directly through `gio::DBus` so we don't have to
//!   depend on the `ksni` crate's glib-0.20 pin. The icon is
//!   the SVG shipped in `resources/icons/`, rendered at 22×22
//!   and 44×44 for HiDPI.
//!
//! * BlueZ device discovery, also over `gio::DBus`, that lets
//!   the user pick an address without leaving the app.
//!
//! * Persistent state (last-connected address, last page, the speaker
//!   last joined in party mode, whether the experimental features are
//!   shown, the settings from before the quiet mode) under
//!   `~/.config/audiovek/state.json`.
//!
//! ## Architecture
//!
//! ```text
//!   ┌────────────────────────────────────────────────────────────┐
//!   │                    GTK4 / libadwaita UI                    │
//!   │                                                            │
//!   │          AppModel  ←→  view::build_root  ←→  Widgets     │
//!   │                       (flume::Sender<AppMsg>)              │
//!   └────────────────────────────┬───────────────────────────────┘
//!                                │ async commands
//!                                ▼
//!   ┌────────────────────────────────────────────────────────────┐
//!   │                  DeviceService (trait)                     │
//!   │                                                            │
//!   │   MockService  ←──────────→   RealService (RFCOMM)        │
//!   │   (in-process)              (via audiovek)             │
//!   └────────────────────────────────────────────────────────────┘
//! ```
//!
//! The app always uses the real service, which wires to a
//! `BoseDevice` over RFCOMM. The mock (simulated device) is for
//! tests and screenshots only: set `AUDIOVEK_GUI_SIMULATOR=1`
//! to use it. The tray icon and the
//! Bluetooth discovery both live in `services::tray` and
//! `services::bluetooth`, hand-rolled on top of `gio::DBus`.
//!
//! ## Screen tour
//!
//! A header bar (device menu or back button, light or dark, main
//! menu) and, below it, one of two pages:
//!
//!   * [`Overview`](app::model::Page::Overview), the device in use: a
//!     card with its name, connection and battery, then audio and
//!     playback, voice prompts, auto-off, the sources paired with it,
//!     its details and the versions. Session count, party mode, audio
//!     modes, profiles and quiet mode, and headset controls show only
//!     on the devices that have them; a switch in the main menu also
//!     shows the controls nobody has tested on the device. Without a
//!     connection, it shows the Bose devices to connect to, or how to
//!     pair one.
//!   * [`MyBose`](app::model::Page::MyBose): the Bose devices paired
//!     with this computer, and how to pair a new one.
//!
//! The tray icon has no menu. Its tooltip, and its title in Plasma's
//! list of hidden icons, show the battery percent while a device is
//! connected. While there is none the icon is passive, and it is the
//! panel that hides it (Plasma does by default). A click on it shows
//! the window.

#![deny(rustdoc::broken_intra_doc_links, rustdoc::invalid_html_tags)]

/// Register the GResource bundle compiled by `build.rs` with
/// the running gio process. Idempotent: gio de-duplicates and
/// the second call is a cheap refcount bump. Every entry point
/// that needs to look up icons, CSS, or GMenu XML by resource
/// path must call this *before* the first lookup.
pub fn register_resources() {
    // `gio::resources_register_include!` is just sugar over this
    // pattern, but it expands to `include_bytes!(...)` which only
    // accepts string literals — `concat!(env!("OUT_DIR"), "...")`
    // doesn't work inside it. We hit the C API directly with a
    // `Bytes` that owns the same bytes the build script wrote.
    let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/gresource.gresource"));
    let bytes = gtk::glib::Bytes::from_static(bytes);
    if let Ok(resource) = gtk::gio::Resource::from_data(&bytes) {
        gtk::gio::resources_register(&resource);
    } else {
        tracing::warn!(
            target: "gresource",
            "compiled gresource bundle could not be parsed; \
             icons, CSS, and GMenu will fall back to disk lookups"
        );
    }
}

pub mod app;
pub mod i18n;
pub mod services;
pub mod transport;

pub use services::device::DeviceService;

#[cfg(test)]
mod tests_for_lib_rs {
    use super::*;
    #[test]
    fn register_resources_is_idempotent() {
        // Two calls in a row must succeed — gio internally
        // bumps a refcount and our wrapper just logs on error.
        register_resources();
        register_resources();
    }
}
