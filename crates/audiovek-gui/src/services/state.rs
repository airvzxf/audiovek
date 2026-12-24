//! Persistent user state, and the profiles.
//!
//! We serialise a small JSON file at
//! `~/.config/audiovek/state.json` so the GUI remembers the
//! last-connected address, the last page and, for each device in
//! quiet mode, the settings it had before.
//!
//! A profile bundles a noise-cancelling level, voice prompts on or off
//! and an auto-off time, applied in one device call
//! ([`DeviceService::apply_settings`]). Which one is in use is not
//! stored: it is the one whose settings the device reports.
//!
//! [`DeviceService::apply_settings`]: crate::services::device::DeviceService::apply_settings

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use audiovek::{AutoOff, DeviceStatusReport, NoiseCancelling, VP_ENABLE_BIT};
use directories::ProjectDirs;
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PersistedState {
    #[serde(default)]
    pub last_address: Option<String>,
    /// Last page the user was on, so the window reopens on the
    /// same view. Stored as the stable string key of the enum.
    #[serde(default)]
    pub last_page: Option<String>,
    /// The speaker last joined in party mode, so "Separate" knows
    /// which one to unlink (the speaker does not report it).
    #[serde(default)]
    pub party_peer: Option<String>,
    /// Show the features nobody has tested on the device.
    #[serde(default)]
    pub experimental: bool,
    /// The devices in quiet mode, by address, with the settings each
    /// one had before: turning it off gives them back.
    #[serde(default, deserialize_with = "entries_that_decode")]
    pub before_quiet_mode: BTreeMap<String, ProfileSettings>,
}

impl PersistedState {
    pub fn load() -> Self {
        Self::path().map_or_else(Self::default, |path| Self::load_from(&path))
    }

