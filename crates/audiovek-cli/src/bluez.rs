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

/// One-line description for the CLI.
pub fn describe(state: AudioState) -> &'static str {
    match state {
        AudioState::Unknown => "unknown to BlueZ (not paired with this computer)",
        AudioState::Disconnected => "not connected to this computer",
        AudioState::ConnectedWithoutAudio => {
            "connected, but without a working audio stream to this computer"
        }
        AudioState::Idle => "connected, audio ready (not playing)",
        AudioState::Playing => "connected, playing audio from this computer",
    }
}

/// Advice printed after [`describe`] when the state calls for it.
pub const RECONNECT_HINT: &str = "If you expect sound from this computer, disconnect the \
device and connect it again from this computer (for example `bluetoothctl disconnect ADDR` \
and then `bluetoothctl connect ADDR`). When the device starts the connection itself, BlueZ \
can fail to open the audio stream.";
