//! No reply from the device makes a function of `protocol` that reads
//! from it panic or wait for ever.
//!
//! The first byte of the input picks the function from [`READERS`] and
//! the rest is what the device sends, as raw packets one after another.
//! The setters are left out: they decode their replies with the same
//! code, and some of them wait on purpose. Two are in:
//! `set_audio_mode_favorites`, which compares the reply with the mask it
//! sent, and `connect_device`, for its own loop over the replies. The
//! questions it asks from 1 s after the PROCESSING are out of reach
//! here: the device has closed by then.
#![no_main]

use std::io::{Read, Write};
use std::net::Shutdown;
use std::sync::mpsc::{self, Sender};
use std::sync::LazyLock;
use std::thread;

use audiovek::protocol;
use audiovek::test_util::MemoryStream;
use audiovek::types::MAX_AUDIO_MODES;
use audiovek::{AudioModeFavorites, BdAddr, BoseError, NoiseCancelling};
use libfuzzer_sys::{fuzz_mutator, fuzz_target, fuzzer_mutate};

/// The paired device asked about; a reply has to repeat its address.
const PEER: BdAddr = BdAddr {
    b: [0x11, 0x22, 0x33, 0x44, 0x55, 0x66],
};

/// The audio mode slot asked about; a reply has to repeat its number.
const SLOT: u8 = 0;

/// `get_device_status` asks for the device id first.
const DEVICE_STATUS_REQUESTS: usize = 2;

/// Operator of a PROCESSING packet, which announces the reply.
const OP_PROCESSING: u8 = 0x07;

/// Reply with one audio mode slot, which holds the mode "Quiet".
macro_rules! slot {
    ($index:literal) => {
        concat!(
            "1f 06 03 2f ",
            $index,
            " 00 01 00 00 01 51 75 69 65 74 00 00 00 00 00 00 00 00 00 00 00 00 ",
            "00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 "
        )
    };
}

/// Music status: the play state, then title, artist and album.
const MUSIC_STATUS: &str = "05 02 07 00 05 04 03 03 01 00 c8 05 06 03 02 00 41 \
                            05 06 03 02 01 42 05 06 03 02 02 43 05 02 06 00";

/// The device id, then the status dump of a QC35 II, firmware 4.8.1,
/// with a shorter name.
const DEVICE_STATUS: &str = "00 03 03 03 40 20 02 01 01 07 00 01 02 03 05 00 42 6f 73 65 \
                             01 03 03 05 a6 00 04 cf de 01 04 03 01 14 01 06 03 02 01 0b \
                             01 09 03 04 10 04 01 07 01 0b 03 03 01 01 0f 01 01 06 00";

/// Runs one function on the client's end; whether it decoded a reply.
type Reader = fn(&mut MemoryStream) -> bool;

