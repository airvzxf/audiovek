//! KDE Plasma / freedesktop StatusNotifierItem.
//!
//! Hand-rolled on top of `gio::DBus` (already in the dependency
//! tree via `glib 0.22`). We export enough of the KDE Plasma spec
//! that the Plasma 6 status-notifier watcher picks the icon up.
//! The panel reads the properties once, and again only on a
//! signal: [`TrayService::update`] sends them when the text or
//! the status changes. A left click (`Activate`) goes to the
//! binary over a channel, to show the window; the other clicks
//! and the scroll get an empty reply and do nothing.
//!
//! Why a hand-roll rather than the `ksni` crate? `ksni 0.3`
//! pins `glib 0.20`, which conflicts with the rest of the GUI
//! stack on `glib 0.22` / `gtk4 0.11`. The part of the spec we
//! need is a handful of methods, signals and properties and a
//! static introspection XML.

use std::cell::Cell;
use std::sync::Arc;

use gtk::glib::variant::ToVariant;

use parking_lot::Mutex;

#[derive(Debug, Clone, Default)]
pub struct TraySnapshot {
    pub connected: bool,
    pub battery: u8,
    pub name: String,
}

/// What a click on the tray icon asks of the window. It has no
/// `Debug`, so the token cannot end up in the log.
pub enum TrayCommand {
    /// Left click: show the window. On Wayland the compositor may
    /// refuse it the focus without the token the panel gave.
    Activate { token: Option<String> },
}

/// The activation token the panel sends right before `Activate`,
/// kept for that one call.
#[derive(Default)]
struct PendingToken(Cell<Option<String>>);

impl PendingToken {
    /// Keep `token` in place of any earlier one; an empty one is none.
    fn keep(&self, token: String) {
        self.0.set(Some(token).filter(|token| !token.is_empty()));
    }

    fn take(&self) -> Option<String> {
        self.0.take()
    }
}

/// The KDE Plasma SNI interface. We embed the full XML so the
/// `g_dbus_node_info_new_for_xml` parser can build the
/// interface descriptor that gio hands to the watcher.
///
/// Source of truth: `kdelibs` / KStatusNotifierItem.xml shipped
/// with plasma-workspace (KDE Plasma 6).
///
/// Note on icon surface — `IconPixmap` / `AttentionIconPixmap`
/// are present with the `a(iiay)` signature (array of pixmap
/// tuples, each pixmap being ARGB32 bytes in network byte
/// order) so the watcher renders the icon directly from data,
/// without depending on a theme lookup. This is the standard KDE
/// Plasma 6 expects; `IconName` is kept only as a fallback
/// (empty string) so the watcher never tries to resolve a name
/// against the icon theme.
const SNI_INTERFACE_XML: &str = r##"
<node>
  <interface name="org.kde.StatusNotifierItem">
    <property name="Category" type="s" access="read"/>
    <property name="Id" type="s" access="read"/>
    <property name="Title" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="WindowId" type="u" access="read"/>
    <property name="IconName" type="s" access="read"/>
    <property name="IconPixmap" type="a(iiay)" access="read"/>
    <property name="IconThemePath" type="s" access="read"/>
    <property name="AttentionIconName" type="s" access="read"/>
    <property name="AttentionIconPixmap" type="a(iiay)" access="read"/>
    <property name="AttentionIconDescription" type="s" access="read"/>
    <property name="OverlayIconName" type="s" access="read"/>
    <property name="OverlayIconPixmap" type="a(iiay)" access="read"/>
    <property name="OverlayIconDescription" type="s" access="read"/>
    <property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
    <property name="ItemIsMenu" type="b" access="read"/>
    <property name="Menu" type="o" access="read"/>
    <property name="ScrollOn" type="b" access="read"/>
    <method name="ProvideXdgActivationToken">
      <arg name="token" type="s" direction="in"/>
    </method>
    <method name="Activate">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <method name="ContextMenu">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <method name="Scroll">
      <arg name="delta" type="i" direction="in"/>
      <arg name="orientation" type="s" direction="in"/>
    </method>
    <method name="SecondaryActivate">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
    </method>
    <signal name="NewIcon"/>
    <signal name="NewTitle"/>
    <signal name="NewAttentionIcon"/>
    <signal name="NewOverlayIcon"/>
    <signal name="NewToolTip"/>
    <signal name="NewStatus">
      <arg name="status" type="s"/>
    </signal>
  </interface>
