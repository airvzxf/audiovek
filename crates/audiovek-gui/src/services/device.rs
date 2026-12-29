//! Abstract device service.
//!
//! Two implementations:
//!
//!   - [`RealService`] — RFCOMM against a real `BoseDevice`.
//!   - [`MockService`]  — in-process [`crate::transport`] state.
//!
//! The trait is **sync** so the GUI can dispatch every command
//! through a single `Component::worker`. The real implementation
//! internally hops onto a dedicated thread for the actual socket
//! I/O, so it never blocks the GTK main loop.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use parking_lot::Mutex;

use audiovek::session_count::{
    sessions_left, JoinError, OpenChannels, OpenError, ResetEnd, PLACES_PER_SESSION,
};
use audiovek::types::Device as DeviceInfo;
use audiovek::{
    AudioModeFavorites, AudioModeSettings, AudioModeSlot, AutoOff as AutoOffWire, BdAddr,
    BoseDevice, BoseError, BoseResult, DeviceChanges, DeviceStatus, DeviceStatusReport, Feature,
    NoiseCancelling, PairedDevice, PairedDevices, PartyMode, PromptLanguage, SelfVoice,
    ShortcutAction, Support,
};

use crate::services::audio::QUIET_BEFORE_JOIN;
use crate::services::bluetooth::PairedBose;
use crate::services::sessions::{self, ResetFailure, ResetState, SessionCount};
use crate::services::state::ProfileSettings;
use crate::services::swap::{self, MovedTo, SwapStage};
use crate::transport::{self, MockHandle};

/// Whether the window shows a feature of the device, from its
/// profile and the "experimental features" preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    /// The product does not have it, or nobody has tested it and the
    /// preference is off.
    Hidden,
    /// Tested on this product.
    Shown,
    /// Nobody has tested it on this product; shown because the
    /// preference is on.
    Experimental,
}

impl Availability {
    /// The availability of `feature` on the product `device_id`.
    pub fn of(device_id: u16, feature: Feature, experimental: bool) -> Self {
        match audiovek::profile::support(device_id, feature) {
            Support::Supported => Self::Shown,
            Support::Unknown if experimental => Self::Experimental,
            Support::Unknown | Support::Unsupported => Self::Hidden,
        }
    }

    /// Whether the window shows it, tested or not.
    pub fn is_shown(self) -> bool {
        self != Self::Hidden
    }
}

/// Per-device capability table derived from the device id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capability {
    pub noise_cancelling: Availability,
    pub self_voice: Availability,
    pub pairing_toggle: Availability,
    /// Party and stereo mode with a second speaker (SoundLink Color II).
    pub party_mode: Availability,
    /// Audio modes the user creates (QC Ultra, QuietComfort Headphones
    /// (2nd Gen)).
    pub audio_modes: Availability,
    /// The favourite audio modes, the ones the device's button goes
    /// through (QC Ultra, QuietComfort Headphones (2nd Gen)).
    pub audio_mode_favorites: Availability,
    /// Earcup or button shortcut (QC Ultra, QC45, NC 700, QC35 II).
    pub shortcut: Availability,
}

impl Capability {
    /// Whether the "Experimental" group has rows: noise cancelling,
    /// self voice, the shortcut and the pairing toggle go there when
    /// untested. Party and audio modes (with their favourites) keep
    /// their own groups, so they do not count.
    pub fn has_experimental_group(&self) -> bool {
        [
            self.noise_cancelling,
            self.self_voice,
            self.shortcut,
            self.pairing_toggle,
        ]
        .contains(&Availability::Experimental)
    }
}

/// How many audio modes have to stay favourites. The QC Ultra, firmware
/// 1.6.7, and the QuietComfort Headphones (2nd Gen), firmware
/// 10.12.14+gde0210e, refuse a shorter list with ERROR `08`.
///
/// It is the same for every product: with a single favourite the
/// device's button would have nothing to change to, so asking for two
/// takes nothing useful away.
pub const MIN_FAVORITES: usize = 2;

/// The audio modes of a device with custom ones (QC Ultra, QuietComfort
/// Headphones (2nd Gen)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioModes {
    /// Slot of the mode in use.
    pub current: u8,
    /// Every slot, the free ones included.
    pub slots: Vec<AudioModeSlot>,
    /// The favourite modes; `None` on devices without them, or when
    /// the device did not answer.
    pub favorites: Option<AudioModeFavorites>,
}

impl AudioModes {
    /// The first slot a new mode can use.
    pub fn free_slot(&self) -> Option<u8> {
        self.slots
            .iter()
            .find(|slot| slot.editable && slot.mode.is_none())
            .map(|slot| slot.index)
    }

    fn holds_mode(&self, slot: u8) -> bool {
        self.slots
            .iter()
            .any(|s| s.index == slot && s.mode.is_some())
    }

    /// Whether the mode in `slot` is a favourite.
    pub fn is_favorite(&self, slot: u8) -> bool {
        self.favorites.as_ref().is_some_and(|f| f.contains(slot))
    }

    /// Whether the mode in `slot` has to stay a favourite: it is one, and
    /// [`MIN_FAVORITES`] or fewer favourites hold a mode. A favourite
    /// free slot does not count, although the device counts it: its
    /// button skips that slot.
    pub fn is_required_favorite(&self, slot: u8) -> bool {
        let usable = self
            .favorites
            .iter()
            .flat_map(|favorites| favorites.iter())
            .filter(|&favorite| self.holds_mode(favorite));
        self.is_favorite(slot) && self.holds_mode(slot) && usable.count() <= MIN_FAVORITES
    }

    /// Give `slot` a star, or take it away, in this copy only.
    pub fn mark_favorite(&mut self, slot: u8, favorite: bool) {
        if let Some(favorites) = &mut self.favorites {
            let bit = 1u16.checked_shl(u32::from(slot)).unwrap_or(0);
            if favorite {
                favorites.mask |= bit;
            } else {
                favorites.mask &= !bit;
            }
        }
    }
}

/// Snapshot of the device's identity and current state.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceSnapshot {
    pub address: BdAddr,
    pub name: String,
    pub firmware: String,
    pub serial: String,
    pub device_id: u16,
    pub battery: u8,
    pub status: DeviceStatusReport,
    pub paired: PairedDevices,
    pub devices: Vec<DeviceInfo>,
    /// The product id of each paired Bose device in `devices`;
    /// phones and computers have none.
    pub products: HashMap<BdAddr, u16>,
    pub capabilities: Capability,
    /// Volume of the active source and the top of the device's scale;
    /// `None` when the device has no source or does not answer.
    pub volume: Option<audiovek::Volume>,
    pub active_device: Option<BdAddr>,
    pub device_bd_addr: Option<BdAddr>,
    /// How BlueZ sees the audio link to this computer; `None` when
    /// unknown (simulated device, or BlueZ not reachable).
    pub audio: Option<audiovek::AudioState>,
    /// Party mode; `None` on devices without it, or when the device
    /// did not answer.
    pub party_mode: Option<PartyMode>,
    /// Self-voice level; `None` on devices without it, or when the
    /// device did not answer.
    pub self_voice: Option<SelfVoice>,
    /// Action of the shortcut; `None` on devices without it, or when
    /// the device did not answer.
    pub shortcut: Option<ShortcutAction>,
    /// Whether the device is in pairing mode; `None` on devices without
    /// the switch, or when the device did not answer.
    pub pairing: Option<bool>,
    /// Audio modes; `None` on devices without custom ones, or when the
    /// device did not answer.
    pub audio_modes: Option<AudioModes>,
    /// Sample rate of the SBC audio link from this computer, when
    /// there is one.
    pub audio_rate: Option<u32>,
    /// Whether an AVRCP media player for this computer is registered
    /// with BlueZ; `None` unless the device is a SoundLink Color II
    /// and this computer is its active source.
    pub avrcp_player: Option<crate::services::mpris::AvrcpPlayer>,
    /// The session count; `None` unless the device is a SoundLink
    /// Color II.
    pub sessions: Option<SessionCount>,
}

/// Where the music the device plays comes from, for the playback
/// controls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MusicSource {
    /// A media player on this computer, by MPRIS bus name.
    Computer(String),
    /// Another source (a phone): known and controlled through the
    /// device.
    Device,
}

/// What plays now, from the device (`05 02`) or from this computer's
/// media player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NowPlaying {
    pub source: MusicSource,
    pub state: audiovek::PlayState,
    /// Seconds into the track when it was read.
    pub position: Option<u32>,
    /// Track length in seconds (this computer's players only).
    pub length: Option<u32>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
}

impl NowPlaying {
    fn from_device(status: audiovek::MusicStatus) -> Self {
        Self {
            source: MusicSource::Device,
            state: status.state,
            position: status.position.map(u32::from),
            length: None,
            title: status.title,
            artist: status.artist,
            album: status.album,
        }
    }

    fn from_player(player: crate::services::mpris::PlayerStatus) -> Self {
        use audiovek::PlayState;
        Self {
            state: if player.playing {
                PlayState::Playing
            } else if player.paused {
                PlayState::Paused
            } else {
                PlayState::Stopped
            },
            source: MusicSource::Computer(player.bus_name),
            position: player.position,
            length: player.length,
            title: player.title,
            artist: player.artist,
            album: player.album,
        }
    }

    /// The device knows nothing about the music.
    fn is_blank(&self) -> bool {
        self.state == audiovek::PlayState::Stopped && self.title.is_none()
    }
}

/// Context of the error of [`DeviceService::apply_settings`] when the
/// device accepted every setting and only the read that follows failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingsAccepted;

impl std::fmt::Display for SettingsAccepted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the device accepted the settings, but reading it again failed")
    }
}

pub trait DeviceService: Send + Sync + 'static {
    /// Open / wake the device.
    fn connect(&self, address: &str) -> Result<DeviceSnapshot>;

    /// Re-derive every get_* and return the latest snapshot.
    fn refresh(&self) -> Result<DeviceSnapshot>;

    /// Close the connection, so the device is free for another
    /// client (a phone app, the CLI).
    fn disconnect(&self);

    /// Whether the control connection is open. A failed command that
    /// leaves it closed means the device went away.
    fn is_open(&self) -> bool {
        true
    }

    /// The Bose devices paired with this computer.
    fn known_devices(&self) -> Result<Vec<PairedBose>>;

    /// How BlueZ sees the audio link to the current device now;
    /// `None` when it is not known.
    fn audio_state(&self) -> Option<audiovek::AudioState> {
        None
    }

    /// Let the next connection take the session that switches a
    /// SoundLink Color II off, which is refused otherwise
    /// ([`OpenError::NoSessionsLeft`]). Only the next
    /// [`DeviceService::connect`] can use it.
    fn allow_last_session(&self) {}

    /// Open sessions until the SoundLink Color II switches itself off,
    /// so that its count starts from zero, recording how it goes in
    /// [`sessions::state`]; call [`sessions::begin`] first. Closes the
    /// connection, and blocks for minutes. Without a folder to keep the
    /// count in, or when the count cannot be saved there, it is refused
    /// and the connection stays open. An end whose count was not saved
    /// is still an end: [`ResetEnd::saved`] tells.
    fn reset_sessions(&self) -> Result<ResetEnd> {
        bail!("this device has no session count")
    }

    fn set_name(&self, name: &str) -> Result<DeviceSnapshot>;
    fn set_noise_cancelling(&self, level: NoiseCancelling) -> Result<DeviceSnapshot>;
    fn set_self_voice(&self, level: SelfVoice) -> Result<DeviceSnapshot>;
    /// Change the action of the shortcut, with the device's own button
    /// bytes.
    fn set_shortcut(&self, action: ShortcutAction) -> Result<DeviceSnapshot>;
    fn set_auto_off(&self, minutes: AutoOffWire) -> Result<DeviceSnapshot>;
    fn set_language(&self, lang: PromptLanguage, voice: bool) -> Result<DeviceSnapshot>;
    /// Toggle voice prompts, keeping the current language.
    fn set_voice_prompts(&self, on: bool) -> Result<DeviceSnapshot>;
    /// Read only the status of the device, not a whole snapshot.
    fn status(&self) -> Result<DeviceStatusReport>;
    /// Set the noise cancelling, the voice prompts and the auto-off, in
    /// that order, and read the device once at the end. The first one
    /// that fails stops it: the ones before it did change. A failure of
    /// the read carries [`SettingsAccepted`] as context.
    fn apply_settings(&self, settings: ProfileSettings) -> Result<DeviceSnapshot>;
    fn set_pairing(&self, on: bool) -> Result<DeviceSnapshot>;
    fn connect_device(&self, addr: BdAddr) -> Result<DeviceSnapshot>;
    fn disconnect_device(&self, addr: BdAddr) -> Result<DeviceSnapshot>;
    fn remove_device(&self, addr: BdAddr) -> Result<DeviceSnapshot>;
    /// Set the volume of the active source. Returns the level set and
    /// the top of the device's scale, without reading the whole
    /// snapshot again: the slider sends one per keyboard step.
    fn set_volume(&self, level: u8) -> Result<audiovek::Volume>;
    /// The newest volume and noise-cancelling level the device sent by
    /// itself (its own buttons, or the source's) since the last request,
    /// if any. Returns at once when another call is using the connection.
    fn take_changes(&self) -> DeviceChanges {
        DeviceChanges::default()
    }
    fn send_media_key(&self, key: audiovek::MediaKey) -> Result<()>;

    /// What plays now; `None` when the device cannot tell.
    fn now_playing(&self) -> Result<Option<NowPlaying>>;

    /// Play/pause (`MediaKey::Pause`), pause (`PauseOnly`), next or
    /// previous, sent to the
    /// music's source: this computer's player directly, otherwise the
    /// device's media key.
    fn playback(&self, source: &MusicSource, key: audiovek::MediaKey) -> Result<()> {
        match source {
            MusicSource::Computer(bus_name) => crate::services::mpris::command(
                bus_name,
                match key {
                    audiovek::MediaKey::Pause => "PlayPause",
                    audiovek::MediaKey::PauseOnly => "Pause",
                    audiovek::MediaKey::Next => "Next",
                    audiovek::MediaKey::Previous => "Previous",
                },
            ),
            MusicSource::Device => self.send_media_key(key),
        }
    }

    /// Join the speaker `peer` to this one (party mode). `source` is
    /// the music source; `None` means this computer.
    fn join_party(&self, peer: BdAddr, source: Option<BdAddr>) -> Result<DeviceSnapshot>;
    /// Separate the speaker `peer` from this one.
    fn leave_party(&self, peer: BdAddr) -> Result<DeviceSnapshot>;
    /// Switch two joined speakers between party and stereo mode.
    fn set_party_mode(&self, mode: PartyMode) -> Result<DeviceSnapshot>;
    /// Swap left and right of two speakers in stereo mode: separate
    /// `peer`, move the music `source` (`None`: this computer) and the
    /// control connection to it, wait a minute without audio, join
    /// this speaker to it and switch to stereo. Returns the snapshot
    /// of `peer`, which this computer controls from then on. A
    /// failure after the move carries [`swap::MovedTo`] as context.
    ///
    /// [`swap::MovedTo`]: crate::services::swap::MovedTo
    fn swap_stereo(&self, peer: BdAddr, source: Option<BdAddr>) -> Result<DeviceSnapshot>;
    /// Switch to the audio mode in slot `index`.
    fn set_audio_mode(&self, index: u8) -> Result<DeviceSnapshot>;
    /// Change the audio mode in `slot`, or with `None` create it in the
    /// first free slot.
    fn save_audio_mode(&self, slot: Option<u8>, mode: &AudioModeSettings)
        -> Result<DeviceSnapshot>;
    /// Delete the audio mode in slot `index`; refused for the mode in
    /// use, and by a QC Ultra for one of its only two favourites.
    fn delete_audio_mode(&self, index: u8) -> Result<DeviceSnapshot>;
    /// Make the audio mode in slot `index` a favourite, or take its star
    /// away. Taking it away is refused when fewer than [`MIN_FAVORITES`]
    /// favourites that hold a mode would be left; the minimum is not
    /// checked when setting one.
    fn set_audio_mode_favorite(&self, index: u8, favorite: bool) -> Result<DeviceSnapshot>;
    /// Restart this computer's audio stream to the device, which a
    /// SoundLink Color II needs after every party-mode change. `false`
    /// when this computer is not sending it audio.
    fn restart_audio_stream(&self) -> Result<bool>;

    /// Show and read the features nobody has tested on the device
    /// (the "experimental features" preference).
    fn set_experimental(&self, on: bool);
}