/// Every public function of `protocol` that reads from the device
/// without changing anything on it, and the two functions named at the top,
/// after the most requests it sends and a reply it decodes (the layouts of
/// `docs/protocol.md`, with made-up names and addresses). `send_packet`,
/// which decodes nothing, and the two that only wrap another one
/// (`get_active_device`, `get_device_info`) are left out.
const READERS: &[(usize, &str, Reader)] = &[
    // These three send no request: they read what is already waiting.
    (0, "05 05 03 02 64 3c", |io| {
        matches!(protocol::take_volume_change(io), Ok(Some(_)))
    }),
    (0, "05 05 03 02 19 0c 01 06 03 02 03 0b", |io| {
        protocol::take_device_changes(io)
            .is_ok_and(|changes| changes.volume.is_some() && changes.noise_cancelling.is_some())
    }),
    (0, "05 04 03 03 01 00 c8 02 02 03 01 50", |io| {
        let mut packets = 0;
        while let Ok(Some(_)) = protocol::read_notification(io) {
            packets += 1;
        }
        packets > 0
    }),
    (1, "01 05 03 03 0b 0a 01", |io| {
        protocol::probe(io, 0x01, 0x05).is_ok()
    }),
    (1, "00 03 03 03 40 20 02", |io| {
        protocol::get_device_id(io).is_ok()
    }),
    (1, "00 05 03 05 31 2e 36 2e 37", |io| {
        protocol::get_firmware_version(io).is_ok()
    }),
    (1, "00 07 03 04 30 31 32 33", |io| {
        protocol::get_serial_number(io).is_ok()
    }),
    (1, "02 02 03 04 64 ff ff 00", |io| {
        protocol::get_battery_level(io).is_ok()
    }),
    (1, "05 05 03 02 64 3c", |io| {
        protocol::get_volume(io).is_ok()
    }),
    (1, "05 01 03 09 00 02 01 11 22 33 44 55 66", |io| {
        protocol::get_active_source(io).is_ok()
    }),
    (1, MUSIC_STATUS, |io| protocol::get_music_status(io).is_ok()),
    (1, "00 06 03 06 11 22 33 44 55 66", |io| {
        protocol::get_device_bd_addr(io).is_ok()
    }),
    (DEVICE_STATUS_REQUESTS, DEVICE_STATUS, |io| {
        protocol::get_device_status(io).is_ok()
    }),
    (1, "04 08 03 01 01", |io| protocol::get_pairing(io).is_ok()),
    (1, "01 0b 03 03 01 01 0f", |io| {
        protocol::get_self_voice(io).is_ok()
    }),
    (1, "01 05 03 03 0b 0a 01", |io| {
        protocol::get_noise_cancelling_steps(io).is_ok()
    }),
    (1, "01 0e 03 01 01", |io| {
        protocol::get_remember_noise_cancelling(io).is_ok()
    }),
    (1, "01 14 03 01 01", |io| {
        protocol::get_motion_auto_off(io).is_ok()
    }),
    (1, "01 0f 03 04 02 00 05 0a", |io| {
        protocol::get_noise_cancelling_favorites(io).is_ok()
    }),
    (
        1,
        "04 04 03 0d 01 11 22 33 44 55 66 01 02 03 04 05 06",
        |io| protocol::get_paired_devices(io).is_ok(),
    ),
    (
        1,
        "04 05 03 0e 11 22 33 44 55 66 c4 40 0d 01 42 6f 73 65",
        |io| protocol::get_paired_device(io, PEER).is_ok(),
    ),
    // The late ERROR of a connect: with no reply at all it succeeds, so a
    // RESULT would not tell that the reply got here.
    (
        1,
        "04 01 07 06 11 22 33 44 55 66 04 01 04 07 0d 11 22 33 44 55 66",
        |io| {
            matches!(
                protocol::connect_device(io, PEER),
                Err(BoseError::DeviceError { code: 0x0d, .. })
            )
        },
    ),
    (1, "1f 03 03 01 01", |io| {
        protocol::get_audio_mode(io).is_ok()
    }),
    (1, slot!("00"), |io| {
        protocol::get_audio_mode_name(io, SLOT).is_ok()
    }),
    (
        MAX_AUDIO_MODES as usize,
        concat!(slot!("00"), slot!("01"), "1f 06 04 01 08"),
        |io| protocol::get_audio_modes(io).is_ok(),
    ),
    (1, slot!("00"), |io| {
        protocol::get_audio_mode_slot(io, SLOT).is_ok()
    }),
    (1, "1f 08 03 03 0b 00 07", |io| {
        protocol::get_audio_mode_favorites(io).is_ok()
    }),
    (1, "1f 08 03 03 0b 00 07", |io| {
        let favorites = AudioModeFavorites {
            slot_count: 11,
            mask: 0x0007,
        };
        protocol::set_audio_mode_favorites(io, &favorites).is_ok()
    }),
    (1, "04 0b 03 01 01", |io| {
        protocol::get_party_mode(io).is_ok()
    }),
    (1, "01 03 03 07 e1 00 01 81 5e 01 01", |io| {
        protocol::get_battery_prompt(io).is_ok()
    }),
    (1, "01 07 03 0c f6 0a 00 00 f6 0a 00 01 f6 0a 00 02", |io| {
        protocol::get_equalizer(io).is_ok()
    }),
    (1, "05 0f 03 01 01", |io| {
        protocol::get_immersive_audio(io).is_ok()
    }),
    (1, "01 18 03 01 01", |io| {
        protocol::get_auto_play_pause(io).is_ok()
    }),
    (1, "01 1b 03 01 01", |io| {
        protocol::get_auto_answer_calls(io).is_ok()
    }),
    (1, "1f 05 03 01 01", |io| {
        protocol::get_remember_audio_mode(io).is_ok()
    }),
    (1, "01 09 03 04 10 04 01 07", |io| {
        protocol::get_shortcut(io).is_ok()
    }),
];

/// The replies of [`READERS`] as bytes.
static KNOWN_REPLIES: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let byte = |text: &str| u8::from_str_radix(text, 16).unwrap();
    READERS
        .iter()
        .map(|(_, hex, _)| hex.split_whitespace().map(byte).collect())
        .collect()
});

fuzz_target!(init: check_known_replies(), |data: &[u8]| {
    let Some((&pick, bytes)) = data.split_first() else {
        return;
    };
    let (requests, _, read) = READERS[usize::from(pick) % READERS.len()];
    with_device(requests, bytes, read);
});

// From nothing, a minute is too short to guess the headers of so many
// functions. One time in eight start again from a known reply, whole or
// with one of its packets cut short, before the usual mutation.
fuzz_mutator!(|data: &mut [u8], size: usize, max_size: usize, seed: u32| {
    let mut left = seed as usize;
    let mut below = |n: usize| {
        let value = left % n;
        left /= n;
        value
    };
    let mut size = size;
    if below(8) == 0 {
        let pick = below(READERS.len());
        let mut reply = KNOWN_REPLIES[pick].clone();
        if below(2) == 0 {
            let mut starts = vec![0];
            while let Some(next) = packet_end(&reply, starts[starts.len() - 1]) {
                starts.push(next);
            }
            // The last one is the end of the reply.
            let start = starts[below(starts.len() - 1)];
            let length = usize::from(reply[start + 3]);
            let kept = below(length + 1);
            reply[start + 3] = kept as u8;
            reply.drain(start + 4 + kept..start + 4 + length);
        }
        if reply.len() < max_size {
            data[0] = pick as u8;
            data[1..=reply.len()].copy_from_slice(&reply);
            size = 1 + reply.len();
        }
    }
    fuzzer_mutate(data, size, max_size)
});

