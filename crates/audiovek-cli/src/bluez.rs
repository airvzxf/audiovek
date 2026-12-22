//! Read a device's audio state from BlueZ over the D-Bus system bus.
//!
//! One `GetManagedObjects` call on `org.bluez`: the `org.bluez.Device1`
//! object whose `Address` matches, and the `org.bluez.MediaTransport1`
//! objects whose `Device` is that object. See
//! [`audiovek::AudioState`].

use std::collections::HashMap;

use anyhow::{Context, Result};
use audiovek::session_count::{is_soundlink_color_ii, OpenChannels};
use audiovek::AudioState;
use zbus::{OwnedObjectPath, OwnedVariant};

/// True: this system has BlueZ to ask (see `no_bluez.rs` for the
/// others).
pub const AVAILABLE: bool = true;

type Properties = HashMap<String, OwnedVariant>;
type ManagedObjects = HashMap<OwnedObjectPath, HashMap<String, Properties>>;

/// Ask BlueZ for the audio state of the device at `address`
/// (`AA:BB:CC:DD:EE:FF`, any case). Does not touch the device.
pub fn audio_state(address: &str) -> Result<AudioState> {
    Ok(classify(&managed_objects()?, address))
}

/// Address of this computer's Bluetooth adapter (the first
/// `org.bluez.Adapter1` that BlueZ lists).
pub fn adapter_address() -> Result<String> {
    let mut adapters: Vec<_> = managed_objects()?
        .iter()
        .filter_map(|(path, ifaces)| {
            let props = ifaces.get("org.bluez.Adapter1")?;
            Some((path.to_string(), string(props.get("Address")?)?))
        })
        .collect();
    adapters.sort();
    adapters
        .into_iter()
        .next()
        .map(|(_, address)| address)
        .context("BlueZ lists no Bluetooth adapter")
}

/// The channels that take a place on the SoundLink Color II at
/// `address`, or `None` when BlueZ does not list it as one (by its
/// `Modalias`). Does not touch the device.
///
/// The remote control channel is `org.bluez.MediaControl1.Connected`,
/// music is an `active` media transport. BlueZ does not show the
/// phonebook channel, which the speaker opens once its hands-free link
/// is up when this computer offers PBAP: it is counted while the
/// device is connected and `obexd`, which offers PBAP, runs, or when
/// the session bus cannot tell (more places taken means fewer sessions
/// left, the safe side).
pub fn soundlink_color_ii_channels(address: &str) -> Result<Option<OpenChannels>> {
    let objects = managed_objects()?;
    let Some((path, ifaces)) = device(&objects, address) else {
        return Ok(None);
    };
    let props = &ifaces["org.bluez.Device1"];
    if !props
        .get("Modalias")
        .and_then(string)
        .is_some_and(|m| is_soundlink_color_ii(&m))
    {
        return Ok(None);
    }
    let connected = props.get("Connected").and_then(boolean).unwrap_or(false);
    let remote_control = ifaces
        .get("org.bluez.MediaControl1")
        .and_then(|p| p.get("Connected"))
        .and_then(boolean)
        .unwrap_or(false);
    let music = transport_states(&objects, path).any(|state| state == "active");
    Ok(Some(OpenChannels {
        phonebook: connected && obexd_runs(),
        remote_control,
        music,
    }))
}

/// True when BlueZ reports the device at `address` connected to this
/// computer.
pub fn is_connected(address: &str) -> Result<bool> {
    let objects = managed_objects()?;
    Ok(device(&objects, address).is_some_and(|(_, ifaces)| {
        ifaces["org.bluez.Device1"]
            .get("Connected")
            .and_then(boolean)
            .unwrap_or(false)
    }))
}

/// True when `obexd` owns its name on the session bus, or when the
/// session bus cannot be asked (over SSH, for example).
fn obexd_runs() -> bool {
    zbus::block_on(async {
        let conn = zbus::Connection::session().await.ok()?;
        let reply = conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "NameHasOwner",
                &("org.bluez.obex",),
            )
            .await
            .ok()?;
        reply.body().deserialize::<bool>().ok()
    })
    .unwrap_or(true)
}

/// The object path and interfaces of the `org.bluez.Device1` whose
/// `Address` is `address` (any case).
fn device<'a>(
    objects: &'a ManagedObjects,
    address: &str,
) -> Option<(&'a OwnedObjectPath, &'a HashMap<String, Properties>)> {
    objects.iter().find(|(_, ifaces)| {
        ifaces
            .get("org.bluez.Device1")
            .and_then(|props| string(props.get("Address")?))
            .is_some_and(|addr| addr.eq_ignore_ascii_case(address))
    })
}

