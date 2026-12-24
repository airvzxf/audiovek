//! QuietComfort Headphones (2nd Gen), product `0x4083`, firmware
//! 10.12.14+gde0210e: audio modes and shortcut, captured on 2026-12-22.

// `MemoryStream` needs `test-util`; see the dev-dependencies in Cargo.toml.
#![cfg(feature = "test-util")]

use audiovek::test_util::MemoryStream;
use std::io::{Read, Write};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use audiovek::protocol::{
    get_audio_mode, get_audio_mode_favorites, get_audio_mode_slot, get_audio_modes_for,
    get_shortcut, reset_audio_mode, set_audio_mode, set_audio_mode_favorites, set_device_shortcut,
    write_audio_mode,
};
use audiovek::{AudioModeFavorites, AudioModeSettings, ImmersiveAudio, ShortcutAction};

const QC2G: u16 = 0x4083;

/// How long a client call may take before the test calls it hung.
const HANG_LIMIT: Duration = Duration::from_secs(5);

fn run_against_device<R, C, D>(device: D, client: C) -> R
where
    R: Send + 'static,
    C: FnOnce(&mut MemoryStream) -> R + Send + 'static,
    D: FnOnce(&mut MemoryStream) + Send + 'static,
{
    let (mut client_end, mut device_end) = MemoryStream::pair();
    let device_thread = thread::spawn(move || device(&mut device_end));
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let result = client(&mut client_end);
        drop(client_end);
        let _ = tx.send(result);
    });
    let result = rx
        .recv_timeout(HANG_LIMIT)
        .expect("the client call hung or panicked");
    device_thread.join().expect("the fake device panicked");
    result
}

fn bytes(hex: &str) -> Vec<u8> {
    hex.split_whitespace()
        .map(|b| u8::from_str_radix(b, 16).expect("hex byte"))
        .collect()
}

fn expect_request(device: &mut MemoryStream, hex: &str) {
    let expected = bytes(hex);
    let mut got = vec![0u8; expected.len()];
    device.read_exact(&mut got).expect("read request");
    assert_eq!(got, expected, "unexpected request bytes");
}

fn answer(device: &mut MemoryStream, hex: &str) {
    device.write_all(&bytes(hex)).expect("write reply");
}

// Captured 48-byte `1f 06` payloads (header length `30`).
const SLOT_0_QUIET: &str = "1f 06 03 30 00 00 01 00 00 01 51 75 69 65 74 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01";
const SLOT_1_AWARE: &str = "1f 06 03 30 01 00 02 00 00 01 41 77 61 72 65 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 02 0a 00 00 00 00 01";
const SLOT_2_IMMERSION: &str = "1f 06 03 30 02 00 22 00 00 01 49 6d 6d 65 72 73 69 6f 6e 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 02 00 00 01";
const SLOT_3_CINEMA: &str = "1f 06 03 30 03 00 24 00 00 00 43 69 6e 65 6d 61 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 00 01";
const SLOT_4_FREE: &str = "1f 06 03 30 04 00 00 01 00 00 4e 6f 6e 65 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 1d 0a 00 00 01 00 01";
const SLOT_10_OCCUPIED: &str = "1f 06 03 30 0a 00 00 01 01 00 53 6c 6f 74 31 30 54 65 73 74 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 1d 03 00 01 01 00 00";

fn free_slot(index: u8) -> Vec<u8> {
    let mut reply = bytes(SLOT_4_FREE);
    reply[4] = index;
    reply
}

#[test]
fn built_in_audio_modes_parse_the_48_byte_payloads() {
    let cases = [
        (0, SLOT_0_QUIET, "Quiet", 10, ImmersiveAudio::Off),
        (1, SLOT_1_AWARE, "Aware", 0, ImmersiveAudio::Off),
        (2, SLOT_2_IMMERSION, "Immersion", 10, ImmersiveAudio::Motion),
        (3, SLOT_3_CINEMA, "Cinema", 10, ImmersiveAudio::Still),
    ];
    for (index, reply, name, noise_cancelling, immersive_audio) in cases {
        let slot = run_against_device(
            move |device| {
                expect_request(device, &format!("1f 06 01 01 {index:02x}"));
                answer(device, reply);
            },
            move |client| get_audio_mode_slot(client, index),
        )
        .unwrap();
        assert!(!slot.editable);
        let mode = slot.mode.expect("built-in mode");
        assert_eq!(mode.name, name);
        assert_eq!(mode.noise_cancelling, noise_cancelling);
        assert_eq!(mode.immersive_audio, immersive_audio);
        assert!(!mode.wind_block);
    }
}