// ---------------------------------------------------------------------------
// Mock
// ---------------------------------------------------------------------------

/// What the simulated computer has paired: lets tests and
/// screenshots reach every state of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockScenario {
    /// The simulated headset is paired and connected; a simulated
    /// speaker is paired but off.
    Connected,
    /// Both are paired, neither is connected.
    Disconnected,
    /// No Bose device is paired.
    NoDevices,
    /// The simulated device is a SoundLink Color II, and a second
    /// one is paired and connected (party mode).
    Speaker,
    /// The simulated device is a QC Ultra (audio modes).
    QcUltra,
    /// The simulated device is the QuietComfort Headphones (2nd Gen)
    /// (audio modes, with one more slot and one more built-in mode).
    QcHeadphones2ndGen,
    /// Like `Connected`, but every setting fails after a while.
    Failing,
    /// Like `Connected`, but the headset reports no volume, as a
    /// SoundLink Color II without a source.
    NoVolume,
}

impl MockScenario {
    /// The values of `AUDIOVEK_GUI_SIMULATOR`. This is the only list of
    /// them: a scenario that is not here cannot be chosen.
    pub const ENV_VALUES: [(&'static str, Self); 9] = [
        ("1", Self::Connected),
        ("connected", Self::Connected),
        ("disconnected", Self::Disconnected),
        ("no-devices", Self::NoDevices),
        ("qc-ultra", Self::QcUltra),
        ("qc-headphones-2nd-gen", Self::QcHeadphones2ndGen),
        ("speaker", Self::Speaker),
        ("failing", Self::Failing),
        ("no-volume", Self::NoVolume),
    ];

    /// Parse the value of `AUDIOVEK_GUI_SIMULATOR`.
    pub fn from_env_value(value: &str) -> Option<Self> {
        Self::ENV_VALUES
            .iter()
            .find(|(name, _)| *name == value)
            .map(|&(_, scenario)| scenario)
    }
}

pub struct MockService {
    handle: MockHandle,
    scenario: MockScenario,
    experimental: AtomicBool,
    /// Places the simulated SoundLink Color II has used.
    sessions_used: Mutex<Option<u32>>,
    /// See [`DeviceService::allow_last_session`].
    allow_last: AtomicBool,
}

impl MockService {
    pub fn new(handle: MockHandle) -> Self {
        Self::with_scenario(handle, MockScenario::Connected)
    }

    pub fn with_scenario(handle: MockHandle, scenario: MockScenario) -> Self {
        Self {
            handle,
            scenario,
            experimental: AtomicBool::new(false),
            // Three sessions left, two once the window connects.
            sessions_used: Mutex::new(Some(12)),
            allow_last: AtomicBool::new(false),
        }
    }

    /// Count a simulated session like [`audiovek::session_count::SessionCounter::admit`].
    fn admit_session(&self) -> Result<()> {
        let refuse_last = !self.allow_last.swap(false, Ordering::Relaxed);
        if self.scenario != MockScenario::Speaker {
            return Ok(());
        }
        let mut used = self.sessions_used.lock();
        match *used {
            Some(n) if refuse_last && sessions_left(n, OpenChannels::default()) == 0 => {
                Err(OpenError::NoSessionsLeft.into())
            }
            Some(n) => {
                *used = Some(n + PLACES_PER_SESSION);
                Ok(())
            }
            None => Ok(()),
        }
    }

    fn experimental(&self) -> bool {
        self.experimental.load(Ordering::Relaxed)
    }

    fn capabilities(&self, device_id: u16) -> Capability {
        capability_for(device_id, self.experimental())
    }

    /// Fail like a device that does not answer, in that scenario.
    fn answer(&self) -> Result<()> {
        if self.scenario == MockScenario::Failing {
            std::thread::sleep(Duration::from_secs(3));
            bail!(transport::NO_ANSWER);
        }
        Ok(())
    }

    fn snapshot(&self) -> DeviceSnapshot {
        self.snapshot_from(&self.handle.read())
    }

    /// Build a snapshot from a state the caller already holds; a
    /// setter holding the write guard must not call
    /// [`Self::snapshot`], which would deadlock on the read lock.
    fn snapshot_from(&self, state: &transport::MockState) -> DeviceSnapshot {
        let status = transport::snapshot_report(state);
        let paired = transport::paired_devices_snapshot(state);
        let devices: Vec<DeviceInfo> = state
            .paired
            .iter()
            .map(|(addr, name, st)| transport::make_device_info(*addr, name, *st))
            .collect();
        let products = state
            .paired
            .iter()
            .filter_map(|(addr, _, _)| {
                (BdAddr::from_canonical(transport::demo::SPEAKER) == Some(*addr))
                    .then_some((*addr, 0x400d))
            })
            .collect();
        let capabilities = capability_for(state.device_id, self.experimental());
        DeviceSnapshot {
            address: state.address,
            name: state.name.clone(),
            firmware: state.firmware.clone(),
            serial: state.serial.clone(),
            device_id: state.device_id,
            battery: state.battery,
            status,
            paired,
            devices,
            products,
            capabilities,
            volume: state.volume.map(|level| audiovek::Volume {
                level,
                max: state.volume_max,
            }),
            active_device: state.active_device,
            device_bd_addr: state.device_bd_addr,
            audio: None,
            party_mode: capabilities
                .party_mode
                .is_shown()
                .then_some(state.party_mode),
            self_voice: capabilities
                .self_voice
                .is_shown()
                .then_some(state.self_voice),
            shortcut: capabilities.shortcut.is_shown().then_some(state.shortcut),
            pairing: capabilities
                .pairing_toggle
                .is_shown()
                .then_some(state.pairing_on),
            audio_modes: capabilities.audio_modes.is_shown().then(|| {
                let mut modes = state.audio_modes.clone();
                if !capabilities.audio_mode_favorites.is_shown() {
                    modes.favorites = None;
                }
                modes
            }),
            audio_rate: None,
            avrcp_player: None,
            sessions: (self.scenario == MockScenario::Speaker).then(|| SessionCount {
                used: *self.sessions_used.lock(),
                open_places: 0,
                no_folder: None,
            }),
        }
    }
}

impl DeviceService for MockService {
    fn connect(&self, address: &str) -> Result<DeviceSnapshot> {
        // Only the simulated headset answers; the simulated speaker
        // is "switched off", like a real device out of range.
        if !address.eq_ignore_ascii_case(transport::demo::DEVICE)
            || self.scenario == MockScenario::NoDevices
        {
            return Err(BoseError::Unreachable {
                address: address.to_string(),
            }
            .into());
        }
        self.admit_session()?;
        let mut state = self.handle.write();
        state.connected = true;
        Ok(self.snapshot_from(&state))
    }

    fn disconnect(&self) {
        self.handle.write().connected = false;
    }

    fn allow_last_session(&self) {
        self.allow_last.store(true, Ordering::Relaxed);
    }

    fn reset_sessions(&self) -> Result<ResetEnd> {
        if self.scenario != MockScenario::Speaker {
            bail!("this device has no session count");
        }
        let used = self.sessions_used.lock().unwrap_or(0);
        // Closing the window's connection is session 1, and the one
        // after the sessions left switches the speaker off. The end
        // counts the sessions left after the window's, as `run` does.
        let left = sessions_left(used, OpenChannels::default());
        for number in 1..=left + 2 {
            if number > 1 && !sessions::pause(Duration::from_secs(1)) {
                sessions::set_state(ResetState::Done(Err(ResetFailure::Stopped)));
                bail!("the reset was stopped (simulated)");
            }
            sessions::set_state(ResetState::Running {
                sessions: number,
                waiting: false,
            });
        }
        *self.sessions_used.lock() = Some(0);
        let end = ResetEnd {
            left,
            predicted: Some(left),
            saved: true,
        };
        sessions::set_state(ResetState::Done(Ok(end)));
        Ok(end)
    }

    fn known_devices(&self) -> Result<Vec<PairedBose>> {
        let connected = matches!(
            self.scenario,
            MockScenario::Connected
                | MockScenario::Speaker
                | MockScenario::QcUltra
                | MockScenario::QcHeadphones2ndGen
                | MockScenario::Failing
                | MockScenario::NoVolume
        );
        let peer_on = self.scenario == MockScenario::Speaker;
        Ok(match self.scenario {
            MockScenario::NoDevices => Vec::new(),
            _ => vec![
                PairedBose {
                    address: transport::demo::DEVICE.to_owned(),
                    name: self.handle.read().name.clone(),
                    connected,
                    product_id: self.handle.read().device_id,
                },
                PairedBose {
                    address: transport::demo::SPEAKER.to_owned(),
                    name: "Bose SoundLink Color II".to_owned(),
                    connected: peer_on,
                    product_id: 0x400d,
                },
            ],
        })
    }

    fn refresh(&self) -> Result<DeviceSnapshot> {
        Ok(self.snapshot())
    }

    fn set_name(&self, name: &str) -> Result<DeviceSnapshot> {
        self.answer()?;
        transport::validate_name(name).map_err(|e| anyhow!(e))?;
        let mut state = self.handle.write();
        state.name = name.to_string();
        Ok(self.snapshot_from(&state))
    }

    fn set_noise_cancelling(&self, level: NoiseCancelling) -> Result<DeviceSnapshot> {
        self.answer()?;
        let mut state = self.handle.write();
        if self
            .capabilities(state.device_id)
            .noise_cancelling
            .is_shown()
        {
            state.noise_cancelling = level;
            Ok(self.snapshot_from(&state))
        } else {
            bail!("this device does not have noise cancelling");
        }
    }

    fn set_self_voice(&self, level: SelfVoice) -> Result<DeviceSnapshot> {
        self.answer()?;
        let mut state = self.handle.write();
        if self.capabilities(state.device_id).self_voice.is_shown() {
            state.self_voice = level;
            Ok(self.snapshot_from(&state))
        } else {
            bail!("this device does not support self-voice");
        }
    }

    fn set_shortcut(&self, action: ShortcutAction) -> Result<DeviceSnapshot> {
        self.answer()?;
        let mut state = self.handle.write();
        if !self.capabilities(state.device_id).shortcut.is_shown() {
            bail!("this device does not have a shortcut");
        }
        if !audiovek::shortcut_actions(state.device_id).contains(&action) {
            bail!("this device does not offer the shortcut action {action:?}");
        }
        state.shortcut = action;
        Ok(self.snapshot_from(&state))
    }

    fn set_auto_off(&self, minutes: AutoOffWire) -> Result<DeviceSnapshot> {
        self.answer()?;
        let mut state = self.handle.write();
        state.auto_off = minutes;
        Ok(self.snapshot_from(&state))
    }

    fn set_language(&self, lang: PromptLanguage, voice: bool) -> Result<DeviceSnapshot> {
        self.answer()?;
        let mut state = self.handle.write();
        state.language = lang;
        state.voice_prompts_on = voice;
        Ok(self.snapshot_from(&state))
    }