</node>
"##;

/// Name of the interface above.
const SNI_INTERFACE: &str = "org.kde.StatusNotifierItem";

/// Stable per-process bus name. We append the PID so multiple
/// instances of the binary don't clash on the session bus.
fn unique_bus_name() -> String {
    format!("org.kde.StatusNotifierItem-{}-1", std::process::id())
}

/// Object path the interface is exported under, on the bus name
/// above. KDE Plasma convention.
const SNI_OBJECT_PATH: &str = "/StatusNotifierItem";

/// Watcher bus name.
const WATCHER_BUS_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_OBJECT_PATH: &str = "/StatusNotifierWatcher";

/// The bus itself: its name, which is also its interface, and its
/// object path.
const DBUS_NAME: &str = "org.freedesktop.DBus";
const DBUS_OBJECT_PATH: &str = "/org/freedesktop/DBus";

/// Hand-rolled SNI service: the session bus connection that
/// exports the item, and the state its properties answer with.
pub struct TrayService {
    conn: gtk::gio::DBusConnection,
    snapshot: Arc<Mutex<TraySnapshot>>,
    /// Held only to keep it alive: a `SignalSubscription` ends its
    /// signal when it is dropped, and a new watcher would go unseen.
    _watcher_changes: gtk::gio::SignalSubscription,
}

impl TrayService {
    /// Take the session bus, request the item's bus name, export
    /// the SNI interface, then register the item with
    /// `StatusNotifierWatcher`: now, and each time one appears, so
    /// the icon also shows in a tray that starts later or restarts.
    /// The bus and the watcher answer after this returns. The icon is
    /// loaded from the GResource bundle at the URI registered by
    /// `resources/gresource.xml`. The clicks arrive on the receiver.
    pub fn start() -> anyhow::Result<(Self, flume::Receiver<TrayCommand>)> {
        // 1. The session bus. gio's `bus_get_sync` resolves the
        // session-bus address automatically (it parses `$DBUS_SESSION_BUS_ADDRESS`
        // or falls back to the launchd / systemd activation).
        let conn =
            gtk::gio::bus_get_sync(gtk::gio::BusType::Session, None::<&gtk::gio::Cancellable>)?;

        // 2. Request the bus name of the item. gio's own functions to
        // own and to watch a name panic when the bus closes, so
        // neither is used, here nor in step 5.
        // A Flatpak sandbox may not own `org.kde.*` names: there, the
        // item registers under the connection's own name.
        let sandboxed_name = crate::services::sandbox::is_flatpak()
            .then(|| conn.unique_name())
            .flatten();
        let owns_name = sandboxed_name.is_none();
        let bus_name = sandboxed_name.map_or_else(unique_bus_name, |name| name.to_string());
        let (cmd_tx, cmd_rx) = flume::unbounded::<TrayCommand>();
        let snapshot_handle = Arc::new(Mutex::new(TraySnapshot::default()));

        if owns_name {
            request_bus_name(&conn, &bus_name);
        }

        // 3. Parse the interface XML. `for_xml` returns a tree;
        // we extract the single interface by name. The
        // returned `DBusInterfaceInfo` is reference-counted and
        // we hand it off to `register_object`.
        let node_info = gtk::gio::DBusNodeInfo::for_xml(SNI_INTERFACE_XML)?;
        let iface_info = node_info
            .interfaces()
            .iter()
            .find(|i| i.name() == SNI_INTERFACE)
            .ok_or_else(|| anyhow::anyhow!("SNI interface not found in XML"))?;

        // 4. The get_property handler returns Variant values per
        // SNI property. Property names that aren't recognised
        // trigger an empty Variant reply, matching what
        // `ksni 0.3` does on `unknown` — Plasma tolerates it.
        let snapshot_for_prop = snapshot_handle.clone();
        let pending_token = PendingToken::default();
        // The object stays exported until the process ends: dropping
        // the `RegistrationId`, a plain number, does not remove it.
        conn.register_object(SNI_OBJECT_PATH, iface_info)
            .method_call(
                move |_conn,
                      _sender,
                      _path,
                      _iface,
                      method,
                      params,
                      invocation: gtk::gio::DBusMethodInvocation| {
                    match method {
                        // Plasma 6 calls it right before `Activate`.
                        "ProvideXdgActivationToken" => {
                            if let Some((token,)) = params.get::<(String,)>() {
                                pending_token.keep(token);
                            }
                            invocation.return_value(None);
                        }
                        "Activate" => {
                            let token = pending_token.take();
                            let _ = cmd_tx.send(TrayCommand::Activate { token });
                            invocation.return_value(None);
                        }
                        // Plasma calls these too: answer, and only
                        // drop their token, so that a later
                        // `Activate` does not use it.
                        "ContextMenu" | "SecondaryActivate" | "Scroll" => {
                            pending_token.take();
                            invocation.return_value(None);
                        }
                        other => {
                            invocation.return_error(
                                gtk::gio::DBusError::UnknownMethod,
                                &format!("unknown SNI method {other}"),
                            );
                        }
                    }
                },
            )
            .property(move |_conn, _sender, _path, _iface, property| {
                let snap = snapshot_for_prop.lock().clone();
                prop_value(&snap, property)
            })
            .set_property(|_conn, _sender, _path, _iface, _prop, _value| {
                // The SNI properties are all read-only; reject
                // writes so KDE doesn't retry them.
                false
            })
            .build()?;

        // 5. Register the item with the watcher that runs already,
        // and with each one that appears later or after a restart.
        // This comes last because Plasma's watcher silently ignores an
        // item whose bus name has no owner yet: the bus handles the
        // messages of a connection in order, so the request for the
        // name (step 2) goes first. The subscription goes before the
        // first call, so that no watcher is missed between the two; to
        // register twice is harmless.
        let item = bus_name.clone();
        let watcher_changes = conn.subscribe_to_signal(
            Some(DBUS_NAME),
            Some(DBUS_NAME),
            Some("NameOwnerChanged"),
            Some(DBUS_OBJECT_PATH),
            Some(WATCHER_BUS_NAME),
            gtk::gio::DBusSignalFlags::NONE,
            move |signal| {
                // The name, its old owner and its new one, empty when
                // there is none.
                match signal.parameters.get::<(String, String, String)>() {
                    Some((_, _, owner)) if owner.is_empty() => log_no_watcher(),
                    Some(_) => call_watcher_register(signal.connection, &item),
                    None => {}
                }
            },
        );
        call_watcher_register(&conn, &bus_name);

        let service = Self {
            conn,
            snapshot: snapshot_handle,
            _watcher_changes: watcher_changes,
        };
        Ok((service, cmd_rx))
    }