#[test]
fn a_free_slot_reads_as_none() {
    let slot = run_against_device(
        |device| {
            expect_request(device, "1f 06 01 01 04");
            answer(device, SLOT_4_FREE);
        },
        |client| get_audio_mode_slot(client, 4),
    )
    .unwrap();
    assert!(slot.editable);
    assert_eq!(slot.mode, None);
}

#[test]
fn occupied_slot_10_parses_the_48_byte_payload() {
    let slot = run_against_device(
        |device| {
            expect_request(device, "1f 06 01 01 0a");
            answer(device, SLOT_10_OCCUPIED);
        },
        |client| get_audio_mode_slot(client, 10),
    )
    .unwrap();
    assert!(slot.editable);
    assert_eq!(
        slot.mode,
        Some(AudioModeSettings {
            name: "Slot10Test".into(),
            prompt: [0, 0],
            noise_cancelling: 7,
            immersive_audio: ImmersiveAudio::Still,
            wind_block: false,
        })
    );
}

#[test]
fn write_audio_mode_in_slot_10() {
    let mode = AudioModeSettings {
        name: "Slot10Test".into(),
        prompt: [0, 0],
        noise_cancelling: 7,
        immersive_audio: ImmersiveAudio::Still,
        wind_block: false,
    };
    run_against_device(
        |device| {
            expect_request(device, "1f 06 01 01 0a");
            answer(device, SLOT_10_OCCUPIED);
            expect_request(
                device,
                "1f 06 02 27 0a 00 00 53 6c 6f 74 31 30 54 65 73 74 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 03 00 01 00",
            );
            answer(device, SLOT_10_OCCUPIED);
        },
        move |client| write_audio_mode(client, 10, &mode),
    )
    .unwrap();
}

#[test]
fn reset_audio_mode_frees_slot_10() {
    run_against_device(
        |device| {
            expect_request(device, "1f 06 01 01 0a");
            answer(device, SLOT_10_OCCUPIED);
            expect_request(device, "1f 09 05 01 0a");
            answer(device, "1f 09 06 00");
        },
        |client| reset_audio_mode(client, 10),
    )
    .unwrap();
}

#[test]
fn audio_modes_for_includes_an_occupied_slot_10() {
    let modes = run_against_device(
        |device| {
            for (index, reply) in [
                (0, SLOT_0_QUIET),
                (1, SLOT_1_AWARE),
                (2, SLOT_2_IMMERSION),
                (3, SLOT_3_CINEMA),
            ] {
                expect_request(device, &format!("1f 06 01 01 {index:02x}"));
                answer(device, reply);
            }
            for index in 4..10 {
                expect_request(device, &format!("1f 06 01 01 {index:02x}"));
                device.write_all(&free_slot(index)).unwrap();
            }
            expect_request(device, "1f 06 01 01 0a");
            answer(device, SLOT_10_OCCUPIED);
        },
        |client| get_audio_modes_for(client, 11),
    )
    .unwrap();
    assert_eq!(
        modes,
        vec![
            (0, "Quiet".to_string()),
            (1, "Aware".to_string()),
            (2, "Immersion".to_string()),
            (3, "Cinema".to_string()),
            (10, "Slot10Test".to_string()),
        ]
    );
}

#[test]
fn audio_modes_for_reads_eleven_slots() {
    let modes = run_against_device(
        |device| {
            for (index, reply) in [
                (0, SLOT_0_QUIET),
                (1, SLOT_1_AWARE),
                (2, SLOT_2_IMMERSION),
                (3, SLOT_3_CINEMA),
            ] {
                expect_request(device, &format!("1f 06 01 01 {index:02x}"));
                answer(device, reply);
            }
            for index in 4..11 {
                expect_request(device, &format!("1f 06 01 01 {index:02x}"));
                device.write_all(&free_slot(index)).unwrap();
            }
        },
        |client| get_audio_modes_for(client, 11),
    )
    .unwrap();
    assert_eq!(
        modes,
        vec![
            (0, "Quiet".to_string()),
            (1, "Aware".to_string()),
            (2, "Immersion".to_string()),
            (3, "Cinema".to_string()),
        ]
    );
}

#[test]
fn set_audio_mode_switches_between_quiet_and_aware() {
    run_against_device(
        |device| {
            expect_request(device, "1f 03 05 02 01 00");
            answer(device, "1f 03 03 01 01");
            expect_request(device, "1f 03 01 00");
            answer(device, "1f 03 03 01 01");
            expect_request(device, "1f 03 05 02 00 00");
            answer(device, "1f 03 03 01 00");
        },
        |client| {
            set_audio_mode(client, 1)?;
            assert_eq!(get_audio_mode(client)?, 1);
            set_audio_mode(client, 0)
        },
    )
    .unwrap();
}

