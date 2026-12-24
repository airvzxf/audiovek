//! Device profiles: what is known about each Bose product.
//!
//! Every command has one implementation in [`crate::protocol`]. A
//! profile records only how a product differs from the common
//! behaviour:
//!
//! * which [`Feature`]s it has, in three states ([`Support`]);
//! * the few parameters that differ (the shortcut button and event
//!   bytes, the number of audio-mode slots);
//! * quirks clients must respect (volume changes sent only after a
//!   subscription, a local media player needed for the volume).
//!
//! A product without a profile is not an error: [`support`] answers
//! [`Support::Unknown`] for every feature. Identify a product by the
//! id it reports ([`crate::protocol::get_device_id`]), never by its
//! name, which the user can change.
//!
//! An entry is [`Support::Supported`] or [`Support::Unsupported`] only
//! with a hardware capture behind it (see `docs/protocol.md`).
//! Anything not listed is [`Support::Unknown`].
//!
//! See `docs/ideas/device-profiles.md`: the `has_*` predicates of
//! [`crate::protocol`] read this table, and so do the CLI and the GUI
//! for the media keys, the audio-mode slots and the quirks.

use crate::types::{
    ShortcutAction, MAX_AUDIO_MODES, NC700_HEADPHONES, NOISE_CANCELLING_0C, NOISE_CANCELLING_14,
    NOISE_CANCELLING_20, QC45_HEADPHONES, QC_HEADPHONES_2ND_GEN, QC_ULTRA_HEADPHONES,
    SOUNDLINK_COLOR_II,
};

/// Whether a product has a feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Support {
    /// Verified on hardware: the device answers the feature's packets.
    Supported,
    /// Verified on hardware: the device rejects or ignores them.
    Unsupported,
    /// Never tested on this product. Not the same as unsupported.
    Unknown,
}

/// A feature that only some products have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Feature {
    /// Noise cancelling levels of `01 06` (QC35 series).
    NoiseCancelling,
    /// Stepped noise cancelling of `01 05` (NC 700).
    NoiseCancellingSteps,
    /// Remembered step, favourites and motion auto-off (`01 0e`,
    /// `01 0f`, `01 14`).
    NcSettings,
    /// Self voice (`01 0b`).
    SelfVoice,
    /// Named audio modes of block `1f`.
    AudioModes,
    /// Writable audio-mode slots (`1f 06` set, `1f 09`).
    CustomAudioModes,
    /// Equalizer (`01 07`).
    Equalizer,
    /// Battery-level prompt at power-on (last byte of `01 03`).
    BatteryPrompt,
    /// Immersive audio (`05 0f`).
    ImmersiveAudio,
    /// Automatic play and pause (`01 18`).
    AutoPlayPause,
    /// Automatic call answering (`01 1b`).
    AutoAnswer,
    /// Earcup or button shortcut (`01 09`).
    Shortcut,
    /// Pairing mode on and off (`04 08`).
    PairingToggle,
    /// Party and stereo mode with a second speaker (`04 01`, `04 0b`).
    PartyMode,
    /// The play/pause and pause media keys (`05 03 05 01 01` and `02`).
    /// `Unsupported` means the device must not be sent them as they
    /// are: on a QC45 the key never completes, and on a QC Ultra the
    /// one that matches the source's state locks every media key (see
    /// [`crate::MediaKey`]). A QC Ultra gets them only through
    /// [`crate::protocol::play_pause`] (see
    /// [`Profile::play_pause_by_state`]).
    PauseKey,
    /// Favourite audio modes (`1f 08`).
    AudioModeFavorites,
}

