//! The GUI's single source of truth — the `AppModel` and `AppMsg`.
//!
//! We follow the Elm/Relm4 pattern: state lives in the model,
//! messages are dispatched into the `update` function, and the
//! view is a pure projection of the model. Components (the
//! individual widgets) talk to the top-level component via
//! `output` messages so we never lock on shared state.
//!
//! Async work goes through Relm4's `Command::future`, which
//! internally sends the result back as another message. We never
//! block the GTK main loop with a `BoseDevice` call.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use audiovek::{
    AutoOff as AutoOffWire, NoiseCancelling, PromptLanguage, SelfVoice, ShortcutAction,
};
use serde::{Deserialize, Serialize};

use crate::services::bluetooth::PairedBose;
use crate::services::device::{
    Availability, Capability, DeviceService, DeviceSnapshot, MusicSource, NowPlaying,
};
use crate::services::state::{PersistedState, ProfileName, ProfileSettings, Profiles};

/// A line of [`AppModel::log`]. No page shows it, and only an error
/// also goes to the program's own log (`tracing`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp: SystemTime,
    pub level: LogLevel,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogLevel {
    Info,
    Success,
    Warning,
    Error,
}

/// Connection state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    /// No device chosen, or the user disconnected.
    NotStarted,
    /// User picked an address; waiting for `connect` to complete.
    Connecting(String),
    /// Connected; live data is fresh.
    Connected,
    /// Connection attempt failed; show the error inline.
    Error(String),
    /// The connected device stopped answering (switched itself off,
    /// went out of range) and the connection is closed.
    Lost(LostDevice),
}

/// A device whose connection closed while the window showed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LostDevice {
    /// Its address, `AA:BB:CC:DD:EE:FF`.
    pub address: String,
    /// When the connection closed.
    pub since: std::time::Instant,
    /// BlueZ reported the device not connected at some point since
    /// the connection closed.
    pub link_dropped: bool,
    /// Since when BlueZ reports it connected again after that.
    pub link_back_since: Option<std::time::Instant>,
}

/// How long the Bluetooth link must be back before the window opens
/// its control connection again. A SoundLink Color II locked up twice
/// when the control connection opened less than a minute after its
/// audio connected; two minutes after, it connected fine.
pub const RECONNECT_AFTER_LINK_BACK: Duration = Duration::from_secs(120);

/// How long to wait before opening the control connection again when
/// only that connection closed and the Bluetooth link stayed up.
pub const RECONNECT_AFTER_CLOSE: Duration = Duration::from_secs(45);

impl LostDevice {
    pub fn new(address: String) -> Self {
        Self {
            address,
            since: std::time::Instant::now(),
            link_dropped: false,
            link_back_since: None,
        }
    }

    /// Track BlueZ's view of the link; true when it is time to open
    /// the control connection again.
    pub fn observe(&mut self, connected: bool, now: std::time::Instant) -> bool {
        if !connected {
            self.link_dropped = true;
            self.link_back_since = None;
            return false;
        }
        if !self.link_dropped {
            // Only the control connection closed so far; the link may
            // still be going down, so give BlueZ time to notice.
            return now.duration_since(self.since) >= RECONNECT_AFTER_CLOSE;
        }
        let since = *self.link_back_since.get_or_insert(now);
        now.duration_since(since) >= RECONNECT_AFTER_LINK_BACK
    }
}

/// Identifies which page of the main view the user is looking at.
/// We store it as a string so the persisted state file is
/// human-readable; the actual rendering looks up the matching
/// `Page` value via `Page::from_key`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Overview,
    MyBose,
}

impl Page {
    pub const ALL: &'static [Page] = &[Page::Overview, Page::MyBose];

