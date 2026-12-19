//! The functions of `bluez.rs` on systems without BlueZ, the Bluetooth
//! stack of Linux. Each fails and says what it would have needed.

use anyhow::{bail, Result};
use audiovek::session_count::OpenChannels;
use audiovek::AudioState;

/// False: this system has no BlueZ to ask.
pub const AVAILABLE: bool = false;

/// Fails: the audio state comes from BlueZ.
pub fn audio_state(_address: &str) -> Result<AudioState> {
    bail!("the audio state comes from BlueZ, which runs only on Linux: it is not available on this platform")
}

/// Fails: this computer's Bluetooth address comes from BlueZ.
pub fn adapter_address() -> Result<String> {
    bail!("this computer's Bluetooth address comes from BlueZ, which runs only on Linux: give it with --party-source")
}

/// Fails: only BlueZ tells which device is a SoundLink Color II.
pub fn soundlink_color_ii_channels(_address: &str) -> Result<Option<OpenChannels>> {
    bail!("BlueZ, which runs only on Linux, tells which device is a SoundLink Color II")
}

/// Fails: only BlueZ tells whether the device is still connected.
pub fn is_connected(_address: &str) -> Result<bool> {
    bail!("BlueZ, which runs only on Linux, tells whether the device is still connected")
}