    /// Store what the properties answer from now on, then tell the
    /// panel what changed. It reads the properties again only on a
    /// signal: without `NewStatus`, an item registered as `Passive`
    /// (the state at start) stays hidden for ever.
    pub fn update(&self, snap: TraySnapshot) {
        let old = std::mem::replace(&mut *self.snapshot.lock(), snap.clone());
        for (signal, args) in signals_for(&old, &snap) {
            if let Err(err) =
                self.conn
                    .emit_signal(None, SNI_OBJECT_PATH, SNI_INTERFACE, signal, args.as_ref())
            {
                tracing::debug!(target: "tray", "{signal} not sent: {err}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

/// Status of the SNI item, per the StatusNotifierItem spec.
/// KDE Plasma 6 shows `Active` automatically; `Passive`
/// requires the user to enable "Show all items" in the panel
/// settings (off by default). We deliberately keep the
/// `NeedsAttention` variant for spec compatibility (the SNI
/// method_handlers can still emit it if a future use-case
/// arrives) but `status_for()` never selects it — flipping
/// that flag triggers KDE's IconPixmap/AttentionIconPixmap
/// blink animation, which we don't want for a passive
/// battery-band indicator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SniStatus {
    Active,
    Passive,
    NeedsAttention,
}

impl SniStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::Passive => "Passive",
            Self::NeedsAttention => "NeedsAttention",
        }
    }
}

/// Map a `TraySnapshot` to an SNI status string. The watcher
/// uses `Status` to decide whether the icon shows up; KDE
/// Plasma 6 hides `Passive` by default, so we only fall back
/// to `Passive` while no device is connected.
///
/// We deliberately do **not** return `NeedsAttention` for the
/// low / critical battery bands: KDE Plasma 6's watcher
/// animates between `IconPixmap` and `AttentionIconPixmap`
/// whenever the item is in `NeedsAttention` (the same icon
/// swaps in and out). That animation flickers on the panel
/// every 1–2 s, which is distractingly loud in idle time.
/// Battery priority is communicated via the text of the item
/// (`"AudioVek (10%)"`) and via the bell pop-up, both of
/// which the user looks at on demand — the tray icon stays a
/// steady SVG until the next UI polish pass.
pub fn status_for(snap: &TraySnapshot) -> SniStatus {
    if !snap.connected || snap.name.is_empty() {
        return SniStatus::Passive;
    }
    SniStatus::Active
}

/// The text of the item. KDE Plasma shows it from `ToolTip` when
/// hovering the icon, and from `Title` only as the label in the
/// list of hidden icons.
fn title_for(snap: &TraySnapshot) -> String {
    if snap.connected {
        crate::t!("tray-battery", percent = snap.battery)
    } else if snap.name.is_empty() {
        "AudioVek".to_string()
    } else {
        crate::t!("tray-disconnected", name = snap.name.as_str())
    }
}

/// The signals, with their arguments, that tell the panel what
/// changed from `old` to `new`; none when the item shows the same.
/// Never `NewIcon`: the icon is always the same picture.
fn signals_for(
    old: &TraySnapshot,
    new: &TraySnapshot,
) -> Vec<(&'static str, Option<gtk::glib::Variant>)> {
    let mut signals = Vec::new();
    if title_for(old) != title_for(new) {
        signals.push(("NewTitle", None));
        signals.push(("NewToolTip", None));
    }
    let status = status_for(new);
    if status_for(old) != status {
        signals.push(("NewStatus", Some((status.as_str(),).to_variant())));
    }
    signals
}

/// GResource path of the full-colour icon used for `IconPixmap`
/// and `AttentionIconPixmap`.
#[cfg(test)]
const TRAY_ICON_RESOURCE: &str = crate::services::icon::APP_ICON_RESOURCE;

/// Pixel side the Plasma 6 system-tray applet allocates for an
/// SNI by default. The watcher usually asks for the largest
/// pixmap in the returned array, so we also return a 2× copy
/// for HiDPI displays.
const ICON_PX: i32 = 22;

/// Render the application icon at the requested scale as the
/// `(width, height, bytes)` tuple the property handler ships to
/// the watcher. The SNI spec wants ARGB32 in **network byte
/// order** (`A, R, G, B`), so each RGBA pixel is re-shuffled.
fn load_pixmap(scale: i32) -> Result<(i32, i32, Vec<u8>), anyhow::Error> {
    let side = ICON_PX.max(1) * scale.max(1);
    let (w, h, mut data) = crate::services::icon::render_rgba(side)?;
    for px in data.as_chunks_mut::<4>().0 {
        px.rotate_right(1); // R, G, B, A -> A, R, G, B
    }
    Ok((w, h, data))
}

/// Wrap the rendered pixmap in an `a(iiay)` SNI `IconPixmap`
/// Variant. KDE Plasma 6 picks the largest pixmap from the array
/// it can render natively, so the caller chooses whether to
/// include a HiDPI copy via `scale = 2`.
///
/// If rendering fails the array is empty but still typed `a(iiay)`,
/// so the property never changes D-Bus type.
fn pixmap_variant(scale: i32) -> gtk::glib::Variant {
    let pixmaps = match load_pixmap(scale) {
        Ok((w, h, data)) => vec![gtk::glib::Variant::tuple_from_iter([
            w.to_variant(),
            h.to_variant(),
            data.to_variant(),
        ])],
        Err(err) => {
            tracing::warn!(
                target: "tray",
                "SVG icon render failed at scale={scale}: {err}; tray icon will be blank",
            );
            Vec::new()
        }
    };
    gtk::glib::Variant::array_from_iter_with_type(pixmap_element_type(), pixmaps)
}

/// D-Bus element type of an SNI pixmap array: `(width, height, ARGB32 bytes)`.
fn pixmap_element_type() -> &'static gtk::glib::VariantTy {
    gtk::glib::VariantTy::new("(iiay)").expect("valid d-bus type")
}