    fn load_from(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Replace the file at `path` with the state, in one step: it holds
    /// the only way back from the quiet mode, so a write cut short must
    /// not leave half of it. The window saves through
    /// `AppModel::save_state`, which knows whether to.
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("tmp");
        let mut file = File::create(&temporary)?;
        file.write_all(serde_json::to_string_pretty(self)?.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    }

    pub fn path() -> Option<PathBuf> {
        ProjectDirs::from("com", "airvzxf", "audiovek").map(|d| {
            let mut p = d.config_dir().to_path_buf();
            p.push("state.json");
            p
        })
    }
}

/// Read a map of settings without the entries that do not decode: one
/// of them must not cost the rest of the file.
fn entries_that_decode<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, ProfileSettings>, D::Error> {
    let serde_json::Value::Object(entries) = Deserialize::deserialize(deserializer)? else {
        return Ok(BTreeMap::new());
    };
    Ok(entries
        .into_iter()
        .filter_map(|(address, settings)| {
            let settings = serde_json::from_value(settings)
                .inspect_err(|e| tracing::warn!(target: "state", "quiet mode of {address}: {e}"))
                .ok()?;
            Some((address, settings))
        })
        .collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileName {
    Focus,
    Travel,
    Home,
    Quiet,
}

impl ProfileName {
    /// Every profile, in the order the window shows them.
    pub const ALL: [Self; 4] = [Self::Focus, Self::Travel, Self::Home, Self::Quiet];

    /// Name of the profile in logs (not translated).
    pub fn label(self) -> &'static str {
        match self {
            Self::Focus => "Focus",
            Self::Travel => "Travel",
            Self::Home => "Home",
            Self::Quiet => "Quiet",
        }
    }
}

/// The settings a profile sets, and the ones the quiet mode gives back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "SavedSettings", try_from = "SavedSettings")]
pub struct ProfileSettings {
    pub noise_cancelling: NoiseCancelling,
    pub voice_prompts: bool,
    pub auto_off: AutoOff,
}

impl ProfileSettings {
    /// The settings the device reported; `None` when it did not report
    /// one of the three.
    pub fn from_status(status: &DeviceStatusReport) -> Option<Self> {
        Some(Self {
            noise_cancelling: known_level(status.level)?,
            voice_prompts: status.language & VP_ENABLE_BIT != 0,
            auto_off: known_auto_off(status.minutes?)?,
        })
    }

    /// Put the settings in `status`, as the device would report them.
    pub fn write_to(self, status: &mut DeviceStatusReport) {
        status.level = self.noise_cancelling;
        if self.voice_prompts {
            status.language |= VP_ENABLE_BIT;
        } else {
            status.language &= !VP_ENABLE_BIT;
        }
        status.minutes = Some(self.auto_off as u16);
    }
}

/// `level`, unless it stands for a device without noise-cancelling
/// levels: that one is never sent to a device.
fn known_level(level: NoiseCancelling) -> Option<NoiseCancelling> {
    (level != NoiseCancelling::Dne).then_some(level)
}

fn known_auto_off(minutes: u16) -> Option<AutoOff> {
    use AutoOff::*;
    [Never, Min5, Min20, Min40, Min60, Min180, Min1440]
        .into_iter()
        .find(|known| *known as u16 == minutes)
}

/// [`ProfileSettings`] in `state.json`: the types of the library have no
/// serde, so their numbers are kept.
#[derive(Serialize, Deserialize)]
struct SavedSettings {
    noise_cancelling: u8,
    voice_prompts: bool,
    auto_off: u16,
}

impl From<ProfileSettings> for SavedSettings {
    fn from(settings: ProfileSettings) -> Self {
        Self {
            noise_cancelling: settings.noise_cancelling as u8,
            voice_prompts: settings.voice_prompts,
            auto_off: settings.auto_off as u16,
        }
    }
}

impl TryFrom<SavedSettings> for ProfileSettings {
    type Error = &'static str;

    fn try_from(saved: SavedSettings) -> Result<Self, Self::Error> {
        Ok(Self {
            noise_cancelling: NoiseCancelling::from_u8(saved.noise_cancelling)
                .and_then(known_level)
                .ok_or("unknown noise-cancelling level")?,
            voice_prompts: saved.voice_prompts,
            auto_off: known_auto_off(saved.auto_off).ok_or("unknown auto-off time")?,
        })
    }
}

pub struct Profiles;

impl Profiles {
    pub fn resolve(name: ProfileName) -> ProfileSettings {
        match name {
            ProfileName::Focus => ProfileSettings {
                noise_cancelling: NoiseCancelling::High,
                voice_prompts: false,
                auto_off: AutoOff::Min20,
            },
            ProfileName::Travel => ProfileSettings {
                noise_cancelling: NoiseCancelling::High,
                voice_prompts: true,
                auto_off: AutoOff::Min60,
            },
            ProfileName::Home => ProfileSettings {
                noise_cancelling: NoiseCancelling::Low,
                voice_prompts: true,
                auto_off: AutoOff::Never,
            },
            ProfileName::Quiet => ProfileSettings {
                noise_cancelling: NoiseCancelling::High,
                voice_prompts: false,
                auto_off: AutoOff::Never,
            },
        }
    }

    /// The profile in use: the one with the settings in `status`.
    pub fn in_use(status: &DeviceStatusReport) -> Option<ProfileName> {
        let settings = ProfileSettings::from_status(status)?;
        ProfileName::ALL
            .into_iter()
            .find(|name| Self::resolve(*name) == settings)
    }
}

/// Move the settings that versions up to 0.10.0 saved under the old
/// project name (`~/.config/bose-connect/` and the WirePlumber drop-in
/// `60-bose-connect-44100.conf`) to their new names. Each move only
/// happens when the new path does not exist yet. Returns the paths
/// that were moved.
pub fn migrate_legacy_config() -> std::io::Result<Vec<PathBuf>> {
    let mut moved = Vec::new();
    if let (Some(old), Some(new)) = (
        ProjectDirs::from("com", "airvzxf", "bose-connect"),
        ProjectDirs::from("com", "airvzxf", "audiovek"),
    ) {
        if move_if_absent(old.config_dir(), new.config_dir())? {
            moved.push(new.config_dir().to_path_buf());
        }
    }
    if let Some(dirs) = directories::BaseDirs::new() {
        let dir = dirs.config_dir().join("wireplumber/wireplumber.conf.d");
        let new = dir.join("60-audiovek-44100.conf");
        if move_if_absent(&dir.join("60-bose-connect-44100.conf"), &new)? {
            moved.push(new);
        }
    }
    Ok(moved)
}

/// Rename `old` to `new` when `old` exists and `new` does not.
fn move_if_absent(old: &std::path::Path, new: &std::path::Path) -> std::io::Result<bool> {
    if !old.exists() || new.exists() {
        return Ok(false);
    }
    if let Some(parent) = new.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(old, new)?;
    Ok(true)
}

#[cfg(test)]
mod migration_tests {
    use super::move_if_absent;

    #[test]
    fn moves_the_old_folder_when_the_new_one_is_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("bose-connect");
        let new = tmp.path().join("nested/audiovek");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("state.json"), "{}").unwrap();
        assert!(move_if_absent(&old, &new).unwrap());
        assert!(!old.exists());
        assert_eq!(
            std::fs::read_to_string(new.join("state.json")).unwrap(),
            "{}"
        );
    }