impl Feature {
    /// A short English name, for messages.
    pub fn name(self) -> &'static str {
        match self {
            Feature::NoiseCancelling => "noise cancelling",
            Feature::NoiseCancellingSteps => "stepped noise cancelling",
            Feature::NcSettings => "noise-cancelling settings",
            Feature::SelfVoice => "self voice",
            Feature::AudioModes => "audio modes",
            Feature::CustomAudioModes => "custom audio modes",
            Feature::Equalizer => "equalizer",
            Feature::BatteryPrompt => "battery prompt",
            Feature::ImmersiveAudio => "immersive audio",
            Feature::AutoPlayPause => "automatic play and pause",
            Feature::AutoAnswer => "automatic call answering",
            Feature::Shortcut => "shortcut",
            Feature::PairingToggle => "pairing toggle",
            Feature::PartyMode => "party mode",
            Feature::PauseKey => "pause key",
            Feature::AudioModeFavorites => "audio-mode favourites",
        }
    }

    /// Every feature, in the order of the C API numbers
    /// (`AUDIOVEK_FEATURE_*`).
    pub const ALL: [Feature; 16] = [
        Feature::NoiseCancelling,
        Feature::NoiseCancellingSteps,
        Feature::NcSettings,
        Feature::SelfVoice,
        Feature::AudioModes,
        Feature::CustomAudioModes,
        Feature::Equalizer,
        Feature::BatteryPrompt,
        Feature::ImmersiveAudio,
        Feature::AutoPlayPause,
        Feature::AutoAnswer,
        Feature::Shortcut,
        Feature::PairingToggle,
        Feature::PartyMode,
        Feature::PauseKey,
        Feature::AudioModeFavorites,
    ];

    /// The `block, function` pairs a probe reads to test the feature,
    /// each with the read request `<block> <function> 01 00`
    /// ([`crate::protocol::probe`]).
    ///
    /// The battery prompt shares `01 03` with the prompt language, which
    /// every product answers: there the clue is the reply's length, the
    /// prompt being the last byte of the longer payload.
    ///
    /// Empty when no read answers the question: custom audio modes are
    /// a write, and the pause key is an action that can lock media
    /// control (see [`Feature::PauseKey`]), so neither is ever probed.
    pub fn probe_functions(self) -> &'static [(u8, u8)] {
        match self {
            Feature::NoiseCancelling => &[(0x01, 0x06)],
            Feature::NoiseCancellingSteps => &[(0x01, 0x05)],
            Feature::NcSettings => &[(0x01, 0x0e), (0x01, 0x0f), (0x01, 0x14)],
            Feature::SelfVoice => &[(0x01, 0x0b)],
            Feature::AudioModes => &[(0x1f, 0x03)],
            Feature::Equalizer => &[(0x01, 0x07)],
            Feature::BatteryPrompt => &[(0x01, 0x03)],
            Feature::ImmersiveAudio => &[(0x05, 0x0f)],
            Feature::AutoPlayPause => &[(0x01, 0x18)],
            Feature::AutoAnswer => &[(0x01, 0x1b)],
            Feature::Shortcut => &[(0x01, 0x09)],
            Feature::PairingToggle => &[(0x04, 0x08)],
            Feature::PartyMode => &[(0x04, 0x0b)],
            Feature::AudioModeFavorites => &[(0x1f, 0x08)],
            Feature::CustomAudioModes | Feature::PauseKey => &[],
        }
    }
}