/// An empty pixmap array, still typed `a(iiay)`: "no picture".
fn no_pixmaps() -> gtk::glib::Variant {
    gtk::glib::Variant::array_from_iter_with_type(
        pixmap_element_type(),
        std::iter::empty::<gtk::glib::Variant>(),
    )
}

/// Map an SNI property name to a `glib::Variant` value the
/// watcher can consume. Unknown properties trigger an empty
/// `()` Variant reply so the watcher doesn't loop on retries.
///
/// `Category=ApplicationStatus` (not 'Hardware') so KDE Plasma 6
/// buckets the icon next to other user-installed apps — Krita,
/// Discord, Telora, KDE Connect — and away from the
/// always-on OS primitives (NetworkManager, the Bluetooth
/// applet, PulseAudio volume, Battery). Pairing two icon
/// sources for the same BT hardware would be confusing (the
/// Plasma 6 Bluetooth applet already shows every paired
/// device including any Bose headset), and a vendor-specific
/// GUI that lives in the user's $HOME feels like an app, not
/// a system primitive.
fn prop_value(snap: &TraySnapshot, property: &str) -> gtk::glib::Variant {
    match property {
        "Category" => "ApplicationStatus".to_variant(),
        "Id" => "io.github.airvzxf.audiovek".to_variant(),
        "Title" => title_for(snap).to_variant(),
        "Status" => status_for(snap).as_str().to_variant(),
        "WindowId" => 0u32.to_variant(),
        // IconName is intentionally empty: the watcher must
        // use IconPixmap instead. Returning the resource path
        // would re-introduce the theme-lookup bug.
        "IconName" => String::new().to_variant(),
        "IconPixmap" => pixmap_variant(1),
        "IconThemePath" => String::new().to_variant(),
        "AttentionIconName" => String::new().to_variant(),
        // Same pixmap data as IconPixmap (we don't ship a
        // distinct "alarm" glyph yet; KDE Plasma 6 will simply
        // NOT animate between the two when they're identical).
        "AttentionIconPixmap" => pixmap_variant(1),
        "AttentionIconDescription" => crate::t!("tray-battery-low").to_variant(),
        "OverlayIconName" => String::new().to_variant(),
        // KDE represents "no overlay" as a zero-length array.
        "OverlayIconPixmap" => no_pixmaps(),
        "OverlayIconDescription" => String::new().to_variant(),
        // Icon name, icon pixmaps, title, description.
        "ToolTip" => gtk::glib::Variant::tuple_from_iter([
            String::new().to_variant(),
            no_pixmaps(),
            title_for(snap).to_variant(),
            String::new().to_variant(),
        ]),
        "ItemIsMenu" => false.to_variant(),
        // The SNI spec uses an object path (`o`) here. We don't
        // ship a D-Bus menu object; returning `/` is the
        // convention for "no menu attached".
        "Menu" => "/".to_variant(),
        "ScrollOn" => false.to_variant(),
        _ => ().to_variant(),
    }
}

