//! In-memory mock of the Bose Connect protocol transport.
//!
//! Lets the GUI run end-to-end without a real Bluetooth socket.
//! State is shared behind a `parking_lot::RwLock` so background
//! "battery-drain" ticks and the GUI can coexist without taking a
//! Mutex.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use audiovek::types::Device as DeviceInfo;
use audiovek::{
    AudioModeFavorites, AudioModeSettings, AudioModeSlot, BdAddr, DeviceStatus, DeviceStatusReport,
    DevicesConnected, ImmersiveAudio, NoiseCancelling, PairedDevices, PromptLanguage, SelfVoice,
    MAX_NAME_LEN, VP_ENABLE_BIT,
};
use parking_lot::RwLock;
use tokio::sync::mpsc;
use tokio::time::sleep;

use crate::i18n::LANG_NAMES;
use crate::services::device::AudioModes;

/// Events the mock fires asynchronously. The GUI bridges these
/// onto its model when the relevant flag is enabled.
#[derive(Debug, Clone)]
pub enum MockEvent {
    BatteryChanged(u8),
    PairingToggled(bool),
}

#[derive(Debug, Clone)]
pub struct MockSeed {
    pub address: String,
    pub name: String,
    pub battery: u8,
    pub firmware: String,
    pub serial: String,
    pub device_id: u16,
    pub paired: Vec<(String, String, DeviceStatus)>,
    pub history: Vec<u8>,
    /// `None`: the device reports no volume.
    pub volume: Option<u8>,
    /// Top of the device's volume scale.
    pub volume_max: u8,
    pub active_device: Option<BdAddr>,
    pub device_bd_addr: Option<BdAddr>,
}

/// Addresses of the simulated device and its sources. All of them
/// are locally administered (`02:…`), so none can be a real device.
pub mod demo {
    /// The simulated headset itself.
    pub const DEVICE: &str = "02:00:00:00:00:01";
    /// This computer, as the simulated headset lists it.
    pub const THIS_COMPUTER: &str = "02:00:00:00:00:02";
    /// A phone connected to the simulated headset.
    pub const PHONE: &str = "02:00:00:00:00:03";
    /// A paired tablet that is not connected.
    pub const TABLET: &str = "02:00:00:00:00:04";
    /// A second Bose device paired with this computer, switched off.
    pub const SPEAKER: &str = "02:00:00:00:00:05";
}

impl MockSeed {
    /// A simulated SoundLink Color II instead of the headset, with
    /// the same address, for the party-mode screens.
    pub fn speaker() -> Self {
        Self {
            name: "Bose SoundLink Color II".to_string(),
            firmware: "4.0.1".to_string(),
            device_id: 0x400d,
            ..Self::default()
        }
    }

    /// A simulated QC Ultra, for the audio modes.
    pub fn qc_ultra() -> Self {
        Self {
            name: "Bose QC Ultra Headphones".to_string(),
            firmware: "1.6.7".to_string(),
            device_id: 0x4066,
            volume_max: 31,
            ..Self::default()
        }
    }

    /// Simulated QuietComfort Headphones (2nd Gen), for their eleven
    /// audio mode slots.
    pub fn qc_headphones_2nd_gen() -> Self {
        Self {
            name: "Bose QC Headphones (2nd Gen)".to_string(),
            firmware: "10.12.14+gde0210e".to_string(),
            device_id: QC_HEADPHONES_2ND_GEN,
            volume_max: 31,
            ..Self::default()
        }
    }
}

/// Product id of the QuietComfort Headphones (2nd Gen).
const QC_HEADPHONES_2ND_GEN: u16 = 0x4083;

/// The product's built-in modes and its free slots.
fn demo_audio_modes(device_id: u16) -> AudioModes {
    // Name, voice prompt, noise cancelling and immersive audio.
    let built_in: &[(&str, u8, u8, ImmersiveAudio)] = if device_id == QC_HEADPHONES_2ND_GEN {
        &[
            ("Quiet", 0x01, 10, ImmersiveAudio::Off),
            ("Aware", 0x02, 0, ImmersiveAudio::Off),
            ("Immersion", 0x22, 10, ImmersiveAudio::Motion),
            ("Cinema", 0x24, 10, ImmersiveAudio::Still),
        ]
    } else {
        // Those of the QC Ultra.
        &[
            ("Quiet", 0x01, 10, ImmersiveAudio::Off),
            ("Aware", 0x02, 0, ImmersiveAudio::Off),
            ("Immersion", 0x03, 10, ImmersiveAudio::Motion),
        ]
    };
    let slot_count = audiovek::profile::audio_mode_slots(device_id);
    let slots = (0..slot_count)
        .map(|index| {
            let mode = built_in.get(usize::from(index));
            AudioModeSlot {
                index,
                editable: mode.is_none(),
                mode: mode.map(|&(name, prompt, noise_cancelling, immersive_audio)| {
                    AudioModeSettings {
                        name: name.to_owned(),
                        prompt: [0, prompt],
                        noise_cancelling,
                        immersive_audio,
                        wind_block: false,
                    }
                }),
            }
        })
        .collect();
    AudioModes {
        current: 0,
        slots,
        // Quiet, Aware and Immersion: Cinema has no star from the
        // factory.
        favorites: Some(AudioModeFavorites {
            slot_count,
            mask: 0x0007,
        }),
    }
}