    pub fn key(self) -> &'static str {
        match self {
            Page::Overview => "overview",
            Page::MyBose => "mybose",
        }
    }

    pub fn from_key(key: &str) -> Option<Page> {
        match key {
            "mybose" => Some(Page::MyBose),
            "overview" => Some(Page::Overview),
            _ => Some(Page::Overview),
        }
    }

    /// Name of the page in logs (not translated).
    pub fn title(self) -> &'static str {
        match self {
            Page::Overview => "Overview",
            Page::MyBose => "My Bose devices",
        }
    }

    /// The header bar subtitle, in the desktop language.
    pub fn subtitle(self) -> String {
        match self {
            Page::Overview => crate::t!("page-overview-subtitle"),
            Page::MyBose => crate::t!("page-mybose-subtitle"),
        }
    }
}

/// What the user picked, until the device answers.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    /// The snapshot with the picked values.
    pub snapshot: DeviceSnapshot,
    /// The picked position of the quiet mode's switch.
    pub quiet_mode: bool,
}

/// What choosing a profile or switching the quiet mode does; see
/// [`AppModel::settings_change`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsChange {
    /// The device it is for: the window can move to another one before
    /// this one answers.
    pub address: String,
    /// The settings to apply.
    pub settings: ProfileSettings,
    /// Whether it turns the quiet mode on, or keeps it on; it ends
    /// otherwise.
    pub quiet_mode: bool,
    /// The settings the quiet mode gives back when it ends: the ones kept
    /// already when it was on. `None` for a change that turns it on,
    /// until [`AppModel::keep_before_quiet_mode`], and for one that ends
    /// it.
    pub before_quiet_mode: Option<ProfileSettings>,
    /// This change kept them; they were not there before it.
    pub kept_now: bool,
}

/// Top-level GUI state.
pub struct AppModel {
    /// The Bose device service.
    pub service: Arc<dyn DeviceService>,
    /// The persisted user state (loaded once at startup).
    pub persisted: PersistedState,
    /// The file [`AppModel::save_state`] writes. `None`, as in a new
    /// model, saves nothing: only the window of a real device sets it.
    pub state_path: Option<PathBuf>,
    /// Most recent successful device snapshot (or `None` if not connected).
    pub snapshot: Option<DeviceSnapshot>,
    /// The connection state machine.
    pub connection: ConnectionState,
    /// A party-mode command is waiting for the speaker's answer: the
    /// party controls stay disabled until it arrives.
    pub party_busy: bool,
    /// Why the last party-mode command failed, until the next one.
    pub party_error: Option<String>,
    /// The device to connect to once the current message is done: the
    /// one a stereo swap that failed halfway moved to.
    pub connect_next: Option<String>,
    /// Why the last audio-mode command failed, until the next one.
    pub modes_error: Option<String>,
    /// A command the user gave is waiting for the device's answer:
    /// the controls stay disabled until it arrives.
    pub device_busy: bool,
    /// What the user picked, shown while `device_busy`; see
    /// [`AppModel::shown_snapshot`] and [`AppModel::shown_quiet_mode`].
    pub asked: Option<Asked>,
    /// The last command that failed, for the window to show once.
    pub command_error: Option<String>,
    /// `mpris-proxy` is being started.
    pub avrcp_player_busy: bool,
    /// The window is opening the connection to a lost device again by
    /// itself; if that fails, the device stays lost.
    pub auto_reconnect: Option<String>,
    /// A reset of the session count runs.
    pub sessions_resetting: bool,
    /// The SoundLink Color II whose connection the window refused: its
    /// next session switches it off. The device card offers to connect
    /// anyway.
    pub last_session_refused: Option<String>,
    /// What plays now, and when it was read (to advance the position
    /// shown while it plays).
    pub music: Option<NowPlaying>,
    pub music_read_at: Option<std::time::Instant>,
    /// What the app did, the newest last; past 200 lines the oldest
    /// goes. No page shows it, and only [`AppModel::log_error`] also
    /// writes its line to the program's own log (`tracing`).
    pub log: Vec<LogEntry>,
    /// The last battery readings, for the low-battery notifications.
    pub history: Vec<u8>,
    /// The Bose devices paired with this computer (BlueZ); `None`
    /// until the first read, or when BlueZ is not reachable.
    pub host_devices: Option<Vec<PairedBose>>,
    /// The page the window shows.
    pub current_page: Page,
    /// True when the app runs against the simulated device
    /// (developers only); nothing about it is persisted.
    pub simulator: bool,
}