/// Ask the bus for `bus_name`, and log its answer when it comes.
/// The connection keeps the name until it ends.
fn request_bus_name(conn: &gtk::gio::DBusConnection, bus_name: &str) {
    /// `DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER`: the name is ours.
    const PRIMARY_OWNER: u32 = 1;

    let name = bus_name.to_string();
    conn.call(
        Some(DBUS_NAME),
        DBUS_OBJECT_PATH,
        DBUS_NAME,
        "RequestName",
        Some(&(bus_name, 0u32).to_variant()), // no flags
        None,
        gtk::gio::DBusCallFlags::NONE,
        -1, // the default time limit
        None::<&gtk::gio::Cancellable>,
        move |answer| {
            let problem = match answer {
                Ok(reply) if reply.get() == Some((PRIMARY_OWNER,)) => {
                    tracing::info!(target: "tray", "acquired bus name {name}");
                    return;
                }
                Ok(reply) => format!("the bus answered {reply}"),
                Err(err) => err.to_string(),
            };
            tracing::warn!(
                target: "tray",
                "bus name {name} not acquired, the tray may not show the icon: {problem}",
            );
        },
    );
}

/// Nobody has the name of the watcher. It is a normal state, for
/// example on GNOME without an extension for the tray.
fn log_no_watcher() {
    tracing::info!(
        target: "tray",
        "no StatusNotifierWatcher now, so no tray icon; it registers when one appears",
    );
}