#[test]
fn set_audio_mode_switches_to_slot_10() {
    run_against_device(
        |device| {
            expect_request(device, "1f 03 05 02 0a 00");
            answer(device, "1f 03 03 01 0a");
            expect_request(device, "1f 03 01 00");
            answer(device, "1f 03 03 01 0a");
        },
        |client| {
            set_audio_mode(client, 10)?;
            assert_eq!(get_audio_mode(client)?, 10);
            Ok::<(), audiovek::BoseError>(())
        },
    )
    .unwrap();
}

#[test]
fn shortcut_actions_are_written_and_read_back() {
    run_against_device(
        |device| {
            expect_request(device, "01 09 02 03 80 09 10");
            answer(device, "01 09 03 0b 80 09 10 00 09 40 02 00 00 00 00");
            expect_request(device, "01 09 01 00");
            answer(device, "01 09 03 0b 80 09 10 00 09 40 02 00 00 00 00");
        },
        |client| {
            set_device_shortcut(client, QC2G, ShortcutAction::Spotify)?;
            assert_eq!(get_shortcut(client)?, ShortcutAction::Spotify);
            Ok::<(), audiovek::BoseError>(())
        },
    )
    .unwrap();
}

#[test]
fn audio_mode_favorites_read_the_11_slot_mask() {
    let favorites = run_against_device(
        |device| {
            expect_request(device, "1f 08 01 00");
            answer(device, "1f 08 03 03 0b 00 07");
        },
        get_audio_mode_favorites,
    )
    .unwrap();
    assert_eq!(
        favorites,
        AudioModeFavorites {
            slot_count: 11,
            mask: 0x0007,
        }
    );
    assert_eq!(favorites.iter().collect::<Vec<_>>(), vec![0, 1, 2]);
}

/// A made-up reply: the device was only seen to drop these bits itself.
#[test]
fn audio_mode_favorites_read_drops_bits_outside_the_slot_count() {
    let read = |reply: &'static str| {
        run_against_device(
            move |device| {
                expect_request(device, "1f 08 01 00");
                answer(device, reply);
            },
            get_audio_mode_favorites,
        )
    };
    let favorites = read("1f 08 03 03 0b 0f ff").unwrap();
    assert_eq!(favorites.mask, 0x07ff);
    let favorites = read("1f 08 03 03 0b 08 00").unwrap();
    assert_eq!(favorites.mask, 0);
    assert!(favorites.is_empty());
    assert_eq!(read("1f 08 03 03 10 ff ff").unwrap().mask, 0xffff);
    assert_eq!(read("1f 08 03 03 00 ff ff").unwrap().mask, 0);
    assert!(read("1f 08 03 03 11 00 07").is_err());
}

#[test]
fn audio_mode_favorites_write_and_confirm() {
    let favorites = AudioModeFavorites {
        slot_count: 11,
        mask: 0x000f,
    };
    run_against_device(
        |device| {
            expect_request(device, "1f 08 02 03 0b 00 0f");
            answer(device, "1f 08 03 03 0b 00 0f");
        },
        move |client| set_audio_mode_favorites(client, &favorites),
    )
    .unwrap();
}

#[test]
fn audio_mode_favorites_write_rejects_bits_outside_the_slot_count() {
    let favorites = AudioModeFavorites {
        slot_count: 11,
        mask: 0x0800,
    };
    let result = set_audio_mode_favorites(&mut MemoryStream::pair().0, &favorites);
    assert!(matches!(
        result,
        Err(audiovek::BoseError::InvalidArgument(_))
    ));
}

#[test]
fn audio_mode_favorites_write_reports_a_mismatch() {
    let favorites = AudioModeFavorites {
        slot_count: 11,
        mask: 0x000f,
    };
    let result = run_against_device(
        |device| {
            expect_request(device, "1f 08 02 03 0b 00 0f");
            answer(device, "1f 08 03 03 0b 00 07");
        },
        move |client| set_audio_mode_favorites(client, &favorites),
    );
    assert!(matches!(
        result,
        Err(audiovek::BoseError::UnconfirmedValue { .. })
    ));
}

#[test]
fn audio_mode_favorites_from_indices_round_trips() {
    let favorites = AudioModeFavorites::from_indices(11, [0, 1, 2]).unwrap();
    assert_eq!(favorites.mask, 0x0007);
    assert!(favorites.contains(1));
    assert!(!favorites.contains(3));
    assert!(AudioModeFavorites::from_indices(11, [11]).is_err());
}