impl AppModel {
    pub fn new(service: Arc<dyn DeviceService>) -> Self {
        Self {
            service,
            persisted: PersistedState::load(),
            state_path: None,
            snapshot: None,
            connection: ConnectionState::NotStarted,
            party_busy: false,
            party_error: None,
            connect_next: None,
            modes_error: None,
            device_busy: false,
            asked: None,
            command_error: None,
            avrcp_player_busy: false,
            auto_reconnect: None,
            sessions_resetting: false,
            last_session_refused: None,
            music: None,
            music_read_at: None,
            log: vec![LogEntry {
                timestamp: SystemTime::now(),
                level: LogLevel::Info,
                message: "Welcome to AudioVek".into(),
            }],
            history: Vec::new(),
            host_devices: None,
            current_page: Page::Overview,
            simulator: false,
        }
    }

    /// Push a log entry. Use this from the reducer rather than
    /// formatting strings by hand so the log is consistent.
    pub fn log_info<S: Into<String>>(&mut self, s: S) {
        self.log.push(LogEntry {
            timestamp: SystemTime::now(),
            level: LogLevel::Info,
            message: s.into(),
        });
        if self.log.len() > 200 {
            self.log.remove(0);
        }
    }

    pub fn log_success<S: Into<String>>(&mut self, s: S) {
        self.log.push(LogEntry {
            timestamp: SystemTime::now(),
            level: LogLevel::Success,
            message: s.into(),
        });
        if self.log.len() > 200 {
            self.log.remove(0);
        }
    }

    pub fn log_error<S: Into<String>>(&mut self, s: S) {
        let message = s.into();
        tracing::warn!(target: "app", "{message}");
        self.log.push(LogEntry {
            timestamp: SystemTime::now(),
            level: LogLevel::Error,
            message,
        });
        if self.log.len() > 200 {
            self.log.remove(0);
        }
    }

    /// Log a failed command the user gave, and keep it for the window
    /// to show. `command` names it in the log, `what` on screen.
    pub fn command_failed(&mut self, command: &str, what: &str, error: &anyhow::Error) {
        self.log_error(format!("{command}: {error}"));
        self.asked = None;
        self.command_error = Some(crate::t!(
            "command-failed",
            what = what,
            error = error.to_string()
        ));
    }

    /// Save the user state, where it is saved at all.
    pub fn save_state(&self) {
        if let Some(path) = &self.state_path {
            if let Err(e) = self.persisted.save_to(path) {
                tracing::warn!(target: "state", "could not save {}: {e}", path.display());
            }
        }
    }

    /// What the settings show: the values the user picked while the
    /// device has not answered, else what the device reported.
    pub fn shown_snapshot(&self) -> Option<&DeviceSnapshot> {
        let reported = self.snapshot.as_ref()?;
        Some(self.pending().map_or(reported, |asked| &asked.snapshot))
    }

    /// What the user picked and the device has not answered yet.
    fn pending(&self) -> Option<&Asked> {
        self.asked.as_ref().filter(|_| self.device_busy)
    }

    /// The settings the device in use had before the quiet mode; `Some`
    /// exactly while it is on.
    fn before_quiet_mode(&self) -> Option<ProfileSettings> {
        let address = crate::i18n::format_address(self.snapshot.as_ref()?.address);
        self.persisted.before_quiet_mode.get(&address).copied()
    }

    /// Whether the device in use is in quiet mode.
    pub fn quiet_mode(&self) -> bool {
        self.before_quiet_mode().is_some()
    }

    /// Whether the switch of the quiet mode shows it on: the position
    /// the user picked while the device has not answered.
    pub fn shown_quiet_mode(&self) -> bool {
        self.pending()
            .map_or_else(|| self.quiet_mode(), |asked| asked.quiet_mode)
    }