/// What is known about one product.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    /// Product id, as [`crate::protocol::get_device_id`] reports it.
    pub product_id: u16,
    /// Product name, for messages only.
    pub name: &'static str,
    /// Features verified on hardware, supported or not. A feature not
    /// listed is [`Support::Unknown`].
    pub features: &'static [(Feature, Support)],
    /// Event byte of the `01 09` shortcut, when it is not the common
    /// `09`.
    pub shortcut_event: Option<u8>,
    /// Button byte of the `01 09` shortcut, when it is not the common
    /// `80`.
    pub shortcut_button: Option<u8>,
    /// Actions of the `01 09` shortcut to offer, in this order: the
    /// ones the product's app offers or that were written on hardware.
    /// Empty when not known, see
    /// [`crate::protocol::shortcut_actions`].
    pub shortcut_actions: &'static [ShortcutAction],
    /// The voice-assistant shortcut needs an assistant chosen in
    /// `10 02` (QC35 II), see
    /// [`crate::protocol::set_device_shortcut`].
    pub voice_assistant_select: bool,
    /// Number of audio-mode slots of block `1f`, when known. Reading a
    /// slot past the last one is answered with an ERROR.
    pub audio_mode_slots: Option<u8>,
    /// The device remembers the last audio mode (`1f 05`).
    pub remember_audio_mode: bool,
    /// The device sends its volume changes only after
    /// [`crate::protocol::enable_notifications`] for block `05`.
    pub volume_subscription: bool,
    /// The device follows this computer's volume only when a local
    /// AVRCP media player is registered with BlueZ.
    pub avrcp_player: bool,
    /// A speaker, not headphones.
    pub speaker: bool,
    /// With a phone as the source, the play/pause key (`01`) only plays
    /// and the pause key (`02`) only pauses: there is no toggle, so a
    /// play/pause goes through [`crate::protocol::play_pause`], which
    /// reads the source's state first. Where [`Feature::PauseKey`] is
    /// also unsupported (QC Ultra: the key that matches the state locks
    /// every media key), play and pause go only through it.
    pub play_pause_by_state: bool,
}

/// A profile with nothing verified, the base of every entry.
const BASE: Profile = Profile {
    product_id: 0,
    name: "",
    features: &[],
    shortcut_event: None,
    shortcut_button: None,
    shortcut_actions: &[],
    voice_assistant_select: false,
    audio_mode_slots: None,
    remember_audio_mode: true,
    volume_subscription: false,
    avrcp_player: false,
    speaker: false,
    play_pause_by_state: false,
};

impl Profile {
    /// Whether this product has `feature`.
    pub fn support(&self, feature: Feature) -> Support {
        self.features
            .iter()
            .find(|(f, _)| *f == feature)
            .map_or(Support::Unknown, |(_, s)| *s)
    }
}

use Feature as F;
use Support::{Supported as YES, Unsupported as NO};

const QC35_FEATURES: &[(Feature, Support)] = &[
    (F::NoiseCancelling, YES),
    (F::SelfVoice, YES),
    (F::PairingToggle, YES),
];

// Firmware 4.8.1. The party mode (`04 0b` is answered with ERROR `01`)
// stays untested.
const QC35_II_FEATURES: &[(Feature, Support)] = &[
    (F::NoiseCancelling, YES),
    // ERROR `04`.
    (F::NoiseCancellingSteps, NO),
    (F::NcSettings, NO),
    (F::SelfVoice, YES),
    // Block `1f` is answered with ERROR `03`.
    (F::AudioModes, NO),
    (F::CustomAudioModes, NO),
    (F::AudioModeFavorites, NO),
    // `01 07` gets no answer.
    (F::Equalizer, NO),
    // The 5-byte `01 03` payload has no battery-prompt byte.
    (F::BatteryPrompt, NO),
    // ERROR `04`.
    (F::ImmersiveAudio, NO),
    (F::AutoPlayPause, NO),
    (F::AutoAnswer, NO),
    // The Action button: `10 04 <action>`.
    (F::Shortcut, YES),
    (F::PairingToggle, YES),
    (F::PauseKey, YES),
];