    fn set_voice_prompts(&self, on: bool) -> Result<DeviceSnapshot> {
        self.answer()?;
        let mut state = self.handle.write();
        state.voice_prompts_on = on;
        Ok(self.snapshot_from(&state))
    }

    fn status(&self) -> Result<DeviceStatusReport> {
        let mut state = self.handle.write();
        state.answer()?;
        Ok(transport::snapshot_report(&state))
    }

    fn apply_settings(&self, settings: ProfileSettings) -> Result<DeviceSnapshot> {
        self.answer()?;
        let mut state = self.handle.write();
        if !self
            .capabilities(state.device_id)
            .noise_cancelling
            .is_shown()
        {
            bail!("this device does not have noise cancelling");
        }
        state.answer()?;
        state.noise_cancelling = settings.noise_cancelling;
        state.answer()?;
        state.voice_prompts_on = settings.voice_prompts;
        state.answer()?;
        state.auto_off = settings.auto_off;
        state.answer().map_err(|e| e.context(SettingsAccepted))?;
        Ok(self.snapshot_from(&state))
    }

    fn set_pairing(&self, on: bool) -> Result<DeviceSnapshot> {
        self.answer()?;
        let mut state = self.handle.write();
        if self.capabilities(state.device_id).pairing_toggle.is_shown() {
            state.pairing_on = on;
            Ok(self.snapshot_from(&state))
        } else {
            bail!("this device does not support pairing-toggle");
        }
    }

    fn connect_device(&self, addr: BdAddr) -> Result<DeviceSnapshot> {
        self.answer()?;
        let mut state = self.handle.write();
        if let Some(slot) = state.paired.iter_mut().find(|(a, _, _)| *a == addr) {
            slot.2 = DeviceStatus::Connected;
        }
        Ok(self.snapshot_from(&state))
    }

    fn disconnect_device(&self, addr: BdAddr) -> Result<DeviceSnapshot> {
        self.answer()?;
        let mut state = self.handle.write();
        if let Some(slot) = state.paired.iter_mut().find(|(a, _, _)| *a == addr) {
            slot.2 = DeviceStatus::Disconnected;
        }
        Ok(self.snapshot_from(&state))
    }

    fn remove_device(&self, addr: BdAddr) -> Result<DeviceSnapshot> {
        self.answer()?;
        let mut state = self.handle.write();
        state.paired.retain(|(a, _, _)| *a != addr);
        Ok(self.snapshot_from(&state))
    }

    fn set_volume(&self, level: u8) -> Result<audiovek::Volume> {
        self.answer()?;
        let mut state = self.handle.write();
        if state.volume.is_none() {
            bail!("the device has no volume to set (simulated)");
        }
        let max = state.volume_max;
        let level = level.min(max);
        state.volume = Some(level);
        Ok(audiovek::Volume { level, max })
    }

    fn send_media_key(&self, key: audiovek::MediaKey) -> Result<()> {
        self.answer()?;
        let mut state = self.handle.write();
        match key {
            audiovek::MediaKey::Pause => state.playing = !state.playing,
            audiovek::MediaKey::PauseOnly => state.playing = false,
            audiovek::MediaKey::Next | audiovek::MediaKey::Previous => {}
        }
        Ok(())
    }

    fn now_playing(&self) -> Result<Option<NowPlaying>> {
        let playing = self.handle.read().playing;
        Ok(Some(NowPlaying {
            source: MusicSource::Device,
            state: if playing {
                audiovek::PlayState::Playing
            } else {
                audiovek::PlayState::Paused
            },
            position: Some(75),
            length: None,
            title: Some("Mediterráneo".to_owned()),
            artist: Some("Joan Manuel Serrat".to_owned()),
            album: Some("Mediterráneo".to_owned()),
        }))
    }

    fn join_party(&self, peer: BdAddr, _source: Option<BdAddr>) -> Result<DeviceSnapshot> {
        let mut state = self.handle.write();
        if !self.capabilities(state.device_id).party_mode.is_shown() {
            bail!("this device does not support party mode");
        }
        if peer == state.address {
            bail!("a speaker cannot join itself");
        }
        state.party_mode = PartyMode::Party;
        Ok(self.snapshot_from(&state))
    }

    fn leave_party(&self, _peer: BdAddr) -> Result<DeviceSnapshot> {
        let mut state = self.handle.write();
        state.party_mode = PartyMode::Off;
        Ok(self.snapshot_from(&state))
    }

    fn swap_stereo(&self, _peer: BdAddr, _source: Option<BdAddr>) -> Result<DeviceSnapshot> {
        // The simulator has a single speaker: it stays in stereo.
        let state = self.handle.read();
        if state.party_mode != PartyMode::Stereo {
            bail!("switch to stereo mode first");
        }
        Ok(self.snapshot_from(&state))
    }

    fn set_party_mode(&self, mode: PartyMode) -> Result<DeviceSnapshot> {
        let mut state = self.handle.write();
        if state.party_mode == PartyMode::Off || mode == PartyMode::Off {
            bail!("join a speaker first");
        }
        state.party_mode = mode;
        Ok(self.snapshot_from(&state))
    }

    fn set_audio_mode(&self, index: u8) -> Result<DeviceSnapshot> {
        let mut state = self.handle.write();
        let used = |slot: &AudioModeSlot| slot.index == index && slot.mode.is_some();
        if !state.audio_modes.slots.iter().any(used) {
            bail!("audio mode slot {index} is free");
        }
        state.audio_modes.current = index;
        Ok(self.snapshot_from(&state))
    }

    fn save_audio_mode(
        &self,
        slot: Option<u8>,
        mode: &AudioModeSettings,
    ) -> Result<DeviceSnapshot> {
        let mut state = self.handle.write();
        let modes = &mut state.audio_modes;
        let index = slot
            .or_else(|| modes.free_slot())
            .ok_or_else(|| anyhow!(NO_FREE_SLOT))?;
        // The slot keeps its favourite bit: with it, the new mode starts
        // as a favourite, as on the real headphones.
        editable_slot(modes, index)?.mode = Some(mode.clone());
        Ok(self.snapshot_from(&state))
    }

    fn delete_audio_mode(&self, index: u8) -> Result<DeviceSnapshot> {
        let mut state = self.handle.write();
        if state.audio_modes.current == index {
            bail!(MODE_IN_USE);
        }
        let mut modes = state.audio_modes.clone();
        editable_slot(&mut modes, index)?.mode = None;
        if modes.is_favorite(index) {
            // The favourite bit goes away with the mode.
            modes.mark_favorite(index, false);
            accept_favorites(modes.favorites.as_ref(), DELETE_AUDIO_MODE)?;
        }
        state.audio_modes = modes;
        Ok(self.snapshot_from(&state))
    }

    fn set_audio_mode_favorite(&self, index: u8, favorite: bool) -> Result<DeviceSnapshot> {
        let mut state = self.handle.write();
        let modes = &mut state.audio_modes;
        let current = modes
            .favorites
            .as_ref()
            .ok_or_else(|| anyhow!("this device does not have favourite audio modes"))?;
        let holds_mode = |slot| Ok(modes.holds_mode(slot));
        if let Some(changed) = changed_favorites(current, index, favorite, holds_mode)? {
            accept_favorites(Some(&changed), WRITE_FAVORITES)?;
            modes.favorites = Some(changed);
        }
        Ok(self.snapshot_from(&state))
    }

    fn restart_audio_stream(&self) -> Result<bool> {
        Ok(false)
    }

    fn set_experimental(&self, on: bool) {
        self.experimental.store(on, Ordering::Relaxed);
    }
}

/// The slot of a simulated user's mode, or a free one.
fn editable_slot(modes: &mut AudioModes, index: u8) -> Result<&mut AudioModeSlot> {
    modes
        .slots
        .iter_mut()
        .find(|slot| slot.index == index && slot.editable)
        .ok_or_else(|| anyhow!("audio mode slot {index} holds a built-in mode"))
}

/// Functions of block `1f` that change the favourites.
const WRITE_FAVORITES: u8 = 0x08;
const DELETE_AUDIO_MODE: u8 = 0x09;

/// Whether the simulated headphones take the list that the request of
/// `function` would leave. Like the QC Ultra and the QuietComfort
/// Headphones (2nd Gen), they answer ERROR `08` when it has fewer than
/// [`MIN_FAVORITES`] bits. Those of free slots count, and a deletion
/// follows the same rule: both were seen only on a QC Ultra.
fn accept_favorites(favorites: Option<&AudioModeFavorites>, function: u8) -> BoseResult<()> {
    if favorites.is_some_and(|list| list.iter().count() < MIN_FAVORITES) {
        return Err(BoseError::DeviceError {
            block: 0x1f,
            function,
            code: 0x08,
        });
    }
    Ok(())
}

const NO_FREE_SLOT: &str = "every audio mode slot is in use";
const MODE_IN_USE: &str = "the audio mode is in use; switch to another one first";
const TOO_FEW_FAVORITES: &str = "at least two audio modes have to stay favourites";

/// The favourites to write so that `slot` is one (`favorite`) or not, or
/// `None` when it is already as asked. The bits of the other slots stay,
/// also those of the free ones.
///
/// Taking a star away, also that of a free slot, is refused when fewer
/// than [`MIN_FAVORITES`] of the favourites left hold a mode.
/// `holds_mode` is asked only then, and only until that many do: on a
/// real device each question is a request.
fn changed_favorites(
    current: &AudioModeFavorites,
    slot: u8,
    favorite: bool,
    mut holds_mode: impl FnMut(u8) -> BoseResult<bool>,
) -> BoseResult<Option<AudioModeFavorites>> {
    // The mask has 16 bits.
    let slots = current.slot_count.min(16);
    if slot >= slots {
        return Err(BoseError::InvalidArgument(format!(
            "audio mode slot {slot} is not one of the device's {slots}"
        )));
    }
    if current.contains(slot) == favorite {
        return Ok(None);
    }
    let mut changed = current.clone();
    changed.mask ^= 1 << slot;
    if !favorite {
        let mut others = changed.iter();
        let mut usable = 0;
        while usable < MIN_FAVORITES {
            let Some(other) = others.next() else {
                return Err(BoseError::InvalidArgument(TOO_FEW_FAVORITES.into()));
            };
            if holds_mode(other)? {
                usable += 1;
            }
        }
    }
    Ok(Some(changed))
}

// ---------------------------------------------------------------------------
// Real RFCOMM
// ---------------------------------------------------------------------------

/// Retries for one `get_device_info` while building a snapshot. A
/// SoundLink Color II sometimes misses the 1 s receive timeout for
/// the source it is playing from; the CLI uses the same budget.
const DEVICE_INFO_RETRIES: usize = 3;
const DEVICE_INFO_BACKOFF: Duration = Duration::from_millis(500);

/// One persistent RFCOMM connection to a real device.
///
/// The connection is opened by [`DeviceService::connect`] and kept
/// for every later call, so the GUI does not open a connection per
/// command (a SoundLink Color II switches itself off at its 9th or
/// 10th RFCOMM connection; see `docs/protocol.md`). A
/// transport error drops it; the next call opens a new one.
///
/// Every method blocks on socket I/O, so callers must run them off
/// the GTK main thread.
pub struct RealService {
    inner: Mutex<RealInner>,
    /// The "experimental features" preference.
    experimental: AtomicBool,
    /// See [`DeviceService::allow_last_session`].
    allow_last: AtomicBool,
    /// A reset of the session count runs: no connection may open.
    resetting: AtomicBool,
}

#[derive(Default)]
struct RealInner {
    address: Option<String>,
    device: Option<BoseDevice>,
    /// Requests in a row that got no reply in time.
    timeouts: u32,
    /// Top of the device's volume scale when this computer is its
    /// active source, from the last snapshot: the slider then sets
    /// the volume of this computer's audio link instead.
    local_source_max: Option<u8>,
    /// The device sent a volume at the last look: its volume may still
    /// be changing.
    volume_settling: bool,
    /// A join was sent since a snapshot last read the party mode. The
    /// speakers may still finish it, even one that failed, so the next
    /// snapshot that reads the mode does not end it in the session count
    /// when it finds them not joined.
    join_asked: bool,
}

impl Default for RealService {
    fn default() -> Self {
        Self::new()
    }
}

impl RealService {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(RealInner::default()),
            experimental: AtomicBool::new(false),
            allow_last: AtomicBool::new(false),
            resetting: AtomicBool::new(false),
        }
    }

    /// Run `f` on the open connection, opening it first if needed.
    /// A transport error closes the connection so the next call
    /// reconnects; the command itself is not retried, because a
    /// write that reached the device must not be sent twice.
    fn with_device<T>(&self, f: impl FnOnce(&mut BoseDevice) -> BoseResult<T>) -> Result<T> {
        let mut inner = self.inner.lock();
        if inner.device.is_none() {
            if self.resetting.load(Ordering::Relaxed) {
                bail!("the session count of the device is being reset");
            }
            let address = inner
                .address
                .clone()
                .ok_or_else(|| anyhow!("no device address; connect first"))?;
            let refuse_last = !self.allow_last.swap(false, Ordering::Relaxed);
            let mut device = open_counted(&address, refuse_last)?;
            subscribe_to_volume(&mut device);
            inner.device = Some(device);
        }
        let device = inner.device.as_mut().expect("opened above");
        let result = f(device);
        match &result {
            Ok(_) => inner.timeouts = 0,
            Err(e) if is_transport_error(e) => {
                tracing::warn!(target: "device", "closing the connection after: {e}");
                inner.device = None;
                inner.timeouts = 0;
            }
            Err(e) if is_timeout_error(e) => {
                inner.timeouts += 1;
                if inner.timeouts >= TIMEOUTS_BEFORE_CLOSING {
                    tracing::warn!(target: "device", "closing the connection after {} late replies: {e}", inner.timeouts);
                    inner.device = None;
                    inner.timeouts = 0;
                } else {
                    tracing::warn!(target: "device", "no reply in time ({}/{TIMEOUTS_BEFORE_CLOSING}), keeping the connection: {e}", inner.timeouts);
                }
            }
            Err(_) => {}
        }
        Ok(result?)
    }

    /// Every getter a snapshot needs, over one connection.
    fn read_snapshot(&self) -> Result<DeviceSnapshot> {
        let (text, join_asked) = {
            let inner = self.inner.lock();
            (inner.address.clone().unwrap_or_default(), inner.join_asked)
        };
        let mut mode_read = false;
        let audio = crate::services::bluetooth::audio_state(&text);
        let audio_rate = crate::services::bluetooth::audio_sample_rate(&text);
        let address = BdAddr::from_canonical(&text).unwrap_or(BdAddr::ANY);
        let mut local_source_max = None;
        let experimental = self.experimental.load(Ordering::Relaxed);
        let result = self.with_device(|dev| {
            let (device_id, _index) = dev.device_id()?;
            let status = dev.device_status()?;
            let firmware = dev.firmware_version()?;
            let serial = dev.serial_number()?;
            let battery = dev.battery_level()?;
            let paired = dev.paired_devices()?;
            let mut devices = Vec::with_capacity(paired.num_devices);
            let mut products = HashMap::new();
            for &addr in &paired.addresses[..paired.num_devices] {
                let info = device_info_with_retry(dev, addr)?;
                if let Some(product_id) = info.product_id {
                    products.insert(addr, product_id);
                }
                devices.push(info.device);
            }
            // Not every product answers these two (an ERROR packet,
            // or no source connected); the snapshot shows them as
            // unknown instead of failing.
            let active_device = optional(dev.active_source())?.flatten();
            let device_bd_addr = optional(dev.device_bd_addr())?;
            let volume = optional(dev.volume())?;
            tracing::debug!(target: "device", "volume read: {volume:?}");
            let local = crate::services::bluetooth::adapter_address()
                .as_deref()
                .and_then(BdAddr::from_canonical);
            let capabilities = capability_for(device_id, experimental);
            let party_mode = read_feature(capabilities.party_mode, || {
                read_party_mode(dev, &text, join_asked)
            })?;
            mode_read = party_mode.is_some();
            let pairing = read_feature(capabilities.pairing_toggle, || dev.pairing())?;
            let self_voice = read_feature(capabilities.self_voice, || dev.self_voice())?;
            let shortcut = read_feature(capabilities.shortcut, || dev.shortcut())?;
            let audio_modes = read_feature(capabilities.audio_modes, || {
                read_audio_modes(dev, device_id, capabilities.audio_mode_favorites)
            })?;
            let local_source = local.is_some() && active_device == local;
            local_source_max = volume.filter(|_| local_source).map(|v| v.max);
            // The profile says which products need it.
            // A Flatpak sandbox hides whether `mpris-proxy` runs.
            let avrcp_player = (local_source
                && audiovek::profile::quirk(device_id, |p| p.avrcp_player)
                && !crate::services::sandbox::is_flatpak())
            .then(crate::services::mpris::avrcp_player);
            Ok(DeviceSnapshot {
                address,
                name: status.name.clone(),
                firmware,
                serial,
                device_id,
                battery,
                status,
                paired,
                devices,
                products,
                capabilities,
                volume,
                active_device,
                device_bd_addr,
                audio,
                party_mode,
                self_voice,
                shortcut,
                pairing,
                audio_modes,
                audio_rate,
                avrcp_player,
                sessions: None,
            })
        });
        // Also when the snapshot failed after it.
        if mode_read {
            self.inner.lock().join_asked = false;
        }
        let mut snapshot = result?;
        // After the opening, which counts a session, and the party mode,
        // which can end a join or show a new one.
        snapshot.sessions = sessions::count(&text);
        self.inner.lock().local_source_max = local_source_max;
        Ok(snapshot)
    }

    /// Run a setter, then return a fresh snapshot.
    fn set_and_read(
        &self,
        f: impl FnOnce(&mut BoseDevice) -> BoseResult<()>,
    ) -> Result<DeviceSnapshot> {
        self.with_device(f)?;
        self.read_snapshot()
    }
}