    /// What choosing a profile or switching the quiet mode (`msg`) does
    /// to the device in use. `None` for any other message, without a
    /// device, and for a quiet mode that is already off.
    pub fn settings_change(&self, msg: &AppMsg) -> Option<SettingsChange> {
        let snapshot = self.snapshot.as_ref()?;
        let before = self.before_quiet_mode();
        let (settings, quiet_mode) = match msg {
            AppMsg::ApplyProfile(profile) => (Profiles::resolve(*profile), false),
            AppMsg::SetQuietMode(true) => (Profiles::resolve(ProfileName::Quiet), true),
            AppMsg::SetQuietMode(false) => (before?, false),
            _ => return None,
        };
        Some(SettingsChange {
            address: crate::i18n::format_address(snapshot.address),
            settings,
            quiet_mode,
            // Already on: they stay as they are.
            before_quiet_mode: before.filter(|_| quiet_mode),
            kept_now: false,
        })
    }

    /// Whether the switch of the quiet mode can be used: to turn it off,
    /// or on when the device reported the settings to give back.
    pub fn can_switch_quiet_mode(&self) -> bool {
        self.quiet_mode()
            || self
                .snapshot
                .as_ref()
                .is_some_and(|s| ProfileSettings::from_status(&s.status).is_some())
    }

    /// Keep `before` as the settings the quiet mode of the device at
    /// `address` gives back, or forget them (`None`), and save that.
    fn set_before_quiet_mode(&mut self, address: String, before: Option<ProfileSettings>) {
        let saved = &mut self.persisted.before_quiet_mode;
        let old = match before {
            Some(before) => saved.insert(address, before),
            None => saved.remove(&address),
        };
        if old != before {
            self.save_state();
        }
    }

    /// `change` is about to turn the quiet mode on, and `before` was just
    /// read from its device: keep and save them, so that the app can
    /// close at any moment once the device changes. Returns the change
    /// to send.
    pub fn keep_before_quiet_mode(
        &mut self,
        mut change: SettingsChange,
        before: ProfileSettings,
    ) -> SettingsChange {
        self.set_before_quiet_mode(change.address.clone(), Some(before));
        change.before_quiet_mode = Some(before);
        change.kept_now = true;
        change
    }

    /// The device accepted `change`.
    pub fn accept_change(&mut self, change: SettingsChange) {
        self.set_before_quiet_mode(change.address, change.before_quiet_mode);
    }

    /// `change` failed, and the device can have changed some of the
    /// settings before that: the way back stays, and
    /// [`AppModel::check_quiet_mode`] ends the quiet mode if the device
    /// changed nothing. It goes only when this change kept it and was
    /// applying those same settings: nothing could be lost, so the quiet
    /// mode stays off.
    pub fn change_failed(&mut self, change: SettingsChange) {
        if change.kept_now && change.before_quiet_mode == Some(change.settings) {
            self.set_before_quiet_mode(change.address, None);
        }
    }

    /// The snapshot was just read from the device: the quiet mode is
    /// over when it has the settings from before again. The ones of the
    /// Quiet profile say nothing, the device has them while it is on.
    pub fn check_quiet_mode(&mut self) {
        let Some((snapshot, before)) = self.snapshot.as_ref().zip(self.before_quiet_mode()) else {
            return;
        };
        if before != Profiles::resolve(ProfileName::Quiet)
            && ProfileSettings::from_status(&snapshot.status) == Some(before)
        {
            let address = crate::i18n::format_address(snapshot.address);
            self.set_before_quiet_mode(address, None);
        }
    }