/// The known products. The evidence for each entry is in
/// `docs/protocol.md` and in the doc comments of the `has_*`
/// predicates of [`crate::protocol`].
pub static PROFILES: &[Profile] = &[
    Profile {
        product_id: NOISE_CANCELLING_14,
        name: "QuietComfort 35",
        features: QC35_FEATURES,
        ..BASE
    },
    Profile {
        product_id: NOISE_CANCELLING_20,
        name: "QuietComfort 35 II",
        features: QC35_II_FEATURES,
        shortcut_button: Some(crate::protocol::SHORTCUT_BUTTON_EVENT_QC35_II[0]),
        shortcut_event: Some(crate::protocol::SHORTCUT_BUTTON_EVENT_QC35_II[1]),
        // What Bose Connect 28.0 offers.
        shortcut_actions: &[
            ShortcutAction::VoiceAssistant,
            ShortcutAction::NoiseCancelling,
        ],
        voice_assistant_select: true,
        play_pause_by_state: true,
        ..BASE
    },
    Profile {
        // Listed with noise cancelling in the original C code; no
        // capture of it exists.
        product_id: NOISE_CANCELLING_0C,
        name: "Bose product 0x400c",
        features: &[(F::NoiseCancelling, YES)],
        ..BASE
    },
    Profile {
        // Firmware 4.0.1.
        product_id: SOUNDLINK_COLOR_II,
        name: "SoundLink Color II",
        features: &[
            // ERROR `04`.
            (F::NoiseCancelling, NO),
            (F::NoiseCancellingSteps, NO),
            (F::NcSettings, NO),
            (F::SelfVoice, NO),
            // Block `1f` is answered with ERROR `03`.
            (F::AudioModes, NO),
            (F::CustomAudioModes, NO),
            (F::AudioModeFavorites, NO),
            // `01 07` gets no answer.
            (F::Equalizer, NO),
            // The 5-byte `01 03` payload has no battery-prompt byte.
            (F::BatteryPrompt, NO),
            // ERROR `04`.
            (F::ImmersiveAudio, NO),
            (F::AutoPlayPause, NO),
            (F::AutoAnswer, NO),
            (F::Shortcut, NO),
            (F::PairingToggle, YES),
            (F::PartyMode, YES),
            (F::PauseKey, YES),
        ],
        // A QC Ultra sends its volume changes without a local player.
        avrcp_player: true,
        speaker: true,
        play_pause_by_state: true,
        ..BASE
    },
    Profile {
        // Firmware 1.6.7.
        product_id: QC_ULTRA_HEADPHONES,
        name: "QuietComfort Ultra Headphones",
        features: &[
            // ERROR `04`.
            (F::NoiseCancelling, NO),
            // `01 05` reads the level of the current mode, but a write
            // is answered with ERROR `05`.
            (F::NoiseCancellingSteps, NO),
            // ERROR `04`.
            (F::NcSettings, NO),
            (F::SelfVoice, YES),
            (F::AudioModes, YES),
            (F::CustomAudioModes, YES),
            (F::AudioModeFavorites, YES),
            (F::Equalizer, YES),
            (F::BatteryPrompt, YES),
            (F::ImmersiveAudio, YES),
            (F::AutoPlayPause, YES),
            (F::AutoAnswer, YES),
            (F::Shortcut, YES),
            (F::PairingToggle, YES),
            // ERROR `04`.
            (F::PartyMode, NO),
            // Play only and pause only; the one that matches the
            // source's state locks every key (2026-12-10).
            (F::PauseKey, NO),
        ],
        shortcut_actions: &[
            ShortcutAction::ImmersiveAudio,
            ShortcutAction::BatteryLevel,
            ShortcutAction::Spotify,
            ShortcutAction::VoiceAssistant,
            ShortcutAction::Off,
        ],
        // Slot 10 is answered with ERROR `08`.
        audio_mode_slots: Some(10),
        // It sends no volume change without the subscription.
        volume_subscription: true,
        play_pause_by_state: true,
        ..BASE
    },
    Profile {
        // Firmware 4.0.4. Writing the battery-prompt byte is ignored.
        product_id: QC45_HEADPHONES,
        name: "QuietComfort 45",
        features: &[
            (F::SelfVoice, YES),
            (F::AudioModes, YES),
            (F::Equalizer, YES),
            (F::BatteryPrompt, NO),
            (F::Shortcut, YES),
            // Never completes; reaches some sources and not others.
            (F::PauseKey, NO),
        ],
        // What its app offers.
        shortcut_actions: &[ShortcutAction::BatteryLevel, ShortcutAction::Spotify],
        // Slot 4 is answered with ERROR `06`.
        audio_mode_slots: Some(4),
        ..BASE
    },
    Profile {
        // Firmware 10.12.14+gde0210e. Audio modes Quiet, Aware,
        // Immersion and Cinema (slots 0..=3), custom slots 4..=10.
        // `01 06` is answered with ERROR `04`; `01 05` reads the
        // current mode's level but a write is answered with ERROR
        // `05`; `01 0e`, `01 0f`, `01 14`, `05 0f`, `01 18`, `01 1b`
        // and `04 0b` answer ERROR `04`. The battery-prompt write is
        // ignored; `1f 05` is answered with ERROR `04`. Pairing mode
        // (`04 08`) writes work. Media keys: `01` only plays and `02`
        // only pauses, without locking the keys; volume notifications
        // need a subscription.
        product_id: QC_HEADPHONES_2ND_GEN,
        name: "QuietComfort Headphones (2nd Gen)",
        features: &[
            (F::NoiseCancelling, NO),
            (F::NoiseCancellingSteps, NO),
            (F::NcSettings, NO),
            (F::SelfVoice, YES),
            (F::AudioModes, YES),
            (F::CustomAudioModes, YES),
            (F::AudioModeFavorites, YES),
            (F::Equalizer, YES),
            (F::BatteryPrompt, NO),
            (F::ImmersiveAudio, NO),
            (F::AutoPlayPause, NO),
            (F::AutoAnswer, NO),
            (F::Shortcut, YES),
            (F::PairingToggle, YES),
            (F::PartyMode, NO),
            (F::PauseKey, YES),
        ],
        // Written on hardware: voice assistant, Spotify, immersive
        // audio and off. Battery level (`03`) and noise cancelling
        // (`02`) were ignored.
        shortcut_actions: &[
            ShortcutAction::VoiceAssistant,
            ShortcutAction::Spotify,
            ShortcutAction::ImmersiveAudio,
            ShortcutAction::Off,
        ],
        // Slot 11 is answered with ERROR `08`.
        audio_mode_slots: Some(11),
        remember_audio_mode: false,
        volume_subscription: true,
        play_pause_by_state: true,
        ..BASE
    },
    Profile {
        // Firmware 1.8.2. `01 06` is answered with ERROR `04`.
        product_id: NC700_HEADPHONES,
        name: "Noise Cancelling Headphones 700",
        features: &[
            (F::NoiseCancelling, NO),
            (F::NoiseCancellingSteps, YES),
            (F::NcSettings, YES),
            (F::SelfVoice, YES),
            (F::Equalizer, YES),
            (F::Shortcut, YES),
            (F::PairingToggle, YES),
        ],
        shortcut_event: Some(crate::protocol::SHORTCUT_EVENT_NC700),
        // The actions written on hardware.
        shortcut_actions: &[
            ShortcutAction::ToggleWakeWord,
            ShortcutAction::BatteryLevel,
            ShortcutAction::Spotify,
        ],
        volume_subscription: true,
        ..BASE
    },
];