/// Open the connection to `address`, counting it when the device is a
/// SoundLink Color II; with `refuse_last`, refuse the session that
/// switches it off ([`OpenError::NoSessionsLeft`]). Blocking.
fn open_counted(address: &str, refuse_last: bool) -> Result<BoseDevice> {
    let Some(counter) = sessions::counter(address) else {
        return Ok(BoseDevice::open(address)?);
    };
    counter
        .sessions
        .open(refuse_last, || BoseDevice::open(address), sessions::warn)
        .map_err(|e| match e {
            // The callers look for the device's own errors.
            OpenError::Device(e) => anyhow::Error::from(e),
            e => anyhow::Error::from(e),
        })
}

/// The party mode of the speaker at `address`, open as `dev`, correcting
/// its session count with it. `after_join`: see
/// [`audiovek::session_count::SessionCounter::read_mode`].
fn read_party_mode(dev: &mut BoseDevice, address: &str, after_join: bool) -> BoseResult<PartyMode> {
    match sessions::counter(address) {
        Some(counter) => {
            counter
                .sessions
                .read_mode(after_join, || dev.party_mode(), sessions::warn)
        }
        None => dev.party_mode(),
    }
}

/// Switch the speaker at `address`, open as `dev`, to party or stereo
/// mode. When it does not, it may not be joined any more: its session
/// count needs the mode it is in. After a switch, the snapshot reads it.
fn switch_party_mode(dev: &mut BoseDevice, address: &str, mode: PartyMode) -> BoseResult<()> {
    let result = dev.set_party_mode(mode);
    if matches!(result, Err(BoseError::UnconfirmedValue { .. })) {
        if let Err(e) = read_party_mode(dev, address, false) {
            tracing::debug!(target: "party", "read the mode after the switch: {e}");
        }
    }
    result
}

/// `result` for [`RealService::with_device`], which looks at the errors
/// of the device: a refusal of the session count is not one.
fn device_error<T>(result: Result<T, JoinError>) -> BoseResult<Result<T, JoinError>> {
    match result {
        Err(JoinError::Device(e)) => Err(e),
        other => Ok(other),
    }
}

/// How the first step of a swap ended, from what [`device_error`] left of
/// it: a refusal of the session count came before the separation, so its
/// error must not read as a separation that failed.
fn separated_to_swap(result: Result<Result<bool, JoinError>>) -> Result<()> {
    match result {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(refused)) => {
            Err(anyhow::Error::from(refused).context("refused before separating the speakers"))
        }
        Err(e) => Err(e.context("separate the speakers")),
    }
}

/// Errors after which the socket can no longer be trusted.
/// Requests in a row without a reply in time before the connection is
/// taken for gone and closed (see [`is_transport_error`]).
const TIMEOUTS_BEFORE_CLOSING: u32 = 3;

/// True when the connection is gone. A reply that did not arrive in
/// time is not, at first: the device was busy (a SoundLink Color II answered
/// late while another device connected to it), and the next request
/// discards whatever arrives late. Closing the connection then would
/// be worse than the late reply: in party mode with a phone as the
/// source, a SoundLink Color II accepts no new connection.
fn is_transport_error(e: &BoseError) -> bool {
    match e {
        BoseError::Io(io) => !is_timeout(io),
        BoseError::Closed | BoseError::ShortRead { .. } | BoseError::ShortWrite { .. } => true,
        _ => false,
    }
}

/// A reply that did not arrive within the receive timeout.
fn is_timeout_error(e: &BoseError) -> bool {
    matches!(e, BoseError::Io(io) if is_timeout(io))
}

fn is_timeout(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    )
}

/// Map a "this device does not answer that" reply to `None`; keep
/// transport errors, which mean the connection is gone.
fn optional<T>(result: BoseResult<T>) -> BoseResult<Option<T>> {
    match result {
        Ok(v) => Ok(Some(v)),
        Err(e) if is_transport_error(&e) || is_timeout_error(&e) => Err(e),
        Err(e) => {
            tracing::debug!(target: "device", "optional getter failed: {e}");
            Ok(None)
        }
    }
}

/// Ask for the volume changes of devices that do not send them by
/// themselves (see [`DeviceService::take_changes`]).
fn subscribe_to_volume(device: &mut BoseDevice) {
    let wanted = device
        .device_id()
        .is_ok_and(|(id, _)| audiovek::profile::quirk(id, |p| p.volume_subscription));
    if wanted {
        let result = device.enable_notifications(&[MEDIA_BLOCK]);
        tracing::debug!(target: "device", "subscribe to the volume: {result:?}");
    }
}

/// The function block of the volume and the media controls.
const MEDIA_BLOCK: u8 = 5;

/// What the device `sent` since the last look, with the volume `read`
/// from it when its changes stopped: a SoundLink Color II does not
/// always send the last step of a held button. `settling` is whether it
/// sent a volume at the last look, and then at this one. A
/// noise-cancelling level counts for neither, and stays when the read
/// fails.
fn settle_volume(
    mut sent: DeviceChanges,
    settling: &mut bool,
    read: impl FnOnce() -> BoseResult<audiovek::Volume>,
) -> DeviceChanges {
    let settling = std::mem::replace(settling, sent.volume.is_some());
    if settling && sent.volume.is_none() {
        sent.volume = read()
            .inspect_err(|e| tracing::debug!(target: "device", "settled volume: {e}"))
            .ok();
    }
    sent
}