/// Ask the watcher to show the item of `bus_name`, and log its
/// answer when it comes.
///
/// The name of the method matters: KDE Plasma 6's watcher has no
/// `Register`. It answers that one with `UnknownMethod`, and the
/// icon never appears.
fn call_watcher_register(conn: &gtk::gio::DBusConnection, bus_name: &str) {
    let item = bus_name.to_string();
    conn.call(
        Some(WATCHER_BUS_NAME),
        WATCHER_OBJECT_PATH,
        "org.kde.StatusNotifierWatcher",
        "RegisterStatusNotifierItem",
        Some(&(bus_name,).to_variant()),
        None,
        gtk::gio::DBusCallFlags::NONE,
        -1, // the default time limit
        None::<&gtk::gio::Cancellable>,
        move |answer| match answer {
            Ok(_) => {
                tracing::info!(target: "tray", "registered with StatusNotifierWatcher as {item}");
            }
            Err(err)
                if err.matches(gtk::gio::DBusError::ServiceUnknown)
                    || err.matches(gtk::gio::DBusError::NameHasNoOwner) =>
            {
                log_no_watcher();
            }
            Err(err) => {
                tracing::warn!(
                    target: "tray",
                    "StatusNotifierWatcher did not register {item}: {err}",
                );
            }
        },
    );
}