/// The profile of a product, or `None` for a product nobody has
/// described yet.
pub fn lookup(product_id: u16) -> Option<&'static Profile> {
    PROFILES.iter().find(|p| p.product_id == product_id)
}

/// Whether a product has `feature`: [`Support::Unknown`] for a
/// product without a profile.
pub fn support(product_id: u16, feature: Feature) -> Support {
    lookup(product_id).map_or(Support::Unknown, |p| p.support(feature))
}

/// The product's name for messages: the profile's, else its id in
/// hex (`Bose product 0x4099`).
pub fn product_name(product_id: u16) -> String {
    lookup(product_id).map_or_else(
        || format!("Bose product 0x{product_id:04x}"),
        |p| p.name.to_owned(),
    )
}

/// Whether a product has `feature`, verified on hardware. Unknown
/// counts as no.
pub fn is_supported(product_id: u16, feature: Feature) -> bool {
    support(product_id, feature) == Support::Supported
}

/// Whether a product was seen to reject or mishandle `feature`. Unknown
/// counts as no: use it to refuse a command that harms the device.
pub fn is_unsupported(product_id: u16, feature: Feature) -> bool {
    support(product_id, feature) == Support::Unsupported
}

/// Number of audio-mode slots to read: the profile's, else
/// [`MAX_AUDIO_MODES`].
pub fn audio_mode_slots(product_id: u16) -> u8 {
    lookup(product_id)
        .and_then(|p| p.audio_mode_slots)
        .unwrap_or(MAX_AUDIO_MODES)
}