    /// Keep the value behind `msg` on screen until the device answers.
    pub fn ask(&mut self, msg: &AppMsg) {
        let quiet_mode = self.quiet_mode();
        let change = self.settings_change(msg);
        let pending = self.asked.take().filter(|_| self.device_busy);
        let reported = || {
            let snapshot = self.snapshot.clone()?;
            Some(Asked {
                snapshot,
                quiet_mode,
            })
        };
        let Some(mut picked) = pending.or_else(reported) else {
            return;
        };
        let asked = &mut picked.snapshot;
        let status = &mut asked.status;
        match msg {
            AppMsg::ApplyProfile(_) | AppMsg::SetQuietMode(_) => {
                if let Some(change) = change {
                    change.settings.write_to(status);
                    picked.quiet_mode = change.quiet_mode;
                }
            }
            AppMsg::SetNoiseCancelling(level) => status.level = *level,
            AppMsg::SetAutoOff(minutes) => status.minutes = Some(*minutes as u16),
            AppMsg::SetVoicePrompts(true) => status.language |= audiovek::VP_ENABLE_BIT,
            AppMsg::SetVoicePrompts(false) => status.language &= !audiovek::VP_ENABLE_BIT,
            AppMsg::SetLanguage { language, .. } => {
                // The low 5 bits are the language; the rest are flags.
                status.language = (status.language & !0x1f) | (*language as u8 & 0x1f);
            }
            AppMsg::SetSelfVoice(level) => asked.self_voice = Some(*level),
            AppMsg::SetShortcut(action) => asked.shortcut = Some(*action),
            AppMsg::SetPairing(on) => asked.pairing = Some(*on),
            AppMsg::SetName(name) => asked.name.clone_from(name),
            AppMsg::SetAudioMode(slot) => {
                if let Some(modes) = asked.audio_modes.as_mut() {
                    modes.current = *slot;
                }
            }
            AppMsg::SetAudioModeFavorite { slot, favorite } => {
                if let Some(modes) = asked.audio_modes.as_mut() {
                    modes.mark_favorite(*slot, *favorite);
                }
            }
            _ => {}
        }
        self.asked = Some(picked);
    }

    /// The address the GUI is connected or connecting to.
    pub fn active_address(&self) -> Option<String> {
        match &self.connection {
            ConnectionState::Connecting(address) => Some(address.clone()),
            ConnectionState::Connected => self
                .snapshot
                .as_ref()
                .map(|s| crate::i18n::format_address(s.address)),
            _ => None,
        }
    }

    /// The display name of a paired device, else its address.
    pub fn device_name(&self, address: &str) -> String {
        self.host_devices
            .iter()
            .flatten()
            .find(|d| d.address.eq_ignore_ascii_case(address))
            .map_or_else(|| address.to_owned(), |d| d.name.clone())
    }

    /// True when BlueZ answered and lists no paired Bose device.
    pub fn no_paired_devices(&self) -> bool {
        self.host_devices.as_ref().is_some_and(Vec::is_empty)
    }

    /// Capabilities snapshot.
    pub fn capabilities(&self) -> Capability {
        match &self.snapshot {
            Some(s) => s.capabilities,
            None => Capability {
                noise_cancelling: Availability::Shown,
                self_voice: Availability::Shown,
                pairing_toggle: Availability::Shown,
                party_mode: Availability::Hidden,
                audio_modes: Availability::Hidden,
                audio_mode_favorites: Availability::Hidden,
                shortcut: Availability::Hidden,
            },
        }
    }
}

/// All updates that the top-level component can produce. Every
/// UI event is dispatched as one of these. We group them by
/// their source (user action vs. async result) for legibility.
#[derive(Debug)]
pub enum AppMsg {
    /// Cold start: attempt to connect to the persisted address,
    /// or show the discovery screen if there isn't one.
    InitialConnect,

    /// User picked an address from discovery.
    Connect(String),

    /// Result of a successful Connect (incl. the
    /// `BoseDevice::open` round-trip).
    SnapshotReady(DeviceSnapshot),
    SnapshotError(String),

    /// Close the connection to the current device.
    Disconnect,

    /// Let the next `Connect` take the session that switches a
    /// SoundLink Color II off, which the window refuses otherwise.
    AllowLastSession,
    /// Open sessions until the SoundLink Color II switches itself off,
    /// so that its session count starts from zero. Takes minutes.
    ResetSessions,

    /// Re-read the Bose devices paired with this computer.
    ReloadDevices,

    /// Manual refresh — re-issues every get_* on the device.
    Refresh,
    /// Show the features nobody has tested on the device, and read
    /// them (the "experimental features" preference).
    SetExperimental(bool),
    Refreshed(DeviceSnapshot),
    RefreshFailed(String),