impl Default for MockSeed {
    fn default() -> Self {
        let mut history = Vec::with_capacity(32);
        for i in 0..32u8 {
            let noise = (i.wrapping_mul(7)) % 3;
            history.push(80 + i + noise);
        }
        Self {
            address: demo::DEVICE.to_string(),
            name: "Bose QC35 II".to_string(),
            battery: 85,
            firmware: "4.8.1".to_string(),
            serial: "00000000000000000".to_string(),
            device_id: 0x4020,
            paired: vec![
                (
                    demo::THIS_COMPUTER.to_string(),
                    "This computer".to_string(),
                    DeviceStatus::This,
                ),
                (
                    demo::PHONE.to_string(),
                    "Phone".to_string(),
                    DeviceStatus::Connected,
                ),
                (
                    demo::TABLET.to_string(),
                    "Tablet".to_string(),
                    DeviceStatus::Disconnected,
                ),
            ],
            history,
            volume: Some(12),
            // The scale of a QC35 II.
            volume_max: 25,
            active_device: BdAddr::from_canonical(demo::THIS_COMPUTER),
            device_bd_addr: BdAddr::from_canonical(demo::DEVICE),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MockState {
    pub address: BdAddr,
    pub name: String,
    pub battery: u8,
    pub firmware: String,
    pub serial: String,
    pub device_id: u16,
    pub language: PromptLanguage,
    pub voice_prompts_on: bool,
    pub auto_off: audiovek::AutoOff,
    pub noise_cancelling: NoiseCancelling,
    pub self_voice: SelfVoice,
    pub shortcut: audiovek::ShortcutAction,
    pub pairing_on: bool,
    pub connected: bool,
    pub paired: Vec<(BdAddr, String, DeviceStatus)>,
    pub history: VecDeque<u8>,
    pub volume: Option<u8>,
    /// Top of the simulated device's volume scale.
    pub volume_max: u8,
    pub active_device: Option<BdAddr>,
    pub device_bd_addr: Option<BdAddr>,
    /// Party mode (simulated SoundLink Color II only).
    pub party_mode: audiovek::PartyMode,
    /// Audio modes (simulated QC Ultra and QuietComfort Headphones
    /// (2nd Gen) only).
    pub audio_modes: AudioModes,
    /// The simulated source plays; the play/pause keys switch it.
    pub playing: bool,
    /// How many more requests of `DeviceService::status` and
    /// `DeviceService::apply_settings` the simulated device answers;
    /// `None`: all of them. For the tests of a change that fails half
    /// way.
    pub answers_left: Option<u8>,
}

impl MockState {
    /// Count one of the requests of `answers_left`.
    pub fn answer(&mut self) -> anyhow::Result<()> {
        if let Some(left) = &mut self.answers_left {
            anyhow::ensure!(*left > 0, NO_ANSWER);
            *left -= 1;
        }
        Ok(())
    }
}

/// The error of a simulated device that does not answer.
pub const NO_ANSWER: &str = "no answer (simulated)";

impl From<MockSeed> for MockState {
    fn from(seed: MockSeed) -> Self {
        let address = BdAddr::from_canonical(&seed.address).unwrap_or(BdAddr::ANY);
        let paired = seed
            .paired
            .into_iter()
            .filter_map(|(addr, name, status)| {
                BdAddr::from_canonical(&addr).map(|a| (a, name, status))
            })
            .collect();
        let history: VecDeque<u8> = seed.history.into_iter().collect();
        Self {
            address,
            name: seed.name,
            battery: seed.battery.min(100),
            firmware: seed.firmware,
            serial: seed.serial,
            device_id: seed.device_id,
            language: PromptLanguage::En,
            voice_prompts_on: true,
            auto_off: audiovek::AutoOff::Never,
            noise_cancelling: NoiseCancelling::High,
            self_voice: SelfVoice::Off,
            shortcut: audiovek::shortcut_actions(seed.device_id)
                .first()
                .copied()
                .unwrap_or(audiovek::ShortcutAction::BatteryLevel),
            pairing_on: false,
            connected: true,
            paired,
            history,
            volume: seed.volume.map(|level| level.min(seed.volume_max)),
            volume_max: seed.volume_max,
            active_device: seed.active_device,
            device_bd_addr: seed.device_bd_addr,
            party_mode: audiovek::PartyMode::Off,
            audio_modes: demo_audio_modes(seed.device_id),
            playing: true,
            answers_left: None,
        }
    }
}

#[derive(Clone)]
pub struct MockHandle {
    inner: Arc<RwLock<MockState>>,
    tx: mpsc::UnboundedSender<MockEvent>,
}

impl MockHandle {
    pub fn read(&self) -> parking_lot::RwLockReadGuard<'_, MockState> {
        self.inner.read()
    }

    pub fn write(&self) -> parking_lot::RwLockWriteGuard<'_, MockState> {
        self.inner.write()
    }

    pub fn tx(&self) -> mpsc::UnboundedSender<MockEvent> {
        self.tx.clone()
    }
}

pub struct MockTicker {
    _abort: tokio::task::JoinHandle<()>,
}

impl Drop for MockTicker {
    fn drop(&mut self) {
        self._abort.abort();
    }
}

pub fn spawn(seed: Option<MockSeed>, tick_every: Option<Duration>) -> (MockHandle, MockTicker) {
    let seed = seed.unwrap_or_default();
    let state = MockState::from(seed);

    let (tx, mut rx) = mpsc::unbounded_channel::<MockEvent>();
    let inner = Arc::new(RwLock::new(state));
    let handle = MockHandle {
        inner: inner.clone(),
        tx,
    };
    let tick_every = tick_every.unwrap_or(Duration::from_secs(4));
    let ticker_inner = inner.clone();
    let event_tx = handle.tx();

    let abort = tokio::spawn(async move {
        loop {
            sleep(tick_every).await;
            let battery_now: u8 = {
                let mut state = ticker_inner.write();
                let new_battery = if state.battery > 0 {
                    state.battery - 1
                } else {
                    state.battery
                };
                state.battery = new_battery;
                state.history.push_back(new_battery);
                if state.history.len() > 32 {
                    state.history.pop_front();
                }
                new_battery
            };
            let _ = rand::random_ratio(1, 50);
            let _ = event_tx.send(MockEvent::BatteryChanged(battery_now));
        }
    });

    // Drain channel so producer never blocks.
    tokio::spawn(async move { while rx.recv().await.is_some() {} });

    (handle, MockTicker { _abort: abort })
}

/// Snapshot the current state into the same wire-shaped struct that
/// `audiovek::protocol::get_device_status` returns, so the GUI
/// can be talked to the same way regardless of transport.
pub fn snapshot_report(state: &MockState) -> DeviceStatusReport {
    let mut byte = state.language as u8;
    if state.voice_prompts_on {
        byte |= VP_ENABLE_BIT;
    } else {
        byte &= !VP_ENABLE_BIT;
    }
    DeviceStatusReport {
        device_id: state.device_id,
        name: state.name.clone(),
        language: byte,
        minutes: Some(state.auto_off as u16),
        level: state.noise_cancelling,
    }
}

/// Helper: validate a name change against the same `MAX_NAME_LEN`
/// limit the real protocol enforces.
pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("name must not be empty".to_string());
    }
    if name.len() >= MAX_NAME_LEN {
        return Err(format!("name must be < {MAX_NAME_LEN} chars"));
    }
    Ok(())
}

