//! Pins which products each `has_*` predicate accepts, so a change in
//! how the capabilities are stored cannot change who gets a feature.

use audiovek::protocol::{
    has_audio_mode_favorites, has_audio_modes, has_auto_answer, has_auto_play_pause,
    has_battery_prompt, has_custom_audio_modes, has_equalizer, has_immersive_audio,
    has_nc_settings, has_noise_cancelling, has_noise_cancelling_steps, has_pairing_toggle,
    has_party_mode, has_self_voice, has_shortcut, shortcut_button, shortcut_event,
};

const QC35: u16 = 0x4014;
const QC35_II: u16 = 0x4020;
const NC_0C: u16 = 0x400c;
const SLC_II: u16 = 0x400d;
const QC_ULTRA: u16 = 0x4066;
const QC45: u16 = 0x4039;
const NC700: u16 = 0x4024;
const QC2G: u16 = 0x4083;

/// Every known product plus a few unknown ids.
const IDS: [u16; 11] = [
    QC35, QC35_II, NC_0C, SLC_II, QC_ULTRA, QC45, NC700, QC2G, 0x0000, 0x4021, 0xffff,
];

type Predicate = fn(u16) -> bool;

const MATRIX: [(&str, Predicate, &[u16]); 15] = [
    (
        "noise_cancelling",
        has_noise_cancelling,
        &[QC35, QC35_II, NC_0C],
    ),
    (
        "noise_cancelling_steps",
        has_noise_cancelling_steps,
        &[NC700],
    ),
    ("nc_settings", has_nc_settings, &[NC700]),
    (
        "self_voice",
        has_self_voice,
        &[QC35, QC35_II, QC_ULTRA, QC45, NC700, QC2G],
    ),
    ("audio_modes", has_audio_modes, &[QC_ULTRA, QC45, QC2G]),
    (
        "custom_audio_modes",
        has_custom_audio_modes,
        &[QC_ULTRA, QC2G],
    ),
    (
        "audio_mode_favorites",
        has_audio_mode_favorites,
        &[QC_ULTRA, QC2G],
    ),
    ("equalizer", has_equalizer, &[QC_ULTRA, QC45, NC700, QC2G]),
    ("battery_prompt", has_battery_prompt, &[QC_ULTRA]),
    ("immersive_audio", has_immersive_audio, &[QC_ULTRA]),
    ("auto_play_pause", has_auto_play_pause, &[QC_ULTRA]),
    ("auto_answer", has_auto_answer, &[QC_ULTRA]),
    (
        "shortcut",
        has_shortcut,
        &[QC35_II, QC_ULTRA, QC45, NC700, QC2G],
    ),
    (
        "pairing_toggle",
        has_pairing_toggle,
        &[QC35, QC35_II, SLC_II, QC_ULTRA, NC700, QC2G],
    ),
    ("party_mode", has_party_mode, &[SLC_II]),
];

#[test]
fn every_predicate_accepts_exactly_its_products() {
    for (name, predicate, products) in MATRIX {
        for id in IDS {
            assert_eq!(
                predicate(id),
                products.contains(&id),
                "has_{name}(0x{id:04x})"
            );
        }
    }
}

#[test]
fn shortcut_event_is_05_on_the_nc700_04_on_the_qc35_ii_and_09_elsewhere() {
    for id in IDS {
        let expected = match id {
            NC700 => 0x05,
            QC35_II => 0x04,
            _ => 0x09,
        };
        assert_eq!(shortcut_event(id), expected, "0x{id:04x}");
    }
}

#[test]
fn shortcut_button_is_10_on_the_qc35_ii_and_80_elsewhere() {
    for id in IDS {
        let expected = if id == QC35_II { 0x10 } else { 0x80 };
        assert_eq!(shortcut_button(id), expected, "0x{id:04x}");
    }
}