/// The profile's value of a quirk, `false` for a product without a
/// profile.
pub fn quirk(product_id: u16, quirk: fn(&Profile) -> bool) -> bool {
    lookup(product_id).is_some_and(quirk)
}

/// Whether the product remembers the last audio mode (`1f 05`). True
/// for a product without a profile.
pub fn remembers_audio_mode(product_id: u16) -> bool {
    lookup(product_id).is_none_or(|p| p.remember_audio_mode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_products_with_the_shortcut_list_its_actions() {
        for p in PROFILES {
            let has = p
                .features
                .contains(&(Feature::Shortcut, Support::Supported));
            assert_eq!(has, !p.shortcut_actions.is_empty(), "{}", p.name);
        }
    }

    #[test]
    fn product_ids_are_unique() {
        for (i, a) in PROFILES.iter().enumerate() {
            for b in &PROFILES[i + 1..] {
                assert_ne!(a.product_id, b.product_id, "{}", a.name);
            }
        }
    }

    #[test]
    fn a_feature_is_listed_once_per_product() {
        for p in PROFILES {
            for (i, (a, _)) in p.features.iter().enumerate() {
                assert!(
                    p.features[i + 1..].iter().all(|(b, _)| a != b),
                    "{} lists {a:?} twice",
                    p.name
                );
            }
        }
    }

    #[test]
    fn an_unknown_product_has_every_feature_unknown() {
        assert_eq!(lookup(0x0000), None);
        assert_eq!(support(0x0000, Feature::SelfVoice), Support::Unknown);
    }

    #[test]
    fn pause_is_refused_only_where_a_capture_shows_it_fails() {
        assert!(is_unsupported(QC_ULTRA_HEADPHONES, Feature::PauseKey));
        assert!(is_unsupported(QC45_HEADPHONES, Feature::PauseKey));
        assert!(!is_unsupported(SOUNDLINK_COLOR_II, Feature::PauseKey));
        assert!(!is_unsupported(NC700_HEADPHONES, Feature::PauseKey));
        assert!(!is_unsupported(QC_HEADPHONES_2ND_GEN, Feature::PauseKey));
        assert!(!is_unsupported(0x0000, Feature::PauseKey));
    }

    #[test]
    fn play_and_pause_go_by_state_where_a_capture_shows_no_toggle() {
        assert!(quirk(QC_ULTRA_HEADPHONES, |p| p.play_pause_by_state));
        assert!(quirk(NOISE_CANCELLING_20, |p| p.play_pause_by_state));
        assert!(quirk(SOUNDLINK_COLOR_II, |p| p.play_pause_by_state));
        assert!(quirk(QC_HEADPHONES_2ND_GEN, |p| p.play_pause_by_state));
        assert!(!quirk(QC45_HEADPHONES, |p| p.play_pause_by_state));
        assert!(!quirk(NOISE_CANCELLING_14, |p| p.play_pause_by_state));
        assert!(!quirk(NC700_HEADPHONES, |p| p.play_pause_by_state));
        assert!(!quirk(0x0000, |p| p.play_pause_by_state));
    }

    #[test]
    fn audio_mode_slots_fall_back_to_the_maximum() {
        assert_eq!(audio_mode_slots(QC_ULTRA_HEADPHONES), 10);
        assert_eq!(audio_mode_slots(QC45_HEADPHONES), 4);
        assert_eq!(audio_mode_slots(QC_HEADPHONES_2ND_GEN), 11);
        assert_eq!(audio_mode_slots(0x0000), MAX_AUDIO_MODES);
    }

    #[test]
    fn qc_headphones_2nd_gen_uses_audio_modes_instead_of_noise_cancelling_levels() {
        let id = QC_HEADPHONES_2ND_GEN;
        assert_eq!(support(id, Feature::NoiseCancelling), Support::Unsupported);
        assert_eq!(
            support(id, Feature::NoiseCancellingSteps),
            Support::Unsupported
        );
        assert_eq!(support(id, Feature::AudioModes), Support::Supported);
        assert_eq!(support(id, Feature::CustomAudioModes), Support::Supported);
        assert_eq!(support(id, Feature::AudioModeFavorites), Support::Supported);
        assert_eq!(support(id, Feature::Equalizer), Support::Supported);
        assert_eq!(support(id, Feature::SelfVoice), Support::Supported);
        assert_eq!(support(id, Feature::Shortcut), Support::Supported);
        assert_eq!(support(id, Feature::PairingToggle), Support::Supported);
        assert_eq!(support(id, Feature::PartyMode), Support::Unsupported);
        assert_eq!(support(id, Feature::PauseKey), Support::Supported);
        assert!(!remembers_audio_mode(id));
        assert!(remembers_audio_mode(QC_ULTRA_HEADPHONES));
        assert!(remembers_audio_mode(0x0000));
    }

    #[test]
    fn quirks_match_the_products_seen_to_need_them() {
        let with = |q: fn(&Profile) -> bool| -> Vec<u16> {
            PROFILES
                .iter()
                .filter(|p| q(p))
                .map(|p| p.product_id)
                .collect()
        };
        assert_eq!(
            with(|p| p.volume_subscription),
            [QC_ULTRA_HEADPHONES, QC_HEADPHONES_2ND_GEN, NC700_HEADPHONES]
        );
        assert_eq!(with(|p| p.avrcp_player), [SOUNDLINK_COLOR_II]);
        assert_eq!(with(|p| p.speaker), [SOUNDLINK_COLOR_II]);
        assert!(!quirk(0x0000, |p| p.speaker));
    }

    #[test]
    fn products_checked_against_their_app_have_every_feature_known() {
        for id in [SOUNDLINK_COLOR_II, QC_ULTRA_HEADPHONES] {
            for f in Feature::ALL {
                assert_ne!(
                    support(id, f),
                    Support::Unknown,
                    "{}: {f:?}",
                    product_name(id)
                );
            }
        }
        let unknown: Vec<Feature> = Feature::ALL
            .into_iter()
            .filter(|f| support(NOISE_CANCELLING_20, *f) == Support::Unknown)
            .collect();
        assert_eq!(unknown, [Feature::PartyMode]);
    }

    #[test]
    fn features_have_names() {
        assert_eq!(Feature::SelfVoice.name(), "self voice");
        assert_eq!(Feature::PauseKey.name(), "pause key");
    }

    #[test]
    fn an_unknown_product_is_named_by_its_id() {
        assert_eq!(product_name(0x4099), "Bose product 0x4099");
        assert_eq!(
            product_name(QC_ULTRA_HEADPHONES),
            "QuietComfort Ultra Headphones"
        );
    }

    #[test]
    fn an_unlisted_feature_is_unknown() {
        assert_eq!(
            support(QC45_HEADPHONES, Feature::PartyMode),
            Support::Unknown
        );
        assert_eq!(
            support(SOUNDLINK_COLOR_II, Feature::SelfVoice),
            Support::Unsupported
        );
    }
}