/// The `State` of every `org.bluez.MediaTransport1` of the device at
/// `device_path`.
fn transport_states<'a>(
    objects: &'a ManagedObjects,
    device_path: &'a OwnedObjectPath,
) -> impl Iterator<Item = String> + 'a {
    objects
        .values()
        .filter_map(|ifaces| ifaces.get("org.bluez.MediaTransport1"))
        .filter(move |props| {
            props
                .get("Device")
                .and_then(|v| OwnedObjectPath::try_from(v.try_clone().ok()?).ok())
                .is_some_and(|p| &p == device_path)
        })
        .map(|props| {
            props
                .get("State")
                .and_then(string)
                .unwrap_or_else(|| "idle".to_string())
        })
}

/// One `GetManagedObjects` call on `org.bluez` over the system bus.
fn managed_objects() -> Result<ManagedObjects> {
    zbus::block_on(async {
        let conn = zbus::Connection::system()
            .await
            .context("cannot reach the D-Bus system bus")?;
        let reply = conn
            .call_method(
                Some("org.bluez"),
                "/",
                Some("org.freedesktop.DBus.ObjectManager"),
                "GetManagedObjects",
                &(),
            )
            .await
            .context("cannot query BlueZ (is bluetoothd running?)")?;
        reply
            .body()
            .deserialize()
            .context("unexpected GetManagedObjects reply")
    })
}

fn classify(objects: &ManagedObjects, address: &str) -> AudioState {
    let Some((device_path, ifaces)) = device(objects, address) else {
        return AudioState::classify::<&str>(None, &[]);
    };
    let connected = ifaces["org.bluez.Device1"]
        .get("Connected")
        .and_then(boolean)
        .unwrap_or(false);
    let transports: Vec<String> = transport_states(objects, device_path).collect();
    AudioState::classify(Some(connected), &transports)
}

fn string(value: &OwnedVariant) -> Option<String> {
    String::try_from(value.try_clone().ok()?).ok()
}