fn device_info_with_retry(dev: &mut BoseDevice, addr: BdAddr) -> BoseResult<PairedDevice> {
    let mut attempt = 1;
    loop {
        match dev.paired_device(addr) {
            Ok(info) => return Ok(info),
            Err(e) if attempt < DEVICE_INFO_RETRIES && !is_transport_error(&e) => {
                tracing::debug!(target: "device", "device_info attempt {attempt} failed: {e}");
                std::thread::sleep(DEVICE_INFO_BACKOFF);
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Read the audio modes, and the favourites unless they are hidden.
fn read_audio_modes(
    dev: &mut BoseDevice,
    device_id: u16,
    favorites: Availability,
) -> BoseResult<AudioModes> {
    Ok(AudioModes {
        current: dev.audio_mode()?,
        slots: (0..audiovek::profile::audio_mode_slots(device_id))
            .map(|index| dev.audio_mode_slot(index))
            .collect::<BoseResult<_>>()?,
        favorites: read_feature(favorites, || dev.audio_mode_favorites())?,
    })
}

/// Read a feature the window shows. A feature nobody has tested on
/// the product may get no answer at all: a late reply then leaves it
/// unknown instead of failing the whole snapshot, and the next
/// request discards whatever arrives late.
fn read_feature<T>(
    availability: Availability,
    read: impl FnOnce() -> BoseResult<T>,
) -> BoseResult<Option<T>> {
    match availability {
        Availability::Hidden => Ok(None),
        Availability::Shown => optional(read()),
        Availability::Experimental => match read() {
            Err(e) if is_timeout_error(&e) => {
                tracing::info!(target: "device", "experimental feature did not answer: {e}");
                Ok(None)
            }
            result => optional(result),
        },
    }
}

fn capability_for(device_id: u16, experimental: bool) -> Capability {
    let of = |feature| Availability::of(device_id, feature, experimental);
    Capability {
        noise_cancelling: of(Feature::NoiseCancelling),
        self_voice: of(Feature::SelfVoice),
        pairing_toggle: of(Feature::PairingToggle),
        party_mode: of(Feature::PartyMode),
        audio_modes: of(Feature::CustomAudioModes),
        audio_mode_favorites: of(Feature::AudioModeFavorites),
        shortcut: of(Feature::Shortcut),
    }
}

impl DeviceService for RealService {
    fn connect(&self, address: &str) -> Result<DeviceSnapshot> {
        if BdAddr::from_canonical(address).is_none() {
            bail!("invalid Bluetooth address: {address}");
        }
        {
            let mut inner = self.inner.lock();
            if inner.address.as_deref() != Some(address) {
                inner.device = None;
                inner.address = Some(address.to_string());
            }
        }
        let snapshot = self.read_snapshot();
        self.allow_last.store(false, Ordering::Relaxed);
        snapshot
    }

    fn refresh(&self) -> Result<DeviceSnapshot> {
        self.read_snapshot()
    }

    fn is_open(&self) -> bool {
        self.inner.lock().device.is_some()
    }

    fn disconnect(&self) {
        let mut inner = self.inner.lock();
        // Dropping the device closes the socket.
        inner.device = None;
        inner.address = None;
    }

    fn known_devices(&self) -> Result<Vec<PairedBose>> {
        crate::services::bluetooth::paired_bose_devices()
            .ok_or_else(|| anyhow!("BlueZ is not reachable over the system bus"))
    }

    fn audio_state(&self) -> Option<audiovek::AudioState> {
        let address = self.inner.lock().address.clone()?;
        crate::services::bluetooth::audio_state(&address)
    }

    fn allow_last_session(&self) {
        self.allow_last.store(true, Ordering::Relaxed);
    }

    fn reset_sessions(&self) -> Result<ResetEnd> {
        let address = self
            .inner
            .lock()
            .address
            .clone()
            .ok_or_else(|| anyhow!("no device address; connect first"))?;
        let counter = sessions::counter(&address)
            .ok_or_else(|| anyhow!("{address} is not a SoundLink Color II"))?;
        // Without the lock once it is closed: the reset takes minutes.
        let result = sessions::run(&counter, &address, || {
            let mut inner = self.inner.lock();
            self.resetting.store(true, Ordering::Relaxed);
            // Dropping the device closes the socket.
            inner.device.take().is_some()
        });
        self.resetting.store(false, Ordering::Relaxed);
        result.map_err(|e| anyhow!("the reset stopped: {e:?}"))
    }

    fn set_name(&self, name: &str) -> Result<DeviceSnapshot> {
        transport::validate_name(name).map_err(|e| anyhow!(e))?;
        self.set_and_read(|dev| dev.set_name(name))
    }

    fn set_noise_cancelling(&self, level: NoiseCancelling) -> Result<DeviceSnapshot> {
        self.set_and_read(|dev| dev.set_noise_cancelling(level))
    }

    fn set_self_voice(&self, level: SelfVoice) -> Result<DeviceSnapshot> {
        self.set_and_read(|dev| dev.set_self_voice(level))
    }

    fn set_shortcut(&self, action: ShortcutAction) -> Result<DeviceSnapshot> {
        self.set_and_read(|dev| {
            let (device_id, _index) = dev.device_id()?;
            dev.set_device_shortcut(device_id, action)
        })
    }

    fn set_auto_off(&self, minutes: AutoOffWire) -> Result<DeviceSnapshot> {
        self.set_and_read(|dev| dev.set_auto_off(minutes))
    }

    fn set_language(&self, lang: PromptLanguage, _voice: bool) -> Result<DeviceSnapshot> {
        // Keeps the voice-prompts bit and the device's other settings.
        self.set_and_read(|dev| dev.set_language_keep_voice_prompts(lang))
    }

    fn set_voice_prompts(&self, on: bool) -> Result<DeviceSnapshot> {
        self.set_and_read(|dev| dev.set_voice_prompts(on))
    }

    fn status(&self) -> Result<DeviceStatusReport> {
        self.with_device(|dev| dev.device_status())
    }

    fn apply_settings(&self, settings: ProfileSettings) -> Result<DeviceSnapshot> {
        self.with_device(|dev| {
            dev.set_noise_cancelling(settings.noise_cancelling)?;
            dev.set_voice_prompts(settings.voice_prompts)?;
            dev.set_auto_off(settings.auto_off)
        })?;
        self.read_snapshot()
            .map_err(|e| e.context(SettingsAccepted))
    }

    fn set_pairing(&self, on: bool) -> Result<DeviceSnapshot> {
        self.set_and_read(|dev| dev.set_pairing(on))
    }

    fn connect_device(&self, addr: BdAddr) -> Result<DeviceSnapshot> {
        self.set_and_read(|dev| dev.connect_device(addr))
    }

    fn disconnect_device(&self, addr: BdAddr) -> Result<DeviceSnapshot> {
        self.set_and_read(|dev| dev.disconnect_device(addr))
    }

    fn remove_device(&self, addr: BdAddr) -> Result<DeviceSnapshot> {
        self.set_and_read(|dev| dev.remove_device(addr))
    }

    fn set_volume(&self, level: u8) -> Result<audiovek::Volume> {
        let (address, local_max) = {
            let inner = self.inner.lock();
            (
                inner.address.clone().unwrap_or_default(),
                inner.local_source_max,
            )
        };
        if let Some(max) = local_max {
            // This computer is the source: set its link's absolute
            // volume, so the desktop's volume and the device's stay
            // the same (the device's own SET does not reach the
            // desktop without an AVRCP player registered with BlueZ).
            let level = level.min(max);
            let volume = crate::services::bluetooth::avrcp_volume(level, max);
            match crate::services::bluetooth::set_transport_volume(&address, volume) {
                Ok(true) => return Ok(audiovek::Volume { level, max }),
                Ok(false) => {
                    tracing::debug!(target: "device", "no audio link with a volume; setting it on the device")
                }
                Err(e) => tracing::warn!(target: "device", "set the audio link's volume: {e}"),
            }
        }
        let max = self.with_device(|dev| dev.set_volume(level))?;
        Ok(audiovek::Volume { level, max })
    }

    fn take_changes(&self) -> DeviceChanges {
        let nothing = DeviceChanges::default();
        let Some(mut inner) = self.inner.try_lock() else {
            return nothing;
        };
        let mut settling = std::mem::take(&mut inner.volume_settling);
        let Some(device) = inner.device.as_mut() else {
            return nothing;
        };
        let sent = match device.take_device_changes() {
            Ok(sent) => sent,
            // A broken connection is left for the next command to report.
            Err(e) => {
                tracing::trace!(target: "device", "waiting packets: {e}");
                return nothing;
            }
        };
        let changes = settle_volume(sent, &mut settling, || device.volume());
        inner.volume_settling = settling;
        if changes != nothing {
            tracing::debug!(target: "device", "changed on the device: {changes:?} (sent: {sent:?})");
        }
        changes
    }

    fn now_playing(&self) -> Result<Option<NowPlaying>> {
        use audiovek::AudioState;
        let address = self.inner.lock().address.clone().unwrap_or_default();
        let audio = crate::services::bluetooth::audio_state(&address);
        // This computer streams to the device: its player is the source.
        let player = || {
            crate::services::mpris::current_player()
                .ok()
                .flatten()
                .map(NowPlaying::from_player)
        };
        if audio == Some(AudioState::Playing) {
            if let Some(music) = player() {
                return Ok(Some(music));
            }
        }
        let music = NowPlaying::from_device(self.with_device(|dev| dev.music_status())?);
        // The device knows nothing, but this computer is connected
        // for audio: a paused player here is the likely source.
        if music.is_blank() && audio == Some(AudioState::Idle) {
            if let Some(local) = player() {
                return Ok(Some(local));
            }
        }
        Ok(Some(music))
    }

    fn send_media_key(&self, key: audiovek::MediaKey) -> Result<()> {
        self.with_device(|dev| {
            if matches!(
                key,
                audiovek::MediaKey::Pause | audiovek::MediaKey::PauseOnly
            ) {
                let (device_id, _) = dev.device_id()?;
                // The button already sends play or pause by the state on
                // the screen. Only where the keys themselves are refused
                // is the state read again: on a QC Ultra the key that
                // matches the source's state locks every key.
                if audiovek::profile::is_unsupported(device_id, Feature::PauseKey) {
                    if audiovek::profile::quirk(device_id, |p| p.play_pause_by_state) {
                        return dev.play_pause().map(|_| ());
                    }
                    // Same guard as the CLI: on a QC45 the key never
                    // completes and reaches some sources and not others.
                    return Err(BoseError::InvalidArgument(
                        "pause is refused on this device (QC45: it does not reach every source)"
                            .into(),
                    ));
                }
            }
            dev.send_media_key(key)
        })
    }

    fn set_audio_mode(&self, index: u8) -> Result<DeviceSnapshot> {
        self.set_and_read(|dev| dev.set_audio_mode(index))
    }

    fn save_audio_mode(
        &self,
        slot: Option<u8>,
        mode: &AudioModeSettings,
    ) -> Result<DeviceSnapshot> {
        self.set_and_read(|dev| {
            // Look for the free slot now: the phone's app may have used
            // the one in the last snapshot.
            let index = match slot {
                Some(index) => index,
                None => {
                    let (device_id, _) = dev.device_id()?;
                    // Without the favourites, which a free slot does not
                    // depend on.
                    read_audio_modes(dev, device_id, Availability::Hidden)?
                }
                .free_slot()
                .ok_or_else(|| BoseError::InvalidArgument(NO_FREE_SLOT.into()))?,
            };
            dev.write_audio_mode(index, mode)
        })
    }

    fn delete_audio_mode(&self, index: u8) -> Result<DeviceSnapshot> {
        self.set_and_read(|dev| {
            // The headphones' own button may have switched to it.
            if dev.audio_mode()? == index {
                return Err(BoseError::InvalidArgument(MODE_IN_USE.into()));
            }
            dev.reset_audio_mode(index)
        })
    }

    fn set_audio_mode_favorite(&self, index: u8, favorite: bool) -> Result<DeviceSnapshot> {
        self.set_and_read(|dev| {
            // The write replaces the whole list, so read it now: the
            // phone's app may have changed the one in the last snapshot.
            let current = dev.audio_mode_favorites()?;
            let holds_mode = |slot| Ok(dev.audio_mode_slot(slot)?.mode.is_some());
            match changed_favorites(&current, index, favorite, holds_mode)? {
                Some(changed) => dev.set_audio_mode_favorites(&changed),
                None => Ok(()),
            }
        })
    }

    fn join_party(&self, peer: BdAddr, source: Option<BdAddr>) -> Result<DeviceSnapshot> {
        let source = match source {
            Some(source) => {
                // With another source, the speaker dropped this
                // computer's whole link (control connection included)
                // at the join while this computer had an audio link
                // too; without the audio profiles the link survives.
                let address = self.inner.lock().address.clone().unwrap_or_default();
                drop_audio_profiles(&address);
                source
            }
            None => crate::services::bluetooth::adapter_address()
                .as_deref()
                .and_then(BdAddr::from_canonical)
                .ok_or_else(|| anyhow!("cannot read this computer's Bluetooth address"))?,
        };
        let experimental = self.experimental.load(Ordering::Relaxed);
        self.join_counted(peer, source, |dev| {
            require_party_mode(dev, experimental)?;
            let own = retry_late(|| dev.device_bd_addr())?;
            if peer == source || own == peer {
                // A speaker asked to connect to itself or to the
                // source drops another link.
                return Err(BoseError::InvalidArgument(
                    "the other speaker's address is this speaker's or the source's".into(),
                ));
            }
            Ok(())
        })?;
        self.read_snapshot()
    }

    fn leave_party(&self, peer: BdAddr) -> Result<DeviceSnapshot> {
        let experimental = self.experimental.load(Ordering::Relaxed);
        let address = self.inner.lock().address.clone().unwrap_or_default();
        self.set_and_read(|dev| {
            require_party_mode(dev, experimental)?;
            sessions::join_counter(&address, peer)
                .separate(|| dev.leave_party_confirmed(peer), sessions::warn)
                .map(drop)
        })
    }

    fn set_party_mode(&self, mode: PartyMode) -> Result<DeviceSnapshot> {
        let experimental = self.experimental.load(Ordering::Relaxed);
        let address = self.inner.lock().address.clone().unwrap_or_default();
        self.set_and_read(|dev| {
            require_party_mode(dev, experimental)?;
            switch_party_mode(dev, &address, mode)
        })
    }

    fn swap_stereo(&self, peer: BdAddr, source: Option<BdAddr>) -> Result<DeviceSnapshot> {
        swap::set_stage(Some(SwapStage::Leaving));
        let result = self.run_swap(peer, source);
        swap::set_stage(None);
        result
    }

    fn restart_audio_stream(&self) -> Result<bool> {
        let address = self
            .inner
            .lock()
            .address
            .clone()
            .ok_or_else(|| anyhow!("no device address; connect first"))?;
        crate::services::audio::restart_stream(&address)
    }

    fn set_experimental(&self, on: bool) {
        self.experimental.store(on, Ordering::Relaxed);
    }
}

/// Wait after dropping this computer's audio profiles, before a join.
const PROFILE_DROP_SETTLE: Duration = Duration::from_secs(2);

/// Ask BlueZ to disconnect this computer's audio profiles from the
/// speaker at `address`, and wait [`PROFILE_DROP_SETTLE`] when it
/// accepted any request, which it does even with no profile connected.
/// No failure reaches the caller, which goes on without the drop.
fn drop_audio_profiles(address: &str) {
    match crate::services::bluetooth::disconnect_audio_profiles(address) {
        Ok(0) => {}
        Ok(n) => {
            tracing::info!(target: "party", "asked BlueZ to disconnect {n} audio profiles of {address}");
            std::thread::sleep(PROFILE_DROP_SETTLE);
        }
        Err(e) => tracing::warn!(target: "party", "drop the audio profiles of {address}: {e}"),
    }
}

impl RealService {
    /// Once `check` passes, ask the speaker in use to join `peer`, with
    /// the music from `source`, and count the places that takes on both
    /// ([`JoinError::NoPlaces`] when one lacks them).
    fn join_counted(
        &self,
        peer: BdAddr,
        source: BdAddr,
        check: impl FnOnce(&mut BoseDevice) -> BoseResult<()>,
    ) -> Result<()> {
        let address = self.inner.lock().address.clone().unwrap_or_default();
        let mut join_sent = false;
        let result = self.with_device(|dev| {
            check(dev)?;
            device_error(sessions::join_counter(&address, peer).join(
                true,
                |sent| {
                    let result = dev.join_party_tracked(peer, source, sent);
                    join_sent = *sent;
                    result
                },
                sessions::warn,
            ))
        });
        // Also when it failed; `with_device` held the lock until here.
        if join_sent {
            self.inner.lock().join_asked = true;
        }
        result??;
        Ok(())
    }

    /// The steps of [`DeviceService::swap_stereo`], in the order that
    /// worked on two SoundLink Color II (firmware 4.0.1) with this
    /// computer and with a phone as the source.
    fn run_swap(&self, peer: BdAddr, source: Option<BdAddr>) -> Result<DeviceSnapshot> {
        let experimental = self.experimental.load(Ordering::Relaxed);
        let old = self
            .inner
            .lock()
            .address
            .clone()
            .ok_or_else(|| anyhow!("no device address; connect first"))?;
        let this_speaker = BdAddr::from_canonical(&old)
            .ok_or_else(|| anyhow!("invalid Bluetooth address: {old}"))?;
        let new = crate::i18n::format_address(peer);
        let computer = crate::services::bluetooth::adapter_address()
            .as_deref()
            .and_then(BdAddr::from_canonical)
            .ok_or_else(|| anyhow!("cannot read this computer's Bluetooth address"))?;
        tracing::info!(target: "party", "swapping left and right: {old} joins {new}");

        // Over the connection open now: a speaker that plays a phone's
        // music in party mode accepts no new connection. Refused when the
        // session count says that the join below would be.
        swap::set_stage(Some(SwapStage::Leaving));
        separated_to_swap(self.with_device(|dev| {
            require_party_mode(dev, experimental)?;
            device_error(
                sessions::join_counter(&old, peer)
                    .separate_to_swap(|| dev.leave_party_confirmed(peer), sessions::warn),
            )
        }))?;
        std::thread::sleep(swap::AFTER_LEAVE);

        swap::set_stage(Some(SwapStage::Moving));
        if let Some(phone) = source {
            // The speaker enters pairing mode by itself once it has
            // no source left.
            self.with_device(|dev| dev.disconnect_device(phone))
                .map_err(|e| e.context(format!("disconnect the phone from {old}")))?;
        }
        // The speaker that joins must have no link to this computer.
        {
            let mut inner = self.inner.lock();
            inner.device = None;
            inner.address = Some(new.clone());
        }
        std::thread::sleep(swap::LINK_SETTLE);
        if let Err(e) = crate::services::bluetooth::disconnect_device(&old) {
            tracing::warn!(target: "party", "disconnect {old}: {e}");
        }
        let moved = |e: anyhow::Error| e.context(MovedTo(new.clone()));
        self.move_source(&new, source).map_err(moved)?;
        self.wait_quiet(&new, source).map_err(moved)?;

        swap::set_stage(Some(SwapStage::Joining));
        if source.is_some() {
            // A precaution: `move_source` dropped this computer's audio
            // about a minute ago, and the speaker or the system could
            // have connected it again since then. With this computer as
            // the source, the speaker needs that link.
            drop_audio_profiles(&new);
        }
        let source_address = source.unwrap_or(computer);
        self.join_counted(this_speaker, source_address, |dev| {
            require_party_mode(dev, experimental)
        })
        .map_err(|e| moved(e.context(format!("join {old} to {new}"))))?;

        let total = swap::SETTLE_BEFORE_STEREO.as_secs() as u32;
        for left in (1..=total).rev() {
            swap::set_stage(Some(SwapStage::Settling(left)));
            std::thread::sleep(Duration::from_secs(1));
        }
        swap::set_stage(Some(SwapStage::Stereo));
        self.with_device(|dev| switch_party_mode(dev, &new, PartyMode::Stereo))
            .map_err(|e| moved(e.context("switch to stereo mode")))?;
        tracing::info!(target: "party", "swapped: {new} plays the left channel, {old} the right");
        self.read_snapshot().map_err(moved)
    }

    /// Give the speaker at `new` the music source and open the control
    /// connection to it.
    fn move_source(&self, new: &str, source: Option<BdAddr>) -> Result<()> {
        use crate::services::bluetooth;
        if source.is_none() {
            // This computer's audio link: the speaker that receives
            // the music needs it before the join.
            retry_connect(|| bluetooth::connect_device(new))
                .map_err(|e| e.context(format!("connect this computer's audio to {new}")))?;
            std::thread::sleep(swap::AUDIO_BEFORE_CONTROL);
        }
        retry_connect(|| self.with_device(|dev| dev.device_id()).map(|_| ()))
            .map_err(|e| e.context(format!("open the control connection to {new}")))?;
        let Some(phone) = source else {
            return Ok(());
        };
        // Like a join with a phone as the source: this computer keeps
        // only the control connection. The speaker connects this
        // computer's audio again along with the phone, so drop it
        // once more afterwards.
        drop_audio_profiles(new);
        self.with_device(|dev| dev.connect_device(phone))
            .map_err(|e| {
                e.context(format!(
                    "connect the phone to {new} (it must be paired with both speakers)"
                ))
            })?;
        std::thread::sleep(swap::LINK_SETTLE);
        drop_audio_profiles(new);
        Ok(())
    }

    /// Wait for a minute without audio before the join: on this
    /// computer's audio link to `new` when it is the source (pausing
    /// its players first), else a plain minute.
    fn wait_quiet(&self, new: &str, source: Option<BdAddr>) -> Result<()> {
        use crate::services::audio::{audio_quiet, pause_media_players, watch_audio};
        let total = QUIET_BEFORE_JOIN.as_secs() as u32;
        if source.is_some() {
            for left in (1..=total).rev() {
                swap::set_stage(Some(SwapStage::Quiet(left)));
                std::thread::sleep(Duration::from_secs(1));
            }
            return Ok(());
        }
        let paused = pause_media_players();
        tracing::info!(target: "party", "paused {paused} media players before the join");
        watch_audio(new);
        let started = std::time::Instant::now();
        loop {
            let quiet = audio_quiet(new)
                .and_then(|(_, quiet)| quiet)
                .map_or(0, |q| q.as_secs().min(u64::from(total)) as u32);
            if quiet >= total {
                return Ok(());
            }
            if started.elapsed() >= swap::QUIET_TIMEOUT {
                bail!("this computer's audio link to {new} was not quiet for a minute");
            }
            swap::set_stage(Some(SwapStage::Quiet(total - quiet)));
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

/// Run `connect` until it works, [`swap::CONNECT_ATTEMPTS`] times at
/// most.
fn retry_connect(mut connect: impl FnMut() -> Result<()>) -> Result<()> {
    let mut attempt = 1;
    loop {
        match connect() {
            Err(e) if attempt < swap::CONNECT_ATTEMPTS => {
                tracing::info!(target: "party", "not yet ({attempt}/{}): {e}", swap::CONNECT_ATTEMPTS);
                attempt += 1;
                std::thread::sleep(swap::CONNECT_RETRY);
            }
            result => return result,
        }
    }
}

/// Same guard as the CLI: party-mode commands only on the speakers
/// that have them.
/// Run a getter again when its reply came late (a busy SoundLink
/// Color II in party mode): a getter changes nothing on the device, so
/// it can be sent twice, unlike a setter.
fn retry_late<T>(mut get: impl FnMut() -> BoseResult<T>) -> BoseResult<T> {
    let mut attempt = 1;
    loop {
        match get() {
            Err(e) if is_timeout_error(&e) && attempt < LATE_GETTER_ATTEMPTS => {
                tracing::debug!(target: "device", "late reply, asking again: {e}");
                attempt += 1;
            }
            result => return result,
        }
    }
}

/// How many times [`retry_late`] sends a getter.
const LATE_GETTER_ATTEMPTS: u32 = 3;

fn require_party_mode(dev: &mut BoseDevice, experimental: bool) -> BoseResult<()> {
    let (device_id, _) = retry_late(|| dev.device_id())?;
    if Availability::of(device_id, Feature::PartyMode, experimental).is_shown() {
        Ok(())
    } else {
        Err(BoseError::InvalidArgument(
            "this device does not support party mode (SoundLink Color II only)".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::state::{ProfileName, Profiles};
    use crate::transport::MockSeed;
    use audiovek::VP_ENABLE_BIT;

    use std::sync::mpsc;

    #[test]
    fn a_late_getter_is_asked_again() {
        use std::io::Error;
        let mut calls = 0;
        let got = retry_late(|| {
            calls += 1;
            if calls < 3 {
                Err(BoseError::Io(Error::from_raw_os_error(11)))
            } else {
                Ok(7u8)
            }
        });
        assert_eq!(got.unwrap(), 7);
        // A refusal is not asked again.
        let mut calls = 0;
        let got: BoseResult<u8> = retry_late(|| {
            calls += 1;
            Err(BoseError::AckMismatch)
        });
        assert!(got.is_err());
        assert_eq!(calls, 1);
    }

    #[test]
    fn a_late_reply_keeps_the_connection() {
        use std::io::{Error, ErrorKind};
        // A receive timeout on Linux: EAGAIN (11).
        let late = BoseError::Io(Error::from_raw_os_error(11));
        assert!(!is_transport_error(&late));
        assert!(!is_transport_error(&BoseError::Io(
            ErrorKind::TimedOut.into()
        )));
        // A link that is gone.
        assert!(is_transport_error(&BoseError::Io(
            ErrorKind::ConnectionReset.into()
        )));
        // EHOSTDOWN (112).
        assert!(is_transport_error(&BoseError::Io(
            Error::from_raw_os_error(112)
        )));
        assert!(is_transport_error(&BoseError::Closed));
        // A late reply still fails the snapshot instead of showing
        // the setting as unsupported.
        assert!(optional::<u8>(Err(BoseError::Io(Error::from_raw_os_error(11)))).is_err());
    }

    /// Run `f` on another thread and fail instead of hanging if it
    /// does not return.
    fn within_timeout<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(Duration::from_secs(5))
            .expect("call did not return: deadlock?")
    }

    fn mock_service() -> MockService {
        mock_service_with(MockSeed::default(), MockScenario::Connected)
    }

    fn mock_service_with(seed: MockSeed, scenario: MockScenario) -> MockService {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let (handle, ticker) = rt.block_on(async { transport::spawn(Some(seed), None) });
        drop(ticker);
        MockService::with_scenario(handle, scenario)
    }

    /// Every mock setter used to call `snapshot()` (a read lock)
    /// while holding the write lock, which deadlocks on
    /// `parking_lot::RwLock` and froze the GUI on the first change.
    #[test]
    fn mock_setters_return_instead_of_deadlocking() {
        let svc = mock_service();
        within_timeout(move || {
            svc.set_auto_off(AutoOffWire::Min20).expect("auto-off");
            svc.set_noise_cancelling(NoiseCancelling::Low).expect("nc");
            svc.set_self_voice(SelfVoice::High).expect("self-voice");
            svc.set_language(PromptLanguage::Es, true)
                .expect("language");
            svc.set_voice_prompts(false).expect("voice prompts");
            svc.set_name("Desk").expect("name");
            // Clamped to the top of the simulated QC35 II scale.
            assert_eq!(
                svc.set_volume(30).expect("volume"),
                audiovek::Volume { level: 25, max: 25 }
            );
            svc.connect(transport::demo::DEVICE).expect("connect");
            let snap = svc.refresh().expect("refresh");
            assert_eq!(snap.status.minutes, Some(AutoOffWire::Min20 as u16));
            assert_eq!(snap.name, "Desk");
            // Clamped to the top of the simulated QC35 II scale.
            assert_eq!(snap.volume, Some(audiovek::Volume { level: 25, max: 25 }));
        });
    }

    /// The simulated QC35 II starts on the voice assistant and takes
    /// only the actions its app offers.
    #[test]
    fn mock_shortcut_takes_only_the_device_actions() {
        let svc = mock_service();
        within_timeout(move || {
            assert_eq!(
                svc.snapshot().shortcut,
                Some(ShortcutAction::VoiceAssistant)
            );
            let snap = svc
                .set_shortcut(ShortcutAction::NoiseCancelling)
                .expect("shortcut");
            assert_eq!(snap.shortcut, Some(ShortcutAction::NoiseCancelling));
            assert!(svc.set_shortcut(ShortcutAction::Spotify).is_err());
        });
    }

    #[test]
    fn mock_voice_prompts_keep_the_language() {
        let svc = mock_service();
        within_timeout(move || {
            svc.set_language(PromptLanguage::Es, true)
                .expect("language");
            let snap = svc.set_voice_prompts(false).expect("voice prompts");
            // `PromptLanguage` values carry the voice-prompts bit.
            assert_eq!(
                snap.status.language,
                PromptLanguage::Es as u8 & !VP_ENABLE_BIT
            );
        });
    }

    #[test]
    fn the_simulated_device_reports_the_profile_it_was_given() {
        let svc = mock_service();
        within_timeout(move || {
            assert_eq!(Profiles::in_use(&svc.snapshot().status), None);
            for name in ProfileName::ALL {
                let snap = svc.apply_settings(Profiles::resolve(name)).expect("apply");
                assert_eq!(Profiles::in_use(&snap.status), Some(name));
            }
            // One setting changed by hand: no profile.
            let snap = svc.set_noise_cancelling(NoiseCancelling::Off).expect("nc");
            assert_eq!(Profiles::in_use(&snap.status), None);
        });
    }

    #[test]
    fn a_profile_needs_noise_cancelling_levels_and_an_answer() {
        let refused = |seed, scenario| {
            let svc = mock_service_with(seed, scenario);
            let before = svc.snapshot();
            let result = svc.apply_settings(Profiles::resolve(ProfileName::Focus));
            assert_eq!(svc.snapshot(), before, "nothing changed");
            result.expect_err("refused").to_string()
        };
        let no_levels = "this device does not have noise cancelling";
        let speaker = refused(MockSeed::speaker(), MockScenario::Speaker);
        assert_eq!(speaker, no_levels);
        let qc_ultra = refused(MockSeed::qc_ultra(), MockScenario::QcUltra);
        assert_eq!(qc_ultra, no_levels);
        let failing = refused(MockSeed::default(), MockScenario::Failing);
        assert_eq!(failing, transport::NO_ANSWER);
    }

    #[test]
    fn a_profile_stops_at_the_first_setting_that_fails() {
        // The simulated headset starts with High, prompts on and never.
        let focus = Profiles::resolve(ProfileName::Focus);
        for (answers, voice_prompts, auto_off) in [
            (1, true, AutoOffWire::Never),
            (2, false, AutoOffWire::Never),
            (3, false, AutoOffWire::Min20),
        ] {
            let svc = mock_service();
            svc.handle.write().answers_left = Some(answers);
            let error = svc.apply_settings(focus).expect_err("no answer");
            // The three were accepted: only the read failed.
            assert_eq!(error.is::<SettingsAccepted>(), answers == 3);
            assert_eq!(
                ProfileSettings::from_status(&svc.snapshot().status),
                Some(ProfileSettings {
                    voice_prompts,
                    auto_off,
                    ..focus
                })
            );
        }
    }

    #[test]
    fn mock_scenarios_list_their_devices() {
        let svc = mock_service();
        let devices = svc.known_devices().expect("devices");
        assert_eq!(devices.len(), 2);
        assert!(devices[0].connected && !devices[1].connected);
        assert!(svc.connect(transport::demo::SPEAKER).is_err());

        let (handle, scenario) = (svc.handle.clone(), MockScenario::NoDevices);
        let empty = MockService::with_scenario(handle, scenario);
        assert!(empty.known_devices().expect("devices").is_empty());
        assert!(empty.connect(transport::demo::DEVICE).is_err());

        assert_eq!(
            MockScenario::from_env_value("1"),
            Some(MockScenario::Connected)
        );
        assert_eq!(MockScenario::from_env_value("0"), None);
    }

    #[test]
    fn the_simulated_headset_can_report_no_volume() {
        let scenario = MockScenario::from_env_value("no-volume").expect("a scenario");
        let seed = MockSeed {
            volume: None,
            ..MockSeed::default()
        };
        let svc = mock_service_with(seed, scenario);
        assert!(svc.known_devices().expect("devices")[0].connected);
        assert_eq!(svc.refresh().expect("refresh").volume, None);
        assert!(svc.set_volume(5).is_err());
        assert_eq!(svc.refresh().expect("refresh").volume, None);
        // The other simulated devices report one, each on its scale.
        for (seed, max) in [
            (MockSeed::default(), 25),
            (MockSeed::speaker(), 25),
            (MockSeed::qc_ultra(), 31),
            (MockSeed::qc_headphones_2nd_gen(), 31),
        ] {
            let svc = mock_service_with(seed, MockScenario::Connected);
            assert_eq!(
                svc.refresh().expect("refresh").volume,
                Some(audiovek::Volume { level: 12, max })
            );
            let loudest = svc.set_volume(100).expect("volume");
            assert_eq!(loudest, audiovek::Volume { level: max, max });
        }
    }

    #[test]
    fn the_simulated_qc_headphones_2nd_gen_have_their_own_audio_modes() {
        use audiovek::ImmersiveAudio;
        let scenario = MockScenario::from_env_value("qc-headphones-2nd-gen").expect("a scenario");
        assert_eq!(scenario, MockScenario::QcHeadphones2ndGen);
        let svc = mock_service_with(MockSeed::qc_headphones_2nd_gen(), scenario);
        assert!(svc.known_devices().expect("devices")[0].connected);
        let snap = svc.connect(transport::demo::DEVICE).expect("connect");
        assert_eq!(snap.device_id, 0x4083);
        transport::validate_name(&snap.name).expect("a name the headphones store");

        let modes = snap.audio_modes.expect("audio modes");
        assert_eq!(modes.slots.len(), 11);
        let (built_in, free) = modes.slots.split_at(4);
        let expected = [
            ("Quiet", 0x01, 10, ImmersiveAudio::Off),
            ("Aware", 0x02, 0, ImmersiveAudio::Off),
            ("Immersion", 0x22, 10, ImmersiveAudio::Motion),
            ("Cinema", 0x24, 10, ImmersiveAudio::Still),
        ];
        for (slot, (name, prompt, noise_cancelling, immersive_audio)) in
            built_in.iter().zip(expected)
        {
            assert!(!slot.editable, "{name}");
            let settings = AudioModeSettings {
                name: name.to_owned(),
                prompt: [0, prompt],
                noise_cancelling,
                immersive_audio,
                wind_block: false,
            };
            assert_eq!(slot.mode, Some(settings));
        }
        assert!(free.iter().all(|slot| slot.editable && slot.mode.is_none()));
        let favorites = modes.favorites.expect("favourites");
        assert_eq!(favorites.slot_count, 11);
        assert_eq!(favorites.iter().collect::<Vec<_>>(), [0, 1, 2]);
    }

    #[test]
    fn the_simulated_qc_headphones_2nd_gen_store_seven_custom_modes() {
        let svc = mock_service_with(
            MockSeed::qc_headphones_2nd_gen(),
            MockScenario::QcHeadphones2ndGen,
        );
        let mode = |slot| AudioModeSettings {
            name: format!("Mode {slot}"),
            prompt: [0, 0],
            noise_cancelling: 7,
            immersive_audio: audiovek::ImmersiveAudio::Off,
            wind_block: false,
        };
        let saved = |snap: DeviceSnapshot, slot: u8| {
            let modes = snap.audio_modes.expect("audio modes");
            assert_eq!(modes.slots[usize::from(slot)].mode, Some(mode(slot)));
            modes
        };
        // The last slot first, then the free ones in their order.
        let snap = svc.save_audio_mode(Some(10), &mode(10)).expect("slot 10");
        assert_eq!(saved(snap, 10).free_slot(), Some(4));
        for slot in 4..10 {
            let snap = svc.save_audio_mode(None, &mode(slot)).expect("a free slot");
            let next = (slot < 9).then_some(slot + 1);
            assert_eq!(saved(snap, slot).free_slot(), next);
        }
        let full = svc.save_audio_mode(None, &mode(11)).expect_err("no slot");
        assert_eq!(full.to_string(), NO_FREE_SLOT);
        // It is a slot like the others.
        let snap = svc.set_audio_mode(10).expect("switch to slot 10");
        assert_eq!(snap.audio_modes.expect("audio modes").current, 10);
        svc.set_audio_mode(0).expect("switch to Quiet");

        // Stars on Cinema and on the last slot, whose mode takes its own
        // away.
        let stars = |snap: Result<DeviceSnapshot>| {
            let modes = snap.expect("answer").audio_modes.expect("audio modes");
            let favorites = modes.favorites.expect("favourites");
            favorites.iter().collect::<Vec<_>>()
        };
        assert_eq!(stars(svc.set_audio_mode_favorite(3, true)), [0, 1, 2, 3]);
        let last = svc.set_audio_mode_favorite(10, true);
        assert_eq!(stars(last), [0, 1, 2, 3, 10]);
        assert_eq!(stars(svc.delete_audio_mode(10)), [0, 1, 2, 3]);
        assert!(svc.delete_audio_mode(3).is_err(), "Cinema is built in");
    }

    #[test]
    fn the_simulated_speaker_refuses_its_last_session_and_resets() {
        let _alone = sessions::RESET_TEST
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let handle = mock_service().handle.clone();
        let svc = MockService::with_scenario(handle, MockScenario::Speaker);
        let left = |svc: &MockService| {
            let snapshot = svc.connect(transport::demo::DEVICE).expect("connect");
            snapshot.sessions.and_then(|s| s.left())
        };
        // 12 places used, then 2 for each connection.
        assert_eq!(left(&svc), Some(2));
        assert_eq!(left(&svc), Some(1));
        assert_eq!(left(&svc), Some(0));
        let refused = svc
            .connect(transport::demo::DEVICE)
            .expect_err("the last session");
        assert!(matches!(
            refused.downcast_ref::<OpenError>(),
            Some(OpenError::NoSessionsLeft)
        ));
        svc.allow_last_session();
        assert_eq!(left(&svc), Some(0));

        sessions::begin();
        let end = svc.reset_sessions().expect("reset");
        assert_eq!(
            end,
            ResetEnd {
                left: 0,
                predicted: Some(0),
                saved: true
            }
        );
        assert_eq!(sessions::state(), Some(ResetState::Done(Ok(end))));
        assert_eq!(svc.snapshot().sessions.and_then(|s| s.used), Some(0));
    }

    #[test]
    fn real_service_disconnect_forgets_the_address() {
        let svc = RealService::new();
        svc.disconnect();
        let err = svc.refresh().expect_err("no address after disconnect");
        assert!(err.to_string().contains("connect first"), "{err}");
    }

    #[test]
    fn real_service_needs_an_address_before_any_call() {
        let svc = RealService::new();
        let err = svc.refresh().expect_err("no address yet");
        assert!(err.to_string().contains("connect first"), "{err}");
    }

    /// Without an address nothing opens, so no mode is read and no join is
    /// sent.
    #[test]
    fn only_a_join_sent_and_a_mode_read_change_the_join_asked() {
        let svc = RealService::new();
        let peer = BdAddr::from_canonical(transport::demo::SPEAKER).expect("an address");
        svc.join_counted(peer, BdAddr::ANY, |_| Ok(()))
            .expect_err("no address yet");
        assert!(!svc.inner.lock().join_asked, "the join was not sent");
        svc.inner.lock().join_asked = true;
        svc.refresh().expect_err("no address yet");
        assert!(svc.inner.lock().join_asked, "no mode was read");
    }

    #[test]
    fn a_swap_refused_by_the_count_does_not_read_as_a_failed_separation() {
        let peer = BdAddr::from_canonical(transport::demo::SPEAKER).expect("an address");
        let refused = device_error(Err(JoinError::NoPlaces(vec![peer]))).expect("a refusal");
        let error = separated_to_swap(Ok(refused)).expect_err("refused");
        let text = format!("{error:#}");
        assert!(
            text.starts_with("refused before separating the speakers: by the session count"),
            "{text}"
        );
        // The window finds the speakers in it.
        assert!(matches!(
            error.downcast_ref(),
            Some(JoinError::NoPlaces(speakers)) if *speakers == [peer]
        ));

        let failed = separated_to_swap(Err(BoseError::Closed.into())).expect_err("failed");
        assert!(format!("{failed:#}").starts_with("separate the speakers: "));
        separated_to_swap(Ok(Ok(false))).expect("not confirmed is no error");
    }

    #[test]
    fn real_service_rejects_a_malformed_address_without_io() {
        let svc = RealService::new();
        let err = svc.connect("not-an-address").expect_err("malformed");
        assert!(
            err.to_string().contains("invalid Bluetooth address"),
            "{err}"
        );
    }

    #[test]
    fn only_socket_failures_close_the_connection() {
        assert!(is_transport_error(&BoseError::Closed));
        assert!(is_transport_error(&BoseError::ShortRead {
            expected: 4,
            actual: 0
        }));
        assert!(!is_transport_error(&BoseError::AckMismatch));
        assert!(!is_transport_error(&BoseError::InvalidArgument("x".into())));
    }

    #[test]
    fn a_noise_cancelling_level_leaves_the_settling_of_the_volume_alone() {
        let volume = |level| audiovek::Volume { level, max: 100 };
        let sent = |volume, noise_cancelling| {
            let mut sent = DeviceChanges::default();
            sent.volume = volume;
            sent.noise_cancelling = noise_cancelling;
            sent
        };
        let low = Some(NoiseCancelling::Low);
        let not_read = || -> BoseResult<audiovek::Volume> { panic!("the volume was read") };

        // Alone, it does not start the read.
        let mut settling = false;
        let got = settle_volume(sent(None, low), &mut settling, not_read);
        assert_eq!((got, settling), (sent(None, low), false));

        // A volume does, once its changes stop.
        let got = settle_volume(sent(Some(volume(17)), low), &mut settling, not_read);
        assert_eq!((got, settling), (sent(Some(volume(17)), low), true));
        let got = settle_volume(sent(Some(volume(18)), None), &mut settling, not_read);
        assert_eq!((got, settling), (sent(Some(volume(18)), None), true));

        // A level that comes when the read is due does not cancel it,
        // and a read that fails does not lose the level.
        let got = settle_volume(sent(None, low), &mut settling, || Ok(volume(16)));
        assert_eq!((got, settling), (sent(Some(volume(16)), low), false));
        let mut settling = true;
        let got = settle_volume(sent(None, low), &mut settling, || Err(BoseError::Closed));
        assert_eq!((got, settling), (sent(None, low), false));
    }

    #[test]
    fn optional_getters_hide_device_refusals_but_not_transport_errors() {
        assert_eq!(optional::<u8>(Err(BoseError::AckMismatch)).unwrap(), None);
        assert!(optional::<u8>(Err(BoseError::Closed)).is_err());
        assert_eq!(optional(Ok(7u8)).unwrap(), Some(7));
    }

    #[test]
    fn untested_features_show_only_with_the_preference() {
        // QC45: self voice tested, party mode untested, the pause key
        // refused.
        let of = |feature, on| Availability::of(0x4039, feature, on);
        assert_eq!(of(Feature::SelfVoice, false), Availability::Shown);
        assert_eq!(of(Feature::SelfVoice, true), Availability::Shown);
        assert_eq!(of(Feature::PartyMode, false), Availability::Hidden);
        assert_eq!(of(Feature::PartyMode, true), Availability::Experimental);
        assert_eq!(of(Feature::PauseKey, true), Availability::Hidden);
        // Its untested noise cancelling fills the "Experimental" group.
        assert!(!capability_for(0x4039, false).has_experimental_group());
        assert!(capability_for(0x4039, true).has_experimental_group());
        // QC Ultra Headphones: everything is tested, nothing is added.
        assert_eq!(capability_for(0x4066, true), capability_for(0x4066, false));
        // An unknown product: everything is untested.
        assert_eq!(
            Availability::of(0xffff, Feature::NoiseCancelling, true),
            Availability::Experimental
        );
    }

    #[test]
    fn the_preference_shows_and_reads_the_untested_features() {
        // Nobody has tested the party mode of the simulated QC45, nor
        // its custom audio modes.
        let seed = MockSeed {
            device_id: 0x4039,
            ..MockSeed::default()
        };
        let svc = mock_service_with(seed, MockScenario::Connected);
        let before = svc.refresh().expect("refresh");
        assert_eq!(before.capabilities.party_mode, Availability::Hidden);
        assert!(!before.capabilities.has_experimental_group());
        assert_eq!(before.party_mode, None);
        assert_eq!(before.audio_modes, None);
        assert!(svc.join_party(BdAddr::ANY, None).is_err());

        svc.set_experimental(true);
        let after = svc.refresh().expect("refresh");
        assert_eq!(after.capabilities.party_mode, Availability::Experimental);
        assert_eq!(after.capabilities.audio_modes, Availability::Experimental);
        assert_eq!(after.capabilities.self_voice, Availability::Shown);
        assert!(after.party_mode.is_some());
        assert!(after.audio_modes.is_some());
        assert!(svc.join_party(BdAddr::ANY, None).is_ok());
        // Party mode keeps its own group: it alone adds no empty
        // "Experimental" group.
        let only_party = Capability {
            party_mode: Availability::Experimental,
            ..capability_for(0x4020, true)
        };
        assert!(!only_party.has_experimental_group());
    }

    #[test]
    fn the_preference_adds_nothing_to_a_qc35_ii() {
        // It answers the party mode (`04 0b`) with ERROR `01` and the
        // audio modes (block `1f`) with ERROR `03`.
        let svc = mock_service();
        let before = svc.refresh().expect("refresh");
        svc.set_experimental(true);
        let after = svc.refresh().expect("refresh");
        assert_eq!(after.capabilities, before.capabilities);
        assert_eq!(after.capabilities.party_mode, Availability::Hidden);
        assert_eq!(after.capabilities.audio_modes, Availability::Hidden);
        assert_eq!(after.capabilities.self_voice, Availability::Shown);
        assert!(!after.capabilities.has_experimental_group());
        assert_eq!(after.party_mode, None);
        assert_eq!(after.audio_modes, None);
        assert!(svc.join_party(BdAddr::ANY, None).is_err());
    }

    #[test]
    fn only_products_with_favourite_audio_modes_show_them() {
        let of = |device_id, on| capability_for(device_id, on).audio_mode_favorites;
        // QC Ultra Headphones, QuietComfort Headphones (2nd Gen).
        assert_eq!(of(0x4066, false), Availability::Shown);
        assert_eq!(of(0x4083, false), Availability::Shown);
        // The QC45 has audio modes, but nobody has tested its
        // favourites. They add no "Experimental" group of their own.
        assert_eq!(of(0x4039, false), Availability::Hidden);
        assert_eq!(of(0x4039, true), Availability::Experimental);
        let only_favorites = Capability {
            audio_mode_favorites: Availability::Experimental,
            ..capability_for(0x4066, false)
        };
        assert!(!only_favorites.has_experimental_group());
        // QC35 II and SoundLink Color II: no audio modes at all.
        for device_id in [0x4020, 0x400d] {
            assert_eq!(of(device_id, false), Availability::Hidden);
            assert_eq!(of(device_id, true), Availability::Hidden);
        }

        let svc = mock_service_with(MockSeed::speaker(), MockScenario::Speaker);
        svc.set_experimental(true);
        assert_eq!(svc.snapshot().audio_modes, None);

        // Audio modes without an answer about the favourites.
        let svc = mock_service_with(MockSeed::qc_ultra(), MockScenario::QcUltra);
        svc.handle.write().audio_modes.favorites = None;
        let modes = svc.snapshot().audio_modes.expect("audio modes");
        assert!(!modes.is_favorite(0) && !modes.is_required_favorite(0));
        assert!(svc.set_audio_mode_favorite(0, false).is_err());
    }

    fn favorites(mask: u16) -> AudioModeFavorites {
        AudioModeFavorites {
            slot_count: 10,
            mask,
        }
    }

    /// [`changed_favorites`] on a device with modes in slots 0 to 3, and
    /// the slots it asked about.
    fn change(mask: u16, slot: u8, favorite: bool) -> (BoseResult<Option<u16>>, Vec<u8>) {
        let mut asked = Vec::new();
        let changed = changed_favorites(&favorites(mask), slot, favorite, |slot| {
            asked.push(slot);
            Ok(slot < 4)
        });
        let changed = changed.map(|favorites| {
            favorites.map(|favorites| {
                assert_eq!(favorites.slot_count, 10);
                favorites.mask
            })
        });
        (changed, asked)
    }

    #[test]
    fn a_star_changes_one_bit_of_the_list() {
        let (added, asked) = change(0b0111, 3, true);
        assert_eq!(added.unwrap(), Some(0b1111));
        assert!(asked.is_empty(), "a new star asks nothing");
        // The first two favourites left hold a mode: no need to ask
        // about the third one.
        let (removed, asked) = change(0b1111, 0, false);
        assert_eq!(removed.unwrap(), Some(0b1110));
        assert_eq!(asked, [1, 2]);
        // Three to two, whichever slot loses its star.
        for (slot, left) in [(0, 0b1010), (1, 0b1001), (3, 0b0011)] {
            assert_eq!(change(0b1011, slot, false).0.unwrap(), Some(left));
        }
        // The favourite free slots 5 and 9 stay.
        let free = 0b10_0010_0000;
        assert_eq!(change(free | 0b01, 1, true).0.unwrap(), Some(free | 0b11));
        let (removed, asked) = change(free | 0b0111, 1, false);
        assert_eq!(removed.unwrap(), Some(free | 0b0101));
        assert_eq!(asked, [0, 2]);
    }

    #[test]
    fn a_short_list_of_favourites_can_grow() {
        // From none, and from one: whether the list is long enough is
        // for the headphones to say.
        for (mask, longer) in [(0b0000, 0b0100), (0b0001, 0b0101)] {
            let (added, asked) = change(mask, 2, true);
            assert_eq!(added.unwrap(), Some(longer));
            assert!(asked.is_empty());
        }
    }

    #[test]
    fn a_star_that_is_already_as_asked_writes_nothing() {
        for (slot, favorite) in [(0, true), (1, false), (9, false)] {
            let (changed, asked) = change(0b0001, slot, favorite);
            assert_eq!(changed.unwrap(), None);
            assert!(asked.is_empty());
        }
    }

    #[test]
    fn two_favourites_keep_their_stars() {
        // Two, in any slots, and one.
        for (mask, slot) in [
            (0b0011, 0),
            (0b0011, 1),
            (0b1100, 2),
            (0b1100, 3),
            (0b0100, 2),
        ] {
            let refused = change(mask, slot, false).0;
            let refused = refused.expect_err("one of two").to_string();
            assert!(refused.contains(TOO_FEW_FAVORITES), "{refused}");
        }
        // Of the favourites left, slots 5 and 9 are free.
        let (refused, asked) = change(0b10_0010_0110, 2, false);
        assert!(refused.is_err());
        assert_eq!(asked, [1, 5, 9]);
        // The star of a free slot follows the same rule.
        assert!(change(0b10_0001, 5, false).0.is_err());
        assert_eq!(change(0b10_0011, 5, false).0.unwrap(), Some(0b0011));
        // Free slots before and between those that hold a mode: it goes
        // on after them, and stops at the second mode.
        let mut asked = Vec::new();
        let changed = changed_favorites(&favorites(0b1111_0101), 0, false, |slot| {
            asked.push(slot);
            Ok(slot == 4 || slot >= 6)
        });
        assert_eq!(changed.unwrap(), Some(favorites(0b1111_0100)));
        assert_eq!(asked, [2, 4, 5, 6]);
    }

    #[test]
    fn a_star_needs_an_answer_and_a_slot_of_the_device() {
        let error = changed_favorites(&favorites(0b111), 0, false, |_| Err(BoseError::Closed));
        assert!(matches!(error, Err(BoseError::Closed)));
        for slot in [10, 15, 16, 255] {
            for favorite in [true, false] {
                let (refused, asked) = change(0b11, slot, favorite);
                assert!(matches!(refused, Err(BoseError::InvalidArgument(_))));
                assert!(asked.is_empty());
            }
        }
        // More slots than the list has bits.
        let too_many = AudioModeFavorites {
            slot_count: 255,
            mask: 0b11,
        };
        let refused = changed_favorites(&too_many, 16, true, |_| Ok(true));
        assert!(matches!(refused, Err(BoseError::InvalidArgument(_))));
    }

    #[test]
    fn two_or_fewer_favourites_that_hold_a_mode_are_required() {
        let svc = mock_service_with(MockSeed::qc_ultra(), MockScenario::QcUltra);
        let mut modes = svc.snapshot().audio_modes.expect("audio modes");
        // Modes in slots 0 to 2, the other seven free.
        let mut required = |mask: Option<u16>| {
            modes.favorites = mask.map(favorites);
            (0..=255)
                .filter(|&slot| modes.is_required_favorite(slot))
                .collect::<Vec<u8>>()
        };
        assert!(required(Some(0b0111)).is_empty());
        // Two, in any slots, and one.
        assert_eq!(required(Some(0b0011)), [0, 1]);
        assert_eq!(required(Some(0b0101)), [0, 2]);
        assert_eq!(required(Some(0b0110)), [1, 2]);
        assert_eq!(required(Some(0b0010)), [1]);
        // Favourite free slots are of no use to the button: they do not
        // count, and they are not required.
        assert_eq!(required(Some(0b10_0010_0110)), [1, 2]);
        assert_eq!(required(Some(0b10_0010)), [1]);
        assert!(required(Some(0b10_0111)).is_empty());
        assert!(required(Some(0b10_0000)).is_empty());
        assert!(required(Some(0)).is_empty());
        assert!(required(None).is_empty());
    }

    /// Whether `error` is ERROR `08` to the request of `function` of
    /// block `1f`.
    fn is_error_08(error: &BoseError, function: u8) -> bool {
        matches!(
            error,
            BoseError::DeviceError { block: 0x1f, function: f, code: 0x08 } if *f == function
        )
    }

    #[test]
    fn the_simulator_refuses_a_list_with_fewer_than_two_favourites() {
        let accept = |mask| accept_favorites(Some(&favorites(mask)), WRITE_FAVORITES);
        for mask in [0b0000, 0b0001, 0b0010, 0b0100, 0b10_0000_0000] {
            let refused = accept(mask).expect_err("too short");
            assert!(is_error_08(&refused, WRITE_FAVORITES), "{refused:?}");
        }
        // The bits of free slots count, as on the real headphones.
        for mask in [0b0011, 0b0110, 0b1001, 0b1_1000, 0b0111] {
            assert!(accept(mask).is_ok(), "{mask:#b}");
        }

        // From none to one, which only the headphones refuse.
        let svc = mock_service_with(MockSeed::qc_ultra(), MockScenario::QcUltra);
        svc.handle.write().audio_modes.favorites = Some(favorites(0));
        let before = svc.snapshot().audio_modes;
        let refused = svc.set_audio_mode_favorite(1, true).expect_err("only one");
        let refused = refused.downcast_ref().expect("the device's error");
        assert!(is_error_08(refused, WRITE_FAVORITES), "{refused:?}");
        assert_eq!(svc.snapshot().audio_modes, before);
        // From one to two.
        svc.handle.write().audio_modes.favorites = Some(favorites(0b0001));
        let after = svc.set_audio_mode_favorite(1, true).expect("two");
        let after = after.audio_modes.expect("audio modes").favorites;
        assert_eq!(after, Some(favorites(0b0011)));
    }

    #[test]
    fn the_simulator_keeps_a_mode_that_is_one_of_two_favourites() {
        let svc = mock_service_with(MockSeed::qc_ultra(), MockScenario::QcUltra);
        let focus = AudioModeSettings {
            name: "Focus".to_owned(),
            prompt: [0, 0],
            noise_cancelling: 7,
            immersive_audio: audiovek::ImmersiveAudio::Off,
            wind_block: false,
        };
        // `Ok` with the list after deleting the mode in slot 3.
        let delete = |mask| {
            svc.save_audio_mode(Some(3), &focus).expect("create");
            svc.handle.write().audio_modes.favorites = Some(favorites(mask));
            let before = svc.snapshot().audio_modes;
            match svc.delete_audio_mode(3) {
                Ok(after) => {
                    let after = after.audio_modes.expect("audio modes");
                    assert!(after.slots[3].mode.is_none());
                    Ok(after.favorites.expect("favourites").mask)
                }
                Err(refused) => {
                    let refused = refused.downcast::<BoseError>().expect("the device's error");
                    assert_eq!(svc.snapshot().audio_modes, before, "nothing changes");
                    Err(refused)
                }
            }
        };
        for mask in [0b1001, 0b1010, 0b1100, 0b1000] {
            let refused = delete(mask).expect_err("one of two");
            assert!(is_error_08(&refused, DELETE_AUDIO_MODE), "{refused:?}");
        }
        // Three favourites, the last one a free slot in the second list.
        assert_eq!(delete(0b1011).unwrap(), 0b0011);
        assert_eq!(delete(0b1_1001).unwrap(), 0b1_0001);
        // Not a favourite.
        assert_eq!(delete(0b0011).unwrap(), 0b0011);
        assert_eq!(delete(0b0001).unwrap(), 0b0001);
    }

    #[test]
    fn a_marked_star_shows_in_the_copy() {
        let svc = mock_service_with(MockSeed::qc_ultra(), MockScenario::QcUltra);
        let mut modes = svc.snapshot().audio_modes.expect("audio modes");
        modes.mark_favorite(3, true);
        modes.mark_favorite(0, false);
        // Not a slot: nothing to mark, and no overflow.
        modes.mark_favorite(16, true);
        modes.mark_favorite(255, false);
        assert_eq!(modes.favorites, Some(favorites(0b1110)));
    }

    #[test]
    fn an_untested_feature_that_does_not_answer_is_left_unknown() {
        use std::io::{Error, ErrorKind};
        let late = || Err::<u8, _>(BoseError::Io(Error::from(ErrorKind::TimedOut)));
        assert_eq!(
            read_feature(Availability::Experimental, late).unwrap(),
            None
        );
        assert!(read_feature(Availability::Shown, late).is_err());
        assert_eq!(read_feature(Availability::Hidden, late).unwrap(), None);
        assert!(read_feature(Availability::Experimental, || {
            Err::<u8, _>(BoseError::Closed)
        })
        .is_err());
    }
}