    /// Noise-cancelling change.
    SetNoiseCancelling(NoiseCancelling),
    SelfVoice(SelfVoice),
    SetSelfVoice(SelfVoice),
    /// Shortcut action of the earcup or of the Action button.
    SetShortcut(ShortcutAction),
    SetAutoOff(AutoOffWire),
    SetLanguage {
        language: PromptLanguage,
        voice_prompts: bool,
    },
    SetVoicePrompts(bool),
    SetPairing(bool),
    SetName(String),
    SetVolume(u8),
    SendMediaKey(audiovek::MediaKey),
    /// Re-read what plays now.
    RefreshMusic,
    /// Play/pause, next or previous, sent to the music's source.
    Playback {
        source: MusicSource,
        key: audiovek::MediaKey,
    },

    /// Party mode (SoundLink Color II): join the speaker `peer`, with
    /// `source` as the music source (`None`: this computer).
    JoinParty {
        peer: audiovek::BdAddr,
        source: Option<audiovek::BdAddr>,
    },
    /// Separate the joined speaker.
    LeaveParty(audiovek::BdAddr),
    /// Switch two joined speakers between party and stereo mode.
    SetPartyMode(audiovek::PartyMode),
    /// Swap left and right of two speakers in stereo mode: join this
    /// speaker to `peer` instead, with the same music `source`
    /// (`None`: this computer).
    SwapStereo {
        peer: audiovek::BdAddr,
        source: Option<audiovek::BdAddr>,
    },
    /// Audio modes (QC Ultra, QuietComfort Headphones (2nd Gen)): switch
    /// to the one in this slot.
    SetAudioMode(u8),
    /// Change the mode in `slot`, or create it (`None`).
    SaveAudioMode {
        slot: Option<u8>,
        mode: audiovek::AudioModeSettings,
    },
    /// Delete the mode in this slot.
    DeleteAudioMode(u8),
    /// Make the mode in `slot` a favourite, or take its star away.
    SetAudioModeFavorite {
        slot: u8,
        favorite: bool,
    },
    /// Make PipeWire open Bluetooth audio links at 44.1 kHz.
    Use44100,
    /// Start BlueZ's `mpris-proxy` now and at every login, so the
    /// device's volume changes reach this computer.
    EnableAvrcpPlayer,

    /// Apply the settings of a profile; it ends the quiet mode.
    ApplyProfile(ProfileName),

    /// Quiet mode: apply the settings of the Quiet profile, or give
    /// back the ones the device had before.
    SetQuietMode(bool),

    /// Paired-device actions.
    PairedConnect(audiovek::BdAddr),
    PairedDisconnect(audiovek::BdAddr),
    PairedRemove(audiovek::BdAddr),

    /// Connection-state change with a reason (used by
    /// initialConnect / disconnectAll / timeouts).
    SetConnection(ConnectionState),

    /// Periodic battery tick — pushed from a worker.
    BatteryTick(u8),

    /// Dismiss an error or warning.
    Acknowledge,

    /// Show another page. Persisted so the next launch reopens on
    /// the same view.
    NavigateTo(Page),
}

/// Number of milliseconds we space background ticks by.
pub const TICK_INTERVAL_MS: u64 = 4_000;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_lost_device_waits_for_its_link() {
        let t0 = Instant::now();
        let mut lost = LostDevice::new("02:00:00:00:00:01".to_owned());
        lost.since = t0;
        // The link is still up: wait before trying again.
        assert!(!lost.observe(true, t0));
        assert!(lost.observe(true, t0 + RECONNECT_AFTER_CLOSE));

        let mut lost = LostDevice::new("02:00:00:00:00:01".to_owned());
        lost.since = t0;
        assert!(!lost.observe(false, t0 + Duration::from_secs(60)));
        let back = t0 + Duration::from_secs(120);
        assert!(!lost.observe(true, back));
        assert!(!lost.observe(true, back + Duration::from_secs(60)));
        assert!(lost.observe(true, back + RECONNECT_AFTER_LINK_BACK));
        // Dropping again restarts the wait.
        assert!(!lost.observe(false, back + Duration::from_secs(200)));
        assert!(!lost.observe(true, back + Duration::from_secs(210)));
    }
}