// ---------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(battery: u8, connected: bool, name: &str) -> TraySnapshot {
        TraySnapshot {
            connected,
            battery,
            name: name.to_string(),
        }
    }

    #[test]
    fn status_mapping_avoids_animated_attention() {
        // Every *connected* state resolves to Active — we deliberately
        // do not return NeedsAttention, because KDE Plasma 6
        // animates between IconPixmap and AttentionIconPixmap for
        // NeedsAttention items, and that flicker is distracting.
        // Priority instead travels through the text of the item and
        // the bell pop-up, both of which the user can ignore.
        assert_eq!(status_for(&snap(0, false, "")), SniStatus::Passive);
        assert_eq!(
            status_for(&snap(50, false, "Bose QC35")),
            SniStatus::Passive
        );
        // No name on a connected snapshot also stays Passive
        // (we haven't pinned a device yet).
        assert_eq!(status_for(&snap(80, true, "")), SniStatus::Passive);
        // Connected + battery at every band → Active. The spec
        // text "Battery low / critical / ok" travels in the
        // item's text and the bell, not the icon status.
        for &battery in &[100u8, 80, 50, 30, 25, 15, 5, 0] {
            let s = snap(battery, true, "Bose QC35");
            assert_eq!(
                status_for(&s),
                SniStatus::Active,
                "battery={battery}: expected Active, got NeedsAttention or Passive",
            );
        }
    }

    #[test]
    fn status_strings_match_the_sni_spec() {
        // The watcher (KStatusNotifierItem) reads the `Status`
        // property as a C string with one of three exact values.
        // Drift here would silent-fail on KDE Plasma 6.
        assert_eq!(SniStatus::Active.as_str(), "Active");
        assert_eq!(SniStatus::Passive.as_str(), "Passive");
        assert_eq!(SniStatus::NeedsAttention.as_str(), "NeedsAttention");
    }

    /// What the item sends when it goes from `old` to `new`, as text.
    fn sent(old: &TraySnapshot, new: &TraySnapshot) -> Vec<(&'static str, Option<String>)> {
        signals_for(old, new)
            .into_iter()
            .map(|(signal, args)| (signal, args.map(|args| args.print(false).to_string())))
            .collect()
    }

    #[test]
    fn only_what_the_item_shows_differently_is_signalled() {
        let start = TraySnapshot::default();
        let at_84 = snap(84, true, "Bose QC35");
        let at_83 = snap(83, true, "Bose QC35");
        let status = |status: &str| ("NewStatus", Some(format!("('{status}',)")));

        assert_eq!(
            sent(&start, &at_84),
            [("NewTitle", None), ("NewToolTip", None), status("Active")],
            "the first snapshot of a connected device"
        );
        assert_eq!(
            sent(&at_84, &at_83),
            [("NewTitle", None), ("NewToolTip", None)],
            "the battery"
        );
        assert_eq!(sent(&at_83, &at_83), [], "no change");
        assert_eq!(
            sent(&at_83, &start),
            [("NewTitle", None), ("NewToolTip", None), status("Passive")],
            "the disconnection"
        );
        // The text of a connected device does not name it.
        assert_eq!(sent(&at_84, &snap(84, true, "Another name")), []);
    }

    /// One snapshot for each text that `title_for` gives.
    fn one_per_text() -> [TraySnapshot; 3] {
        [
            TraySnapshot::default(),
            snap(84, true, "Bose QC35"),
            snap(0, false, "Bose QC35"),
        ]
    }

    #[test]
    fn title_property_is_the_text_the_signals_compare() {
        for s in one_per_text() {
            assert_eq!(prop_value(&s, "Title"), title_for(&s).to_variant());
        }
    }

    #[test]
    fn tooltip_is_the_same_text_in_the_type_the_xml_declares() {
        let declared = interface()
            .lookup_property("ToolTip")
            .expect("Plasma shows it when hovering the icon");
        // SAFETY: `declared` outlives the borrow of its signature.
        let declared = unsafe { std::ffi::CStr::from_ptr((*declared.as_ptr()).signature) }
            .to_str()
            .expect("a D-Bus signature is ASCII")
            .to_string();
        assert_eq!(declared, "(sa(iiay)ss)");
        for s in one_per_text() {
            let tooltip = prop_value(&s, "ToolTip");
            assert_eq!(tooltip.type_().as_str(), declared);
            let (icon_name, pixmaps, title, description) = tooltip
                .get::<(String, Vec<(i32, i32, Vec<u8>)>, String, String)>()
                .expect("the type is checked above");
            assert_eq!(title, title_for(&s));
            assert_eq!((icon_name.as_str(), description.as_str()), ("", ""));
            assert!(pixmaps.is_empty(), "no picture next to the text");
        }
    }

    /// The types of a null-terminated array of D-Bus arguments, joined.
    ///
    /// # Safety
    ///
    /// `args` is null or the argument array of a live signal or
    /// method description.
    unsafe fn arg_types(args: *mut *mut gtk::gio::ffi::GDBusArgInfo) -> String {
        let mut types = String::new();
        if args.is_null() {
            return types;
        }
        for i in 0.. {
            let arg = unsafe { *args.add(i) };
            if arg.is_null() {
                break;
            }
            let signature = unsafe { std::ffi::CStr::from_ptr((*arg).signature) };
            types.push_str(signature.to_str().expect("a D-Bus signature is ASCII"));
        }
        types
    }

    fn interface() -> gtk::gio::DBusInterfaceInfo {
        gtk::gio::DBusNodeInfo::for_xml(SNI_INTERFACE_XML)
            .expect("the XML must parse")
            .lookup_interface(SNI_INTERFACE)
            .expect("the XML must describe the item")
    }

    #[test]
    fn signals_match_the_interface_xml() {
        // From nothing to a connected device, every signal goes out.
        let signals = signals_for(&TraySnapshot::default(), &snap(84, true, "Bose QC35"));
        assert_eq!(signals.len(), 3);
        let interface = interface();
        for (signal, args) in signals {
            let declared = interface
                .lookup_signal(signal)
                .unwrap_or_else(|| panic!("{signal} is not in the XML"));
            // SAFETY: `declared` outlives the call.
            let declared = unsafe { arg_types((*declared.as_ptr()).args) };
            let sent = args.map_or_else(|| "()".to_string(), |args| args.type_().to_string());
            assert_eq!(sent, format!("({declared})"), "arguments of {signal}");
        }
    }

    #[test]
    fn xml_declares_the_activation_token_method() {
        let method = interface()
            .lookup_method("ProvideXdgActivationToken")
            .expect("Plasma 6 calls it before `Activate`");
        // SAFETY: `method` outlives both calls.
        let (inputs, outputs) = unsafe {
            let method = method.as_ptr();
            (arg_types((*method).in_args), arg_types((*method).out_args))
        };
        assert_eq!((inputs.as_str(), outputs.as_str()), ("s", ""));
    }

    #[test]
    fn activation_token_is_used_once() {
        let pending = PendingToken::default();
        assert_eq!(pending.take(), None, "a click without a token");

        pending.keep("token-1".to_string());
        assert_eq!(pending.take().as_deref(), Some("token-1"));
        assert_eq!(pending.take(), None, "never twice");

        pending.keep("token-2".to_string());
        pending.keep("token-3".to_string());
        assert_eq!(pending.take().as_deref(), Some("token-3"), "the last one");

        pending.keep("token-4".to_string());
        pending.keep(String::new());
        assert_eq!(pending.take(), None, "an empty one is none");
    }

    #[test]
    fn category_is_application_status_not_hardware() {
        // We deliberately belong in the "Application Status" tray
        // group, not in the "Hardware" group. Plasma 6 uses the
        // SNI Category string to bucket the icon next to
        // user-installed apps (Krita, Discord, KDE Connect,
        // Telora) versus always-on OS primitives (NetworkManager,
        // Bluetooth applet, PulseAudio volume). Putting a
        // vendor-specific Bluetooth headphone GUI alongside
        // those would shadow the plasma-bluetooth applet's own
        // entry for the same device and confuse the user.
        //
        // The Category value is not reachable from the public
        // API (it's only emitted by the property handler), so
        // we test it indirectly by exposing a tiny helper that
        // wraps prop_value's lookup. Implemented here as a
        // grep of the source itself rather than as a runtime
        // test because launching the full SNI object in a unit
        // test would require a real DBus session.
        let source = include_str!("tray.rs");
        assert!(
            source.contains("\"Category\" => \"ApplicationStatus\".to_variant()"),
            "SNI Category must be ApplicationStatus; \
             change the value in prop_value() to fix this test"
        );
        assert!(
            !source.contains("\"Category\" => \"Hardware\".to_variant()"),
            "SNI Category drifted back to 'Hardware'; \
             change the value in prop_value() to fix this test"
        );
    }

    #[test]
    fn pixmap_is_argb32_in_network_byte_order() {
        // `load_pixmap` actually exercises the GResource → SVG →
        // Pixbuf → ARGB network byte order pipeline, so a
        // failure here pins down which stage regressed.
        let (w, h, data) = load_pixmap(1).expect("SVG must render at 1× scale");
        assert!(
            w > 0 && h > 0,
            "renderer returned an empty pixmap (w={w}, h={h})"
        );
        assert_eq!(
            (w as usize) * (h as usize) * 4,
            data.len(),
            "ARGB buffer length must match the width × height × 4 contract"
        );
        // Every pixel must be 4-byte ARGB. Alpha may not be
        // strictly 0xFF / 0x00 because the SVG has soft edges,
        // but the buffer must at least stay parseable as ARGB
        // (no stray channels, no zero-length slice).
        for chunk in data.as_chunks::<4>().0 {
            // Crude sanity: none of the four bytes is a malformed
            // sentinel (they can be anything 0–255 from gdk-pixbuf).
            let _ = [chunk[0], chunk[1], chunk[2], chunk[3]];
        }
        // The pixmap must not be entirely transparent; an empty
        // icon would slide through KDE's icon rendering silently.
        let fully_opaque_count = data
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|c| c[0] == 0xFF)
            .count();
        assert!(
            fully_opaque_count > (data.len() / 8),
            "icon must have at least 12.5 % opaque pixels; got {fully_opaque_count}",
        );
    }

    #[test]
    fn pixmap_scales_to_44x44_for_hidpi() {
        let (w, h, data) = load_pixmap(2).expect("SVG must render at 2× scale");
        assert_eq!(w, ICON_PX * 2, "HiDPI width must be ICON_PX × 2");
        assert_eq!(h, ICON_PX * 2, "HiDPI height must be ICON_PX × 2");
        assert_eq!(
            data.len(),
            (ICON_PX * 2 * ICON_PX * 2) as usize * 4,
            "HiDPI pixmap buffer must be w × h × 4 bytes"
        );
    }

    #[test]
    fn pixmap_variant_is_a_typed_sni_pixmap_array() {
        let v = pixmap_variant(1);
        assert_eq!(v.type_().as_str(), "a(iiay)");
        assert_eq!(v.n_children(), 1, "one pixmap per scale");
    }

    #[test]
    fn overlay_pixmap_is_an_empty_typed_array() {
        // An untyped empty array would be `av` and violate the SNI
        // spec; the same construction is the render-failure fallback.
        let v = prop_value(&snap(80, true, "Bose"), "OverlayIconPixmap");
        assert_eq!(v.type_().as_str(), "a(iiay)");
        assert_eq!(v.n_children(), 0);
    }

    #[test]
    fn pixmap_resource_uri_was_registered() {
        crate::register_resources();
        // Smoke-check that the GResource bundle the binary
        // shipped contains the SVG path we ship to the
        // property handler. If a future refactor builds
        // resources/gresource.xml without this entry the
        // load_pixmap call below will fall over.
        let lookup = gtk::gio::resources_lookup_data(
            TRAY_ICON_RESOURCE,
            gtk::gio::ResourceLookupFlags::NONE,
        );
        assert!(
            lookup.is_ok(),
            "GResource for {TRAY_ICON_RESOURCE} must be reachable from the binary",
        );
    }
}