/// The device's end of a connection, the requests to answer, the bytes
/// to send and where to tell that the connection is over.
type Job = (MemoryStream, usize, Vec<u8>, Sender<()>);

/// The thread that plays the device in every connection, one after
/// another: a thread for each input would make the runs several times
/// slower.
static DEVICE: LazyLock<Sender<Job>> = LazyLock::new(|| {
    let (sender, jobs) = mpsc::channel::<Job>();
    thread::spawn(move || {
        for (mut device, requests, bytes, over) in jobs {
            play_device(&mut device, requests, &bytes);
            // Keep the reading side open until the client closes: a
            // request sent after the last reply would fail or not by
            // chance.
            while read_request(&mut device).is_some() {}
            drop((device, bytes));
            over.send(()).unwrap();
        }
    });
    sender
});

/// Runs `read` against a device that sends `bytes`.
fn with_device<R>(requests: usize, bytes: &[u8], read: impl FnOnce(&mut MemoryStream) -> R) -> R {
    let (mut client, mut device) = MemoryStream::pair();
    if requests == 0 {
        play_device(&mut device, requests, bytes);
        return read(&mut client);
    }
    let (over, wait) = mpsc::channel();
    DEVICE
        .send((device, requests, bytes.to_vec(), over))
        .unwrap();
    let result = read(&mut client);
    drop(client);
    // The code the device still runs has to count for this input, not
    // for the next one.
    wait.recv().unwrap();
    result
}

/// The device: answers up to `requests` requests with `bytes`, then
/// closes its writing side, so a function that wants more bytes finds
/// the end of the stream instead of waiting for ever.
///
/// `bose_send` drops the bytes already waiting before it writes a
/// request, so each reply is written once its request has been read.
/// A request gets the packets up to its own reply, and the last one
/// gets everything left.
fn play_device(device: &mut MemoryStream, requests: usize, mut bytes: &[u8]) {
    for request in 1..=requests {
        let Some(function) = read_request(device) else {
            return;
        };
        if request == requests {
            break;
        }
        let Some(end) = reply_end(bytes, function) else {
            break;
        };
        let (reply, rest) = bytes.split_at(end);
        device.write_all(reply).unwrap();
        bytes = rest;
    }
    device.write_all(bytes).unwrap();
    device.shutdown(Shutdown::Write).unwrap();
}

/// Reads one request and returns its block and function; `None` when
/// the client has closed.
fn read_request(device: &mut MemoryStream) -> Option<[u8; 2]> {
    let mut header = [0u8; 4];
    device.read_exact(&mut header).ok()?;
    let mut payload = vec![0u8; usize::from(header[3])];
    device.read_exact(&mut payload).ok()?;
    Some([header[0], header[1]])
}

/// Where the reply to a request for `function` ends in `bytes`: after
/// the first whole packet of that function other than PROCESSING, the
/// one that `protocol` takes as the reply. `None` when there is none.
fn reply_end(bytes: &[u8], function: [u8; 2]) -> Option<usize> {
    let mut start = 0;
    loop {
        let end = packet_end(bytes, start)?;
        if bytes[start..start + 2] == function && bytes[start + 2] != OP_PROCESSING {
            return Some(end);
        }
        start = end;
    }
}

/// Where the packet that starts at `start` ends; `None` when it is not
/// whole.
fn packet_end(bytes: &[u8], start: usize) -> Option<usize> {
    let end = start + 4 + usize::from(*bytes.get(start + 3)?);
    (end <= bytes.len()).then_some(end)
}

/// Every input would pass if the replies were lost on their way, so
/// before the first one check that each function decodes its known
/// reply, and the values that two of them get.
fn check_known_replies() {
    for (index, (requests, hex, read)) in READERS.iter().enumerate() {
        let decoded = with_device(*requests, &KNOWN_REPLIES[index], read);
        assert!(decoded, "reader {index} did not decode {hex}");
    }

    let volume = [0x05, 0x05, 0x03, 0x02, 0x64, 0x3c];
    let volume = with_device(1, &volume, protocol::get_volume).unwrap();
    assert_eq!((volume.level, volume.max), (60, 100));

    let status = READERS
        .iter()
        .position(|(_, hex, _)| *hex == DEVICE_STATUS)
        .unwrap();
    let status = with_device(
        DEVICE_STATUS_REQUESTS,
        &KNOWN_REPLIES[status],
        protocol::get_device_status,
    )
    .unwrap();
    assert_eq!(status.device_id, 0x4020);
    assert_eq!(status.name, "Bose");
    assert_eq!(status.language, 0xa6);
    assert_eq!(status.minutes, Some(20));
    assert_eq!(status.level, NoiseCancelling::High);
}