fn boolean(value: &OwnedVariant) -> Option<bool> {
    bool::try_from(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::Variant;

    const ADDRESS: &str = "AA:BB:CC:DD:EE:FF";
    const DEVICE: &str = "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF";
    const OTHER_ADDRESS: &str = "11:22:33:44:55:66";
    const OTHER_DEVICE: &str = "/org/bluez/hci0/dev_11_22_33_44_55_66";

    fn path(path: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(path).unwrap()
    }

    fn value<'a>(value: impl Into<Variant<'a>>) -> OwnedVariant {
        OwnedVariant::try_from(value.into()).unwrap()
    }

    /// An object of the `GetManagedObjects` reply with one interface.
    fn object<const N: usize>(
        at: &str,
        interface: &str,
        properties: [(&str, OwnedVariant); N],
    ) -> (OwnedObjectPath, HashMap<String, Properties>) {
        let properties = properties
            .into_iter()
            .map(|(name, value)| (name.to_string(), value))
            .collect();
        (
            path(at),
            HashMap::from([(interface.to_string(), properties)]),
        )
    }

    fn device_object(
        at: &str,
        address: &str,
        connected: bool,
    ) -> (OwnedObjectPath, HashMap<String, Properties>) {
        object(
            at,
            "org.bluez.Device1",
            [("Address", value(address)), ("Connected", value(connected))],
        )
    }

    /// Transport number `n` of the device at `device`.
    fn transport(
        device: &str,
        n: u32,
        state: &str,
    ) -> (OwnedObjectPath, HashMap<String, Properties>) {
        object(
            &format!("{device}/sep1/fd{n}"),
            "org.bluez.MediaTransport1",
            [("Device", value(path(device))), ("State", value(state))],
        )
    }

    /// The states of the transports of [`DEVICE`], sorted: the reply is
    /// a map, with no order.
    fn states(objects: &ManagedObjects) -> Vec<String> {
        let device = path(DEVICE);
        let mut states: Vec<_> = transport_states(objects, &device).collect();
        states.sort();
        states
    }

    #[test]
    fn a_device_is_found_by_its_address_in_any_case() {
        let objects = ManagedObjects::from([
            device_object(OTHER_DEVICE, OTHER_ADDRESS, true),
            device_object(DEVICE, ADDRESS, true),
        ]);
        for address in [ADDRESS, "aa:bb:cc:dd:ee:ff", "Aa:bB:cc:DD:ee:fF"] {
            let (found, ifaces) = device(&objects, address).unwrap();
            assert_eq!(found, &path(DEVICE), "{address}");
            assert!(ifaces.contains_key("org.bluez.Device1"), "{address}");
        }
        assert!(device(&objects, "AA:BB:CC:DD:EE:00").is_none());
        assert!(device(&objects, "").is_none());
        assert!(device(&ManagedObjects::new(), ADDRESS).is_none());
    }

    #[test]
    fn only_a_device_with_a_readable_address_is_a_device() {
        let objects = ManagedObjects::from([
            // The adapter has an `Address` too.
            object(
                "/org/bluez/hci0",
                "org.bluez.Adapter1",
                [("Address", value(ADDRESS))],
            ),
            object(OTHER_DEVICE, "org.bluez.Device1", []),
            object(DEVICE, "org.bluez.Device1", [("Address", value(7_u32))]),
        ]);
        assert!(device(&objects, ADDRESS).is_none());
    }

    #[test]
    fn the_transport_states_are_those_of_the_device() {
        let objects = ManagedObjects::from([
            device_object(DEVICE, ADDRESS, true),
            device_object(OTHER_DEVICE, OTHER_ADDRESS, true),
            transport(DEVICE, 0, "idle"),
            transport(DEVICE, 1, "active"),
            transport(OTHER_DEVICE, 2, "pending"),
            // A media player names its device too, but is no transport.
            object(
                &format!("{DEVICE}/player0"),
                "org.bluez.MediaPlayer1",
                [("Device", value(path(DEVICE)))],
            ),
        ]);
        assert_eq!(states(&objects), ["active", "idle"]);
    }

    #[test]
    fn a_transport_without_a_readable_state_is_idle() {
        let objects = ManagedObjects::from([
            object(
                "/org/bluez/hci0/fd0",
                "org.bluez.MediaTransport1",
                [("Device", value(path(DEVICE)))],
            ),
            object(
                "/org/bluez/hci0/fd1",
                "org.bluez.MediaTransport1",
                [("Device", value(path(DEVICE))), ("State", value(true))],
            ),
        ]);
        assert_eq!(states(&objects), ["idle", "idle"]);
    }

    #[test]
    fn a_transport_without_a_readable_device_belongs_to_none() {
        let objects = ManagedObjects::from([
            object(
                "/org/bluez/hci0/fd0",
                "org.bluez.MediaTransport1",
                [("State", value("active"))],
            ),
            object(
                "/org/bluez/hci0/fd1",
                "org.bluez.MediaTransport1",
                [("Device", value(true)), ("State", value("active"))],
            ),
            // The right path, but as a string.
            object(
                "/org/bluez/hci0/fd2",
                "org.bluez.MediaTransport1",
                [("Device", value(DEVICE)), ("State", value("active"))],
            ),
        ]);
        assert!(states(&objects).is_empty());
    }

    #[test]
    fn a_device_bluez_does_not_list_is_unknown() {
        let objects = ManagedObjects::from([
            device_object(OTHER_DEVICE, OTHER_ADDRESS, true),
            transport(OTHER_DEVICE, 0, "active"),
        ]);
        assert_eq!(classify(&objects, ADDRESS), AudioState::Unknown);
    }

    #[test]
    fn a_device_not_connected_is_disconnected() {
        let objects = ManagedObjects::from([
            device_object(DEVICE, ADDRESS, false),
            // One BlueZ has not removed yet.
            transport(DEVICE, 0, "active"),
        ]);
        assert_eq!(classify(&objects, ADDRESS), AudioState::Disconnected);

        // No `Connected`, and one that is not a boolean.
        let address = || ("Address", value(ADDRESS));
        let objects = ManagedObjects::from([object(DEVICE, "org.bluez.Device1", [address()])]);
        assert_eq!(classify(&objects, ADDRESS), AudioState::Disconnected);
        let objects = ManagedObjects::from([object(
            DEVICE,
            "org.bluez.Device1",
            [address(), ("Connected", value("yes"))],
        )]);
        assert_eq!(classify(&objects, ADDRESS), AudioState::Disconnected);
    }

    #[test]
    fn a_connected_device_is_classified_by_its_own_transports() {
        let classified = |states: &[&str]| {
            let mut objects = ManagedObjects::from([
                device_object(DEVICE, ADDRESS, true),
                // Another device's music changes nothing.
                device_object(OTHER_DEVICE, OTHER_ADDRESS, true),
                transport(OTHER_DEVICE, 9, "active"),
            ]);
            objects.extend(
                (0..)
                    .zip(states)
                    .map(|(n, state)| transport(DEVICE, n, state)),
            );
            classify(&objects, "aa:bb:cc:dd:ee:ff")
        };
        assert_eq!(classified(&[]), AudioState::ConnectedWithoutAudio);
        assert_eq!(classified(&["idle"]), AudioState::Idle);
        assert_eq!(classified(&["idle", "idle"]), AudioState::Idle);
        assert_eq!(classified(&["pending"]), AudioState::Playing);
        assert_eq!(classified(&["idle", "active"]), AudioState::Playing);
    }
}