    #[test]
    fn keeps_both_when_the_new_one_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("bose-connect");
        let new = tmp.path().join("audiovek");
        std::fs::create_dir(&old).unwrap();
        std::fs::create_dir(&new).unwrap();
        assert!(!move_if_absent(&old, &new).unwrap());
        assert!(old.exists());
    }

    #[test]
    fn does_nothing_without_the_old_one() {
        let tmp = tempfile::tempdir().unwrap();
        let new = tmp.path().join("audiovek");
        assert!(!move_if_absent(&tmp.path().join("bose-connect"), &new).unwrap());
        assert!(!new.exists());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(level: NoiseCancelling, language: u8, minutes: Option<u16>) -> DeviceStatusReport {
        DeviceStatusReport {
            device_id: 0x4020,
            name: "Bose QC35 II".to_owned(),
            language,
            minutes,
            level,
        }
    }

    #[test]
    fn settings_need_the_three_values_from_the_device() {
        use NoiseCancelling::{Dne, High};
        assert_eq!(
            ProfileSettings::from_status(&status(High, 0x21, Some(20))),
            Some(ProfileSettings {
                noise_cancelling: High,
                voice_prompts: true,
                auto_off: AutoOff::Min20,
            })
        );
        // No noise-cancelling levels.
        assert_eq!(
            ProfileSettings::from_status(&status(Dne, 0x21, Some(20))),
            None
        );
        // An auto-off the library does not decode, and one it has no
        // name for.
        assert_eq!(
            ProfileSettings::from_status(&status(High, 0x21, None)),
            None
        );
        assert_eq!(
            ProfileSettings::from_status(&status(High, 0x21, Some(7))),
            None
        );
    }

    #[test]
    fn a_profile_keeps_the_language_of_the_prompts() {
        // Spanish, with the prompts on and the two flags of a QC45.
        let mut status = status(NoiseCancelling::Low, 0xe6, Some(5));
        for name in ProfileName::ALL {
            Profiles::resolve(name).write_to(&mut status);
            assert_eq!(status.language & !VP_ENABLE_BIT, 0xc6);
            assert_eq!(Profiles::in_use(&status), Some(name));
        }
    }

    #[test]
    fn a_state_with_the_old_active_profile_loads() {
        let old = r#"{
            "last_address": "02:00:00:00:00:01",
            "active_profile": "Focus",
            "last_page": "mybose",
            "party_peer": null,
            "experimental": true
        }"#;
        let state: PersistedState = serde_json::from_str(old).expect("loads");
        assert_eq!(state.last_address.as_deref(), Some("02:00:00:00:00:01"));
        assert_eq!(state.last_page.as_deref(), Some("mybose"));
        assert!(state.experimental);
        assert!(state.before_quiet_mode.is_empty());
        let saved = serde_json::to_string(&state).expect("saves");
        assert!(!saved.contains("active_profile"), "{saved}");
    }

    #[test]
    fn the_settings_from_before_the_quiet_mode_survive_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("audiovek/state.json");
        let mut state = PersistedState::default();
        for (address, name) in [
            ("02:00:00:00:00:01", ProfileName::Home),
            ("02:00:00:00:00:02", ProfileName::Travel),
        ] {
            state
                .before_quiet_mode
                .insert(address.to_owned(), Profiles::resolve(name));
        }
        state.save_to(&path).unwrap();
        assert_eq!(PersistedState::load_from(&path), state);
    }

    #[test]
    fn a_state_that_cannot_be_written_leaves_the_old_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.json");
        let old = PersistedState {
            experimental: true,
            ..Default::default()
        };
        old.save_to(&path).unwrap();
        let new = PersistedState::default();
        // Only the file is left, not the one written first.
        let names = || {
            let entries = std::fs::read_dir(tmp.path()).unwrap();
            entries.map(|e| e.unwrap().file_name()).collect::<Vec<_>>()
        };
        assert_eq!(names(), ["state.json"]);
        // A folder where that one goes.
        let temporary = tmp.path().join("state.tmp");
        std::fs::create_dir(&temporary).unwrap();
        assert!(new.save_to(&path).is_err());
        assert_eq!(PersistedState::load_from(&path), old);
        std::fs::remove_dir(&temporary).unwrap();
        new.save_to(&path).unwrap();
        assert_eq!(PersistedState::load_from(&path), new);
    }

    #[test]
    fn an_entry_that_does_not_decode_is_dropped_alone() {
        let state: PersistedState = serde_json::from_str(
            r#"{
            "last_address": "02:00:00:00:00:01",
            "before_quiet_mode": {
                "good": { "noise_cancelling": 3, "voice_prompts": true, "auto_off": 0 },
                "no levels": { "noise_cancelling": 255, "voice_prompts": true, "auto_off": 0 },
                "level": { "noise_cancelling": 2, "voice_prompts": true, "auto_off": 0 },
                "minutes": { "noise_cancelling": 1, "voice_prompts": true, "auto_off": 7 },
                "too big": { "noise_cancelling": 300, "voice_prompts": true, "auto_off": 0 },
                "missing": { "noise_cancelling": 1 },
                "text": "quiet"
            }
        }"#,
        )
        .expect("the rest of the file loads");
        assert_eq!(state.last_address.as_deref(), Some("02:00:00:00:00:01"));
        assert_eq!(
            state.before_quiet_mode,
            BTreeMap::from([("good".to_owned(), Profiles::resolve(ProfileName::Home))])
        );
        // Not a map at all.
        let state: PersistedState =
            serde_json::from_str(r#"{ "experimental": true, "before_quiet_mode": null }"#)
                .expect("loads");
        assert!(state.experimental && state.before_quiet_mode.is_empty());
    }
}