/// Build a [`DeviceInfo`] from a `(addr, name, status)` triple.
pub fn make_device_info(addr: BdAddr, name: &str, status: DeviceStatus) -> DeviceInfo {
    let mut bytes = [0u8; MAX_NAME_LEN];
    let trimmed = name.as_bytes();
    let len = trimmed.len().min(MAX_NAME_LEN - 1);
    bytes[..len].copy_from_slice(&trimmed[..len]);
    DeviceInfo {
        address: addr,
        status,
        name: bytes,
        name_len: len,
    }
}

/// Construct a [`PairedDevices`] from the current state.
pub fn paired_devices_snapshot(state: &MockState) -> PairedDevices {
    let mut addresses = [BdAddr::ANY; audiovek::MAX_NUM_DEVICES];
    let num = state.paired.len().min(audiovek::MAX_NUM_DEVICES);
    for (i, (a, _, _)) in state.paired.iter().take(num).enumerate() {
        addresses[i] = *a;
    }
    let connected = state
        .paired
        .iter()
        .filter(|(_, _, st)| *st == DeviceStatus::Connected)
        .count()
        .min(2);
    let connected = match connected {
        0 => DevicesConnected::Zero,
        1 => DevicesConnected::One,
        _ => DevicesConnected::Two,
    };
    PairedDevices {
        addresses,
        num_devices: num,
        connected,
    }
}

/// All languages we expose in the dropdown.
pub fn prompt_languages() -> &'static [PromptLanguage] {
    use PromptLanguage::*;
    &[En, Fr, It, De, Es, Pt, Zh, Ko, Ru, Pl, Nl, Ja, Sv]
}

/// Friendly name for a prompt language (for the combobox rows).
pub fn prompt_language_label(l: PromptLanguage) -> &'static str {
    LANG_NAMES
        .iter()
        .find(|(k, _)| *k == l as u8)
        .map(|(_, n)| *n)
        .unwrap_or("Unknown")
}
