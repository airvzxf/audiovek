# The Bose Connect protocol

What is known about the protocol, packet by packet, with the device and
firmware each observation comes from. The library implements it in
`crates/audiovek/src/protocol.rs`; each command below names the
Rust call that sends it.

Firmware-update notes (not part of the control protocol) stay in
[`DEVELOPMENT.md`](../DEVELOPMENT.md).

## Contents

* [Conventions](#conventions)
* [Connection](#connection)
* [From Rust](#from-rust)
* [Block 00: device identity](#block-00-device-identity)
* [Block 01: settings](#block-01-settings)
* [Block 02: battery](#block-02-battery)
* [Block 04: paired devices](#block-04-paired-devices)
* [Block 05: media and volume](#block-05-media-and-volume)
* [Block 09: notifications](#block-09-notifications)
* [Block 1f: audio modes (QC Ultra, QC45, QuietComfort Headphones (2nd Gen))](#block-1f-audio-modes-qc-ultra-qc45-quietcomfort-headphones-2nd-gen)
* [Other blocks (QC Ultra)](#other-blocks-qc-ultra)
* [Device notes](#device-notes)

## Conventions

`>` means a packet sent to the device, `<` a packet received. Bytes are
hexadecimal.

Every packet is a 4-byte header followed by a payload:

```text
block  function  operator  length  payload (length bytes)
```

Operators seen:

| Operator | Meaning    | Direction                                                      |
| -------- | ---------- | -------------------------------------------------------------- |
| `01`     | GET        | request                                                        |
| `02`     | SET        | request                                                        |
| `03`     | STATUS     | reply with the current value                                   |
| `04`     | ERROR      | reply; the first payload byte is a code                        |
| `05`     | (action)   | request that starts an action: status dump, connect, media key |
| `06`     | RESULT     | reply; the action finished                                     |
| `07`     | PROCESSING | reply; more packets follow                                     |

The library reads every reply from its header (`check_reply` and
`read_response` in `protocol.rs`), including the commands whose C code
compared a fixed acknowledgement; the bytes sent are the C ones. A
packet for another `block.function` is a notification and is skipped,
ERROR becomes `BoseError::DeviceError`, PROCESSING is skipped. Before
each request the bytes still waiting in the socket are dropped
(`BoseIo::bose_send`).

Error codes seen (first payload byte of an ERROR packet):

| Code | Meaning (inferred)               | Where                                                                                    |
| ---- | -------------------------------- | ---------------------------------------------------------------------------------------- |
| `01` | unknown                          | GET `04 0b` (party mode) on a QC35 II                                                    |
| `03` | block does not exist             | GET `xx 00` of an unknown block (QC Ultra)                                               |
| `04` | function does not exist          | unknown functions (QC Ultra)                                                             |
| `05` | function cannot be read this way | e.g. `00 04`, `1f 01`; SET `01 05` (QC Ultra)                                            |
| `06` | value out of range               | volume, equalizer; audio-mode slot ≥ 4 (QC45)                                            |
| `08` | invalid slot / not available now | audio-mode slot ≥ 10; `01 05` while the mode is modified (QC Ultra)                      |
| `0b` | not a paired source              | connect to the device's own or an unknown address (all three)                            |
| `0c` | function locked / busy           | media keys and the equalizer on the QC Ultra, see below; music status with unknown music |
| `0d` | a started action failed          | connect to its own address, after PROCESSING (QC Ultra)                                  |
| `18` | access denied                    | blocks `08`, `16`–`1a` (QC Ultra); probably need authentication                          |

### Unsolicited packets

Devices send packets nobody asked for, on the same connection:

* the SoundLink Color II answers `05 05 02 01 14` (volume) twice;
* `05 01` active-source changes after a connect or disconnect;
* after a media key, the play state (`05 04`) and the new track
  (`05 06`: title `00`, artist `01`, album `02`), sometimes twice:

```text
< 05 03 07 00  05 03 06 00
< 05 04 03 03 01 00 c8
< 05 06 07 00
< 05 06 03 13 00 "Summertime Sadness"
< 05 06 03 0d 01 "Lana Del Rey"
< 05 06 03 35 02 "Born To Die - The Paradise Edition (Special Version)"
< 05 06 06 00
```

The QC Ultra sent none of these to the laptop while the user paused
and skipped tracks on the phone for 75 s (channel 1, Bose app on the
phone holding channel 2): it seems to notify only the client that
asked.

## Connection

RFCOMM. The library tries channel 8 first (QC35, SoundLink Color II),
then 2, then 1 (QC Ultra: SDP service "SPPS De" on channels 1 and 2,
one client per channel; the phone's Bose app holds one of them,
whichever it got first). It repeats that sequence up to 3 times, 1 s
apart. The receive timeout is 1 s.

A device that is switched off or out of range does not answer on any
channel: `connect()` fails with `EHOSTDOWN` (the page timed out) or,
when the 5 s send timeout ends first, `EINPROGRESS`. The library then
skips channels 2 and 1 and reports `BoseError::Unreachable` after its
3 attempts on channel 8: 17.4 s with a QC35 II switched off or out of
range and with a QC Ultra switched off, against 48.2 s for the same
QC35 II when every channel was tried (2026-12-11).

Only two `connect()` errors move on to the next channel and are
retried. A device that does not answer and a Bluetooth link set up or
torn down at the same moment are retried on the same channel. Any other
error fails at once. Verified on a QC35 II, firmware 4.8.1, and a QC
Ultra, firmware 1.6.7, on 2026-12-11:

* `ECONNREFUSED`: the device does not serve the channel (2 and 1 on
  the QC35 II, 8 on the QC Ultra), or another device holds it. The
  phone's Bose app held channel 1 of the QC Ultra, which connected once
  the app was stopped. Next channel, then retried.
* `EBUSY`: another connection from this computer holds the channel, or
  it closed a moment ago (for 0.16 s on the QC35 II, 0.26 s on the QC
  Ultra). Next channel, then retried. Also seen with a SoundLink Color
  II, firmware 4.0.1, that switched itself off as a session closed: the
  next command failed with it 12.6 s (2026-12-23) and 13.1 s
  (2026-12-24) after it started. This computer kept the Bluetooth link
  for up to 20 s after the speaker was gone; from then on, a command
  ends in `BoseError::Unreachable`.
* `EALREADY`: the QC35 II answered it to 11 of 96 connections opened
  0.4 s after a close. The kernel reports a link being set up or torn
  down as `EALREADY`, `ECONNRESET` or `ECONNABORTED` (HCI status `0x0b`,
  `0x13` to `0x15`, `0x16`); only `EALREADY` was seen. Retried on the
  same channel.
* `EHOSTUNREACH`: this computer's Bluetooth adapter is switched off.
  Fails at once: the CLI gives up in 3 ms, against 2.0 s and nine
  attempts before.

When every channel fails, the library reports the first `EBUSY`
rather than the refusals after it, because it tells that a connection
from this computer (the GUI, for example) holds a channel.

### Windows

On Windows (experimental) the library first looks up the serial ports
(SPP, service class `0x1101`) that the device publishes in its service
records (SDP), in the records Windows keeps for a paired device, or on
the device when Windows has none of its records. It tries their
channels first, in their order, because there a refused channel 8 holds
up the next connection, and then those of 8, 2 and 1 not tried yet, in
case the records Windows keeps are out of date. Only an RFCOMM record
gives a channel: the port of an L2CAP record is a PSM. Verified on
Windows 11 with an Intel AC 9260 adapter on 2026-12-19:

* QC Ultra, firmware 1.6.7: publishes channels 1 and 2 ("SPPS De") and
  nothing on channel 8. With channel 8 tried first, channel 2 connected
  after 20.1 s; on its own, a connection takes under 0.1 s.
* QC35 II, firmware 4.8.1: publishes no serial port, its channel 8
  included (its RFCOMM records are on channels 10, 11, 20, 21 and 27),
  yet serves the protocol on channel 8 (connected in 65 to 77 ms).
  Asking it takes 0.35 to 0.76 s, and the records Windows keeps 1 to
  4 ms: once Windows has them, the library does not ask it again, and
  tries 8, 2 and 1.
  In pairing mode it did not answer at all (`WSAETIMEDOUT` after
  5.1 s).
* SoundLink Color II, firmware 4.0.1 (2026-12-21): publishes no serial
  port (its only RFCOMM record is the hands-free one, on channel 10),
  and serves the protocol on channel 8. With its records already kept
  by Windows, a command took 0.09 to 0.10 s with the link up and about
  0.7 s (1.2 s once) when it had to bring the link up.
  It switches itself off at the same limit as from Linux (see
  [SoundLink Color II](#soundlink-color-ii)).

Windows keeps the records of a device whose services it has set up (a
node for each, such as A2DP and HFP, under the device). Looking up the
serial ports on the device, as the library does, added nothing to them
on a QC35 II and a QC Ultra: after the QC Ultra was paired with the
Win32 Bluetooth API, which set up none of its services, the library
asked the device at every connection (CLI: 147 to 178 ms with the link
up), and Windows still had none of its records afterwards.

A lookup on the device by the L2CAP protocol (`0x0100`), which the
library does not do, did add them on a SoundLink Color II, although
Windows had set up none of its services: it returned 4 records, the
same lookup in the records Windows keeps, empty until then, returned
them right after, and none of the library's 10 connections of the next
66 s asked the speaker again (USB capture of one run, 2026-12-21). On
another SoundLink Color II (firmware 4.0.1, 2026-12-23), also with none
of its services set up and no records kept, not even after looking up
the serial ports on the device, the same lookup added the same 4
records, and the lookup in the records Windows keeps still returned them
30 minutes later without asking the speaker again. How much longer
Windows keeps them is not known.

Winsock reports a refused channel as `WSAEHOSTDOWN` (Linux:
`ECONNREFUSED`), a busy one as `WSAEADDRINUSE`, a device that does not
answer as `WSAETIMEDOUT` (the page times out after 5.12 s), a link
being set up or torn down as `WSAENETUNREACH` and a switched-off
adapter as `WSAENETDOWN`. Since one `connect()` can take 20 s there, no
new attempt starts more than 30 s after the first.

Every connection starts with the handshake (C):

```text
> 00 01 01 00
< 00 01 03 05 ...
```

Limits observed:

* The QC Ultra refuses a new connection for about a second after the
  previous one closed.
* The SoundLink Color II switches itself off at its 10th connection to
  channel 8, whichever device opens it, or at its 9th while its
  phonebook (PBAP) and remote control (AVRCP) channels are open; its
  power button does not reset the count. See
  [SoundLink Color II](#soundlink-color-ii).
* A SoundLink Color II keeps at most two connections. Asking it to
  connect a third source drops one of the others, the laptop included.

## From Rust

`BoseDevice` opens the connection, runs the handshake and exposes one
method per command. Keep one `BoseDevice` for a whole session instead
of reconnecting per command (see the SoundLink Color II limit).

```rust
use audiovek::{BoseDevice, BoseError, MediaKey};

fn main() -> Result<(), BoseError> {
    let mut device = BoseDevice::open("AA:BB:CC:DD:EE:FF")?;

    let (product, _index) = device.device_id()?;
    println!("product {product:#06x}, firmware {}", device.firmware_version()?);
    println!("battery {} %", device.battery_level()?);

    match device.send_media_key(MediaKey::Next) {
        Err(BoseError::DeviceError { code, .. }) => println!("refused, code {code:#04x}"),
        other => other?,
    }
    Ok(())
}
```

The protocol functions are also public and generic over the `BoseIo`
transport, which is how the tests drive them over the in-memory
`MemoryStream` of the `test-util` feature:

```rust
use audiovek::protocol::get_battery_level;
use audiovek::test_util::MemoryStream;

fn battery(stream: &mut MemoryStream) -> audiovek::BoseResult<u8> {
    get_battery_level(stream)
}
```

## Block 00: device identity

### `00 03` device id (C) — `device_id()`

```text
> 00 03 01 00
< 00 03 03 03 pp pp ii
# pppp: product id, big endian. ii: index.
```

Product ids seen: `4014`, `4020` (QC35 series), `400c` (noise
cancelling, from the C code), `400d` (SoundLink Color II), `4066` (QC
Ultra), `4039` (QC45), `4024` (NC 700), `4083` (QuietComfort Headphones
(2nd Gen)).

### `00 05` firmware version — `firmware_version()`

Length taken from the header: 5 characters on the QC35 (`1.3.2`),
longer on the QC Ultra:

```text
> 00 05 01 00
< 00 05 03 0e 31 2e 36 2e 37 2b 67 36 65 62 61 62 64 32
# "1.6.7+g6ebabd2"
```

### `00 06` own Bluetooth address — `device_bd_addr()`

No C counterpart. Captured on a SoundLink Color II (4.0.1):

```text
> 00 06 01 00
< 00 06 03 06 04 52 c7 ba 68 0d
# the speaker's own address, 04:52:C7:BA:68:0D
```

### `00 07` serial number (C) — `serial_number()`

```text
> 00 07 01 00
< 00 07 03 ll <ll bytes of ASCII>
```

## Block 01: settings

### `01 01` status dump — `device_status()`

```text
> 01 01 05 00
< 01 01 07 00
< 01 xx 03 ll ...      # one STATUS packet per setting
< 01 01 06 00
```

The library reads the name (`01 02`), language (`01 03`), auto-off
(`01 04`) and noise cancelling (`01 06`) and skips the rest.

QC35 II, firmware 4.8.1 (more packets than the C parser expected, which
is why `--info` failed on it before #60):

```text
< 01 01 07 00
< 01 02 03 12 00 <name>
< 01 03 03 05 a6 00 04 cf de
< 01 04 03 01 14
< 01 06 03 02 01 0b
< 01 09 03 04 10 04 01 07
< 01 0b 03 03 01 01 0f
< 01 01 06 00
```

QC Ultra, firmware 1.6.7: `01 00`, `01 02`, `01 03`, `01 04`, `01 05`,
`01 07`, `01 09`, `01 0a`, `01 0b`, `01 0c`, `01 18` and `01 1b`. There is
no `01 06`: noise cancelling is replaced by the audio modes of block
`1f`.

### `01 02` name — `set_name(name)`

```text
> 01 02 02 ll <name>
< 01 02 03 ll 00 <name>
```

At most 31 bytes. The reply echoes the name after a `00` byte.

### `01 03` prompt language and voice prompts — `set_prompt_language(byte)`, `set_voice_prompts(on)`

```text
> 01 03 02 01 xx
< 01 03 03 ll xx ...
```

Low 5 bits = language, bit 5 (`0x20`) = voice prompts on. Languages:
`21` EN, `22` FR, `23` IT, `24` DE, `26` ES, `27` PT, `28` ZH, `29` KO,
`2a` RU, `2b` PL, `2e` NL, `2f` JA, `32` SV.

QC Ultra (1.6.7) sends 7 bytes:

```text
> 01 03 01 00
< 01 03 03 07 a6 00 01 81 5e 01 01
```

| Byte              | Meaning                                                                |
| ----------------- | ---------------------------------------------------------------------- |
| 1, low 5 bits     | language (`06` Spanish; `01` English in an older capture `e1`)         |
| 1, `0x20`         | "Connections and phone calls" prompts (the voice-prompts bit)          |
| 1, `0x80`, `0x40` | unknown (`0x80` always set; `0x40` set with English, not with Spanish) |
| 2–6               | unknown, constant (`00 01 81 5e 01`)                                   |
| 7                 | "Battery level at power-on" prompt — `set_battery_prompt(on)`          |

QC45 (4.0.4) sends the same 7 bytes, `81 00 01 81 5e 00 00` (English,
prompts off), but has no battery prompt: `01 03 02 02 81 01` is
answered with the unchanged payload, and its app offers the battery
level only as the shortcut action (`01 09`).

Its byte 1 has the QC Ultra's layout: `0x80` always set (meaning
unknown), `0x20` voice prompts, low 5 bits the language. Its app lists
8 languages; English is `81` (`a1` with prompts on), German `a4`. The
writes keep `0x80`:

```text
> 01 03 02 01 a1                  # voice prompts on: no reply at all
> 01 03 01 00                     # GET 0.2 s later: still the old byte
< 01 03 03 07 81 00 01 81 5e 00 00
> 01 03 01 00                     # GET 0.4 s later: the new byte
< 01 03 03 07 a1 00 01 81 5e 00 00
> 01 03 02 01 a1                  # from German (a4) to English: answered
< 01 03 03 07 a1 00 01 81 5e 00 00
```

A voice-prompt write is never answered, and a GET sent right after it
may get no reply either; `set_prompt_language` then reads the byte back
with a GET until it matches (2 s at most). The headphones announce each
change. Right after a language change, a new connection was refused
twice; a few seconds later it worked.

Writes verified from a laptop: `01 03 02 01 86` (prompts off, the
1-byte QC35 form) and `01 03 02 02 a6 00` / `a6 01` (battery prompt off
/ on). The 7-byte write `01 03 02 07 …` changes byte 1 only.

Language write, verified on a QC Ultra, firmware 1.6.7, with the battery
prompt off (the second byte must repeat its current value):

```text
> 01 03 02 02 21 00                 # English
< 01 03 03 07 e1 00 01 81 5e 01 00
> 01 03 02 02 26 00                 # Spanish
< 01 03 03 07 a6 00 01 81 5e 01 00
```

The headphones set the bits `0x80` and `0x40` themselves. Other languages
have not been tried.

The QC35 II (4.8.1) and the SoundLink Color II (4.0.1) send 5 bytes,
`a6 00 04 cf de`, with no battery-prompt byte; the Bose Connect app
(28.0) offers neither a battery prompt nor more than the 1-byte write.
Verified on a SoundLink Color II, firmware 4.0.1, with the app's
switch and language list (13 languages), each change then shown again
by the app:

```text
> 01 03 02 01 06                  # voice prompts off
< 01 03 03 05 86 00 04 cf de
> 01 03 02 01 21                  # on, English
< 01 03 03 05 a1 00 04 cf de
> 01 03 02 01 26                  # on, Spanish
< 01 03 03 05 a6 00 04 cf de
```

The app sends the same bytes to a QC35 II, firmware 4.8.1.

### `01 04` auto-off — `set_auto_off(minutes)`

```text
> 01 04 02 01 mm
< 01 04 03 01 mm
# mm: 00 never, 05, 14 (20), 28 (40), 3c (60), b4 (180) minutes
```

QC Ultra (1.6.7): 3 bytes, the minutes little-endian around a zero
byte. Each value below was set in the app and read back, and 40
minutes was then set from a laptop:

```text
> 01 04 01 00
< 01 04 03 03 05 00 00      # 5 minutes
< 01 04 03 03 14 00 00      # 20
< 01 04 03 03 b4 00 00      # 180
< 01 04 03 03 a0 00 05      # 1440 (24 hours)
< 01 04 03 03 00 00 00      # never
> 01 04 02 03 28 00 00      # set 40 minutes
< 01 04 03 03 28 00 00
```

`set_auto_off` reads the layout first and writes the matching form.

Verified on a SoundLink Color II, firmware 4.0.1, and a QC35 II,
firmware 4.8.1, from the Bose Connect app (28.0), which lists 5, 20 and
40 minutes, 1 hour, 3 hours and never:

```text
> 01 04 02 01 14            # 20 minutes (SoundLink Color II)
< 01 04 03 01 14
> 01 04 02 01 28            # 40 minutes (QC35 II)
< 01 04 03 01 28
```

### `01 05` stepped noise cancelling (NC 700)

Library: `noise_cancelling_steps()`, `set_noise_cancelling_level(level)`.

```text
> 01 05 01 00
< 01 05 03 03 0b 0a 01          11 steps, raw step 10, enabled flag 1
> 01 05 02 02 00 01            raw step 0, flag 1
```

The payload is `steps`, `raw step`, `enabled`. **The raw step counts the
other way round to the Bose Music app:** raw `0` is the strongest
cancelling (the app's 10) and raw `10` is off (the app's 0). The
library takes the app's number and writes `10 - level`. The device sends
no reply to the write (firmware 1.8.2), so the value is read back with
`01 05 01 00`. The enabled flag is `1` in every capture and is left at
`1`. Only the NC 700 (`4024`) answers; on the QC35 this function does
not exist, and the NC 700 answers `01 06` with ERROR `04`.

The QC Ultra (1.6.7) answers the read with the level of the current
audio mode, but refuses the write; the level stayed the same and
nothing could be heard. The Bose app never writes `01 05`: it changes
the level inside a mode (`1f 06`, see block 1f).

```text
> 01 05 01 00
< 01 05 03 03 0b 00 03
> 01 05 02 02 05 01
< 01 05 04 01 05            # ERROR 05
```

The QC35 II (4.8.1) and the SoundLink Color II (4.0.1) answer
`01 05 01 00` with ERROR `04`.

### `01 0e` remember the last noise-cancelling step (NC 700)

Library: `remember_noise_cancelling()`, `set_remember_noise_cancelling(on)`.

`01 0e 02 01 xx`, `xx` `01` on, `00` off; reply `01 0e 03 01 xx`. Like
`01 05` the write gets no reply, so it is read back. The Bose Music app
calls it "Remember My Last Setting".

### `01 0f` noise-cancelling favourites (NC 700)

Library: `noise_cancelling_favorites()`, `set_noise_cancelling_favorites(levels)`.

```text
> 01 0f 01 00
< 01 0f 03 04 02 00 05 0a       index 2 selected; raw steps 0, 5, 10
> 01 0f 02 04 02 01 06 09       same index; raw steps 1, 6, 9
```

The payload is the selected index followed by one raw step per
favourite. The app showed this device's favourites as 10, 5 and 0, which
are the raw steps 0, 5 and 10. The library keeps the selected index when
it writes the three values. Out-of-range values are never sent.

### `01 14` motion auto-off (NC 700)

Library: `motion_auto_off()`, `set_motion_auto_off(on)`.

`01 14 02 01 xx`; the device echoes `01 14 03 01 xx`. When on, the
headphones switch off after an hour without motion whatever the
auto-off timer says (the app's "Motion Detection").

### `01 06` noise cancelling — `set_noise_cancelling(level)`

```text
> 01 06 02 01 xx
< 01 06 03 02 xx 0b
# xx: 00 off, 01 high, 03 low. The second byte (0b on a QC35 II) is unknown.
```

Only on product ids `4014`, `4020`, `400c` (`has_noise_cancelling`).
The Bose Connect app (28.0) sends the same bytes; verified on a QC35 II,
firmware 4.8.1, with its "Low" and "High":

```text
> 01 06 02 01 03
< 01 06 03 02 03 0b
> 01 06 02 01 01
< 01 06 03 02 01 0b
```

The QC Ultra (1.6.7) and the SoundLink Color II (4.0.1) answer
`01 06 01 00` with ERROR `04`.

### `01 07` equalizer (QC Ultra, QC45) — `equalizer()`, `set_equalizer_band()`

```text
> 01 07 01 00
< 01 07 03 0c f6 0a 00 00 f6 0a 00 01 f6 0a 00 02
# Per band: min (-10), max (10), current value (signed), band (0 bass, 1 mid, 2 treble)
> 01 07 02 02 05 00         # bass +5
< 01 07 03 0c f6 0a 05 00 f6 0a 00 01 f6 0a 00 02
> 01 07 02 02 fd 02         # treble -3
```

The QC45 (4.0.4) answers the same bytes; `01 07 02 02 01 00` (bass +1)
and `01 07 02 02 00 00` were verified.

**Out of range locks it.** `01 07 02 02 0b 01` (mid +11) was answered
with ERROR `06`; from then on every `01 07` request, read or write,
got ERROR `0c`, and the Bose app showed "there was an error" for the
equalizer, until the headphones were switched off and on. The library
refuses values outside the reported range before sending.

### `01 09` buttons: shortcut (QC Ultra, QC45, QC35 II)

Functions: `shortcut()`, `set_shortcut(action)` and
`set_device_shortcut(id, action)`.

```text
> 01 09 01 00
< 01 09 03 07 80 09 03 00 09 40 0a
# 80: right earcup volume strip, 09: touch and hold, 03: action,
# 00 09 40 0a: unknown, constant
> 01 09 02 03 80 09 13      # action: cycle immersive audio
```

Actions: `01` voice assistant, `03` battery level, `10` Spotify, `13`
immersive audio, `0e` shortcut off. Turning the shortcut back on in
the app always gives `03`, whatever it was before. The write was
verified with the button itself.

Verified on 2026-12-07 on the QC Ultra, firmware 1.6.7: each action
written from the GUI's Shortcut row, then a touch and hold of the strip
with an Android phone as the active device.

* `10` Spotify: a beep, then the phone's Spotify started playing on
  the headphones. The laptop played nothing.
* `01` voice assistant: `01 09 01 00` reads it back, but a press did
  nothing, neither a prompt nor an assistant, on a phone where Gemini
  has replaced the Google Assistant.
* `0e` off: a press did nothing; swiping the strip still changed the
  volume.
* `03` battery level: the headphones said "90% battery".

QC45 (4.0.4): an 11-byte payload with the action at the same place. Its
app offers "Hear battery level" (`03`) and Spotify (`10`). Setting `03`
from a laptop was verified in the app and with the button.

```text
> 01 09 01 00
< 01 09 03 0b 80 09 10 00 01 40 08 00 00 00 80   # Spotify, set in the app
> 01 09 02 03 80 09 03                              # battery level
< 01 09 03 0b 80 09 03 00 01 40 08 00 00 00 80
```

QC35 II (4.8.1): the Action button of the left earcup, button `10`,
event `04`. Its app (Bose Connect 28.0) offers the voice assistant
(`01`) and noise cancelling (`02`, a new action number: each press
cycles high, low and off). Verified on 2026-12-07 with the button:

```text
> 01 09 01 00
< 01 09 03 04 10 04 01 07                 # voice assistant; 07 unknown, constant
> 01 09 02 03 10 04 02                    # noise cancelling
< 01 09 03 04 10 04 02 07
< 01 06 03 02 03 0b                       # a press: noise cancelling low, sent unasked
```

The app writes `10 02` (see block 10) along with it: `10 02 02 01 7f`
(no assistant) with noise cancelling, `10 02 02 01 00` (Google) with the
voice assistant. Noise cancelling does not need it: with `10 02` left
at `00` the button cycled high, low, off and high. The voice assistant
does: with `10 02` at `7f` a short or a long press did nothing, and
with `00` the headphones said "open the Google Assistant on your phone
and try again" and made the phone the active device (`05 01`).
`set_device_shortcut` writes `01 09` with the device's button and event
bytes, and for the voice assistant also writes `10 02 02 01 00` when
`10 02` reads `7f`.

### `01 0a` multipoint, `01 0c` (QC Ultra)

`01 0a 01 00` reads `07` with multipoint on and `06` with it off (bit 0;
firmware 1.6.7, switched in the Bose app). Switching it off disconnects
the second device. `01 0c` reads `01`; meaning unknown.

### `01 0b` self voice (C) — `self_voice()`, `set_self_voice(level)`

```text
> 01 0b 01 00                       # read: QC Ultra, QC35 II, NC 700
< 01 0b 03 03 01 xx 0f
> 01 0b 02 02 01 xx
< 01 0b 03 03 01 xx 0f
# xx: 00 off, 01 high, 02 medium, 03 low
```

The C request was `01 0b 02 02 01 xx 38`: it declares 2 payload bytes
but carries 3, and the device reads the trailing `38` as the start of
the next request (on a QC Ultra the following read was answered with
`38 01 04 01 03`, ERROR, block `38` does not exist). The library sends
the request without it, verified on a QC Ultra ("automatic voice" in
the app), a QC35 II and a QC45.

QC45 (4.0.4), low before; the app showed high afterwards. Self-voice
only acts during calls: in a phone call, off, low, medium and high set
from a laptop were heard as such.

```text
> 01 0b 02 02 01 01
< 01 0b 03 03 01 01 0f
```

### `01 18`, `01 1b` on-head detection (QC Ultra)

```text
> 01 18 02 01 xx    # play/pause automatically when taken off / put on
> 01 1b 02 01 xx    # answer calls when put on
< 01 18 03 01 xx
# xx: 00 off, 01 on
```

`auto_play_pause()`, `auto_answer_calls()` and their setters.

## Block 02: battery

### `02 02` battery level — `battery_level()`

```text
> 02 02 01 00
< 02 02 03 01 xx          # QC35: xx = percent
< 02 02 03 04 64 ff ff 00 # QC Ultra: 0x64 = 100 %, last 3 bytes unknown
```

## Block 04: paired devices

### `04 04` paired list (C) — `paired_devices()`

```text
> 04 04 01 00
< 04 04 03 ll cc <ll bytes: one 6-byte address per device>
# number of devices = ll / 6. cc: one bit per list position, set
# while that device has an audio link (bit 0 the first, bit 1 the second)
```

Verified on a SoundLink Color II, firmware 4.0.1 (2026-11-04), with the
laptop connected for control only (no audio link):
`[laptop, phone, Black]` gave `cc = 02` and `[phone, Black, laptop]`
gave `03`.

The list is ordered by most recent use: on a SoundLink Color II the
laptop came first while it was the active source, the phone after it
was (2026-11-02).

### `04 05` device info (C) — `device_info()`, `paired_device()`

```text
> 04 05 01 06 <addr>
< 04 05 03 ll <addr> ss <extra> <name>
# ss bits 0-1: 00 disconnected, 01 connected, 03 this device.
# ss bit 2 (04): a Bose device; <extra> is then 3 bytes, else 2.
```

SoundLink Color II, firmware 4.0.1 (2026-11-02), asked about the three
devices in its list:

```text
< 04 05 03 20 2c41a10b7c82 c4 40 0d 01 "Bose SLC II Black 🐺"
< 04 05 03 26 d46d6d174da4 03 01 03 "GT73EVR-7RF-Titan-Pro-CachyOS"
< 04 05 03 1d 0062018c0cb7 01 02 03 "motorola edge 50 neo"
```

For the other speaker the 3 bytes start with its product id `40 0d`;
`paired_device()` returns it, and the GUI offers only paired devices
with party mode as the other speaker (a phone or a computer would be
asked to act as a speaker). The meaning of the last byte (`01`) and of
the 2 bytes of other devices is unknown, and so are the high status
bits (`c4` here, `54` in an earlier capture of the same speaker).

### `04 01` connect a source — `connect_device(address)`

```text
> 04 01 05 07 00 <addr>
< 04 01 07 06 <addr>               # PROCESSING (the C acknowledgement)
  ... notifications (05 01 active source) ...
< 04 01 06 07 <addr> cc            # RESULT, up to ~8 s later; none on the QC Ultra
```

Captures on the SoundLink Color II and the QC35 II, reconnecting the
phone: one to three RESULTs with `cc` = `01`, `05`, `07`, mixed with
active-source notifications. A source that is already connected gets
PROCESSING and `RESULT … 07` at once. Errors:

```text
< 04 01 04 07 0b <addr>            # not a paired source (own or unknown address)
< 04 01 07 06 <addr>  04 01 04 07 0d <addr>   # QC Ultra, its own address
```

The QC Ultra never sends the RESULT, but its `04 05` tells when the
phone is connected. The connect of a phone, measured on 2026-12-22 in
seconds after the request (one value per connect):

| Device (firmware)          | PROCESSING | First RESULT `04 01 06 07 <phone> 01` | `04 05` first reads connected |
| -------------------------- | ---------- | ------------------------------------- | ----------------------------- |
| QC Ultra (1.6.7)           | 0.1–0.2    | never (32 s)                          | 2.22, 0.73, 1.79, 1.08, 1.75  |
| QC35 II (4.8.1)            | 0.05–0.07  | 3.46, 2.30 (2.54 without asking)      | 3.80, 2.63                    |
| SoundLink Color II (4.0.1) | 0.15       | 0.86                                  | 1.10                          |

Asking `04 05 01 06 <phone>` every 0.5 s while the connect was pending
disturbed none of them; the answers took 0.1 to 0.4 s.

The library returns on the RESULT that carries the address and reports
any ERROR of `04 01`. From 1 s after the PROCESSING it also asks
`04 05 01 06 <addr>` about once per second, and returns when the answer
to its question reads connected (`01`). It asks one question at a time,
none in the last second before the limit, and no more after an ERROR of
`04 05` or an answer of "this device" (`03`): the QC Ultra reports that
connect with a late ERROR. A question still without an answer at the end
is read past, for about 1 s at most, so that the next `device_info` does
not get it. After 15 s with a PROCESSING and nothing else it reports
success, and the caller has to check the state. `04 02` and `04 03` ask
nothing.

Verified on real devices on 2026-12-22, as the time of the whole
`--connect-device` command:

| Device (firmware)          | Before           | Now                       |
| -------------------------- | ---------------- | ------------------------- |
| QC Ultra (1.6.7)           | 16.0 s (one run) | 1.5 to 4.1 s, 11 connects |
| QC35 II (4.8.1)            | 1.1, 1.7 s       | 0.8, 1.1 s                |
| SoundLink Color II (4.0.1) | not measured     | 4.5 s, one run            |

In the SoundLink Color II run, whether the phone was disconnected before
was not checked.

On the QC Ultra, connected means the link, not the audio: the phone's
A2DP was connected 2.0 to 2.7 s after the link in nine connects. In
another one, 15 s after the phone's Bluetooth was switched on, the phone
had not started its audio 5 s after the link. `04 05` does not tell when
the audio is ready. A `04 02` sent early on the QC Ultra:

* At once, on the same connection (four times): ERROR `09` after about
  3 s in three and a RESULT in one. The phone was disconnected in all
  four, so check the state after that ERROR.
* From a new command, started 2 s after the connect (five times): three
  worked. One, sent 5 s after the connect while the phone started its
  audio, got ERROR `09` and the phone stayed connected. In the other the
  headphones did not answer the computer for 17 s and closed the phone's
  link; then the phone connected again. Its cause is not known.
* 12 s after the connect: worked (2 of 2).

**Side effects.** Asking a SoundLink Color II to connect a paired
source that is switched off made it drop the laptop to free a slot
and then announce "device not found". Asking the QC Ultra to connect
its own address dropped the phone. After a disconnect and reconnect
the phone's music stays paused, and once the speaker played nothing
until the volume was touched.

### `04 02` disconnect a source — `disconnect_device(address)`

```text
> 04 02 05 06 <addr>
< 04 02 07 06 <addr>               # C acknowledgement
< 04 02 07 00  04 02 07 06 <addr>  05 01 03 09 00 02 01 00 00 00 00 00 00  04 02 06 06 <addr>
                                   # SoundLink Color II
< 04 02 07 07 21 <addr>  05 01 …  04 02 06 06 <addr>     # QC35 II
```

Verified on a QC35 II, firmware 4.8.1 (2026-11-30):

* Disconnecting this computer (the address marked `!` in the paired
  list) closes the control link about 0.1 s after the request, before
  any reply: the next read fails with "connection reset by peer". The
  command did its job; BlueZ reports the headphones disconnected about
  2 to 4 s later.
* Disconnecting another source (the phone) right after this computer
  reconnected to the headphones also closes the control link, about
  50 ms after `04 02 07 07 21 <addr>`. Opening a new control link at
  once works, and `04 05 01 06 <addr>` then reports the source as
  disconnected. When this computer was already connected, the link
  stays open.

`--disconnect-device` therefore checks the result itself: with
BlueZ when the target is this computer, and otherwise with
`device_info`, opening the link again when the headphones closed it.

### `04 03` forget a source — `remove_device(address)`

```text
> 04 03 05 06 <addr>
< 04 03 06 06 <addr>        # C acknowledgement
< 04 03 07 00  04 03 06 06 <addr>      # SoundLink Color II
< 04 03 07 00  04 02 07 06 <addr>  05 01 03 09 00 02 01 00 00 00 00 00 00
  04 02 06 06 <addr>  04 03 06 06 <addr>
                            # SoundLink Color II, <addr> was connected
```

Verified on a SoundLink Color II, firmware 4.0.1 (2026-12-04):

* A connected device is disconnected first (the `04 02` packets).
* An address that is no longer in the list gets the same answer as a
  disconnected device.
* Nothing else followed within 60 s (30 s for the absent address).
* After 30 s without traffic the reply took 0.6 to 0.9 s.

The library waits 3 s for the first byte. If none arrives it reports
success, and the caller has to check the paired list.

### `04 08` pairing mode (C) — `pairing()`, `set_pairing(on)`

```text
> 04 08 01 00                       # read: QC Ultra 1.6.7
< 04 08 03 01 xx
> 04 08 01 00                       # read: QC35 II 4.8.1
< 04 08 06 02 xx 01
> 04 08 05 01 xx
< 04 08 06 01 xx
# xx: 00 off, 01 on
```

Allowed on the QC35 series, the SoundLink Color II, the QC Ultra and
the NC 700 (`has_pairing_toggle`). SoundLink Color II, firmware 4.0.1
(2026-11-02):

```text
> 04 08 05 01 01
< 04 08 07 00                       # PROCESSING
< 04 08 06 01 01                    # RESULT
< 05 01 03 09 00 02 01 00 00 00 00 00 00
< 04 02 06 06 <laptop>  04 02 06 06 <phone>
> 04 08 01 00
< 04 08 03 01 01
> 04 08 05 01 00
< 04 08 06 01 00
```

Entering pairing mode disconnected both audio sources (the laptop and
the phone); the control connection stayed open. Leaving it does not
reconnect them, and the speaker then took a few seconds to answer a
new connection.

QC35 II, firmware 4.8.1 (2026-12-03): pairing mode disconnected the
phone, and the laptop stayed connected.

QC Ultra, firmware 1.6.7 (2026-12-06): the Bose app sends the same
bytes as this library. Captured from the app, with the phone staying
connected:

```text
> 04 08 05 01 01
< 04 08 07 00                       # PROCESSING
< 04 08 03 01 01
< 04 08 06 02 01 01                 # RESULT
> 04 08 05 01 00                    # "Cancel"
< 04 08 07 00
< 04 08 03 01 00
< 04 08 06 02 00 07
```

From a laptop, `04 08 01 00` read `01` right after the on write. Scans
from the laptop found the headphones twice while they were in pairing
mode, and none of three scans after the off write did. After the off
write the light kept blinking blue for a while, but the headphones were
no longer visible. In an earlier test (2026-12-03) a read over a new
connection returned `00`, and in one of two tries the laptop's link
dropped.

### Party and stereo mode — `join_party()`, `set_party_mode()`

Two SoundLink Color II play the same music: the speaker the client
talks to receives it from the source (phone or computer) and forwards
it to the other one. Verified on two SoundLink Color II, firmware
4.0.1 (2026-11-04), from this library and from the Bose Connect app
on Android; "White" is the speaker the client talks to, "Black" the
other one.

**Join** — a Connect (`04 01`) with flags `90` and the address of the
music source after the other speaker's:

```text
> 04 01 05 0d 90 <Black> <source>
< 04 01 07 06 <Black>                     # PROCESSING
< 01 03 03 05 26 00 04 cf de              # voice prompts off (a6 → 26)
< 04 01 06 07 <Black> 01                  # RESULT, 1.5 to 20 s later
< 04 0b 03 01 01                          # party mode
< 04 01 06 07 <Black> 05                  # second RESULT
```

The speakers announce "Party mode". When the other speaker does not
answer, about 20 s after PROCESSING:

```text
< 04 01 04 07 0d <Black> 01               # ERROR 0d
< 01 03 03 05 a6 00 04 cf de              # voice prompts back on
< 04 02 06 06 <Black>                     # twice
```

**Mode** — `04 0b`:

```text
> 04 0b 01 00
< 04 0b 03 01 xx          # 00 not joined, 01 party, 02 stereo
> 04 0b 02 01 02
< 04 0b 03 01 02          # often twice, about 0.5 s apart
```

In stereo mode the White plays the left channel and the Black the
right one ("Stereo mode"; checked with `speaker-test -c 2 -t wav`:
"Front Left" only from the White, "Front Right" only from the Black);
`01` goes back to party mode, both speakers playing both channels.
`04 0b 02 01 03` is answered `04 0b 03 01 03`, but the mode read back
stays `02` and nothing audible changes.
A speaker that is not joined echoes `02` once and keeps mode `00`, so
the library reads the mode back after a switch.

**Swapping left and right.** The speaker the client talks to plays the
left channel, so a swap leaves and joins again from the other speaker.
Verified on 2026-12-04 and 2026-12-06 (same speakers and firmware,
BlueZ 5.88) with a tone in each channel and a microphone next to each
speaker: in the five joins checked on 2026-12-06, the speaker the
client talked to played the left channel, in both directions and with
both sources.

With this computer as the source (one `audiovek` invocation per
command): leave from the White, disconnect this computer from the
White, connect its audio to the Black, send no audio for 60 s (SBC at
44.1 kHz), join from the Black and switch to stereo at least 20 s
later. It worked in both directions. These failed:

* Joining from the Black while the White was still connected to this
  computer ended in ERROR `0d`.
* Disconnecting this computer from the White 5 s after the leave: the
  White stopped answering and switched itself off. The moves that
  worked came 22 s or more after the leave.
* A stereo switch over a second connection opened 4 s after the join
  failed to connect (`EBUSY`), and the Black dropped 20 s later; every
  switch that worked came 21 to 33 s after the join.
* On 2026-12-07, in the other direction (Black to White), a control
  connection opened 1 s after this computer's audio link to the White
  connected got no reply, and the White dropped every link 19 s later.
  The control connections opened 29 s and 62 s after that link worked;
  the desktop app waits 30 s.

With a phone as the source (paired with both speakers, one control
connection per speaker from the leave to stereo mode), the phone moves
with the paired-device requests. On the old White, after the leave:

```text
> 04 02 05 06 <phone>
# the Disconnect's replies, then about 1 s later:
< 04 08 06 01 01                          # pairing mode
```

The speaker enters pairing mode on its own once it has no source left.
On the Black, after this computer dropped its own audio profiles:

```text
> 04 01 05 06 <phone>
< 04 08 06 01 00                          # leaves pairing mode
< 04 01 06 07 <computer> 03               # sometimes: this computer
< 04 01 06 07 <computer> 07               #   back, audio included
< 04 01 06 07 <phone> 05
< 04 01 06 07 <phone> 07
```

When the speaker brings this computer back, drop its audio profiles
again. The join 60 s later, with nothing playing, answered RESULT `01`,
mode `01` and RESULT `05` within 2 s; stereo worked each time. Three
joins of three held with the joined speaker in pairing mode and no
link of its own. One more, with the joined speaker just switched on and
not in pairing mode, was accepted, and 4 s later the speaker the client
talked to dropped every link; the cause is unknown.

On 2026-12-07 the desktop app's swap (the steps above, with the 30 s
wait) worked once with each source, from the Black to the White,
checked with the tones: 160 s with this computer as the source and
134 s with a phone. In both, the joined speaker was in pairing mode
with no link of its own before the first join.

The same day, a first join from the desktop app with this computer as
the source, after 60 s without audio, failed while the White was not in
pairing mode, had no link of its own and had just lost the phone's
link:

```text
> 04 01 05 0d 90 <White> <computer>
# no reply within 2.6 s; the Black dropped every link 7 s after the join
```

The retry, with the White in pairing mode and no link of its own,
answered within 5.3 s and stereo worked. So the desktop app's join
dialog asks for the other speaker in pairing mode and disconnected from
this computer and any phone.

The QC Ultra Headphones (firmware 1.6.7) do not have this function:

```text
> 04 0b 01 00
< 04 0b 04 01 04          # ERROR 04
```

Nor does the QC35 II (4.8.1): it answers ERROR `01` (`04 0b 04 01 01`),
and its app has no party mode, only "Music sharing" with a second pair
of headphones, which was not tested.

The Bose Connect app (28.0, 2026-12-06) sends the same join, the same
mode switches and the same leave, verified on the same two speakers
with a phone as the music source: `04 0b 02 01 02` from its "STEREO
(L/R)" switch, `01` when it is switched off, and `04 02 05 06 <Black>`
from "Stop sharing". The app has no left/right swap: the speaker it
talks to plays the left channel. Of three joins from the app, one
worked; in another the Black dropped 4 s after the join was accepted,
and in the first the White lost power.

**Leave** — a Disconnect of the other speaker:

```text
> 04 02 05 06 <Black>
< 04 02 07 00
< 04 02 07 06 <Black>
< 04 02 06 06 <Black>
< 01 03 03 05 a6 00 04 cf de              # voice prompts back on
< 04 02 06 06 <Black>
```

The speakers announce "Speakers unlinked"; the Black stops and waits
for a connection, the White keeps playing. Disconnecting the music
source also ends party mode. While joined, the White accepts no third
connection, and the Bose app shows voice prompts as "blocked while
sharing music".

**With this computer as the music source** (BlueZ 5.87, PipeWire
1.6.10), these held in the tests:

* The audio link must use SBC at 44.1 kHz. Both runs at 48 kHz locked
  up a speaker, one of them after a minute of silence; BlueZ picks
  48 kHz when the computer opens the audio link, the speaker picks
  44.1 kHz when it reconnects by itself after power-on.
* The computer must send no audio for about a minute before the join.
  Joining while music played, or 20 or 40 s after it stopped, locked
  up one of the speakers (the join ends in ERROR `0d`, or a speaker
  switches off and has to be powered on again); after 60 s or more,
  9 joins out of 9 worked.
* After every mode change (party, stereo, leave) the White goes silent
  until the computer restarts its audio stream (AVDTP Suspend, then
  Start, for example `pactl suspend-sink <sink> 1` and `0`). Then both
  speakers play again. The stream was restarted 19 times; at one
  of them (2026-11-04 21:41:13) the White locked up.

With a phone as the music source, the computer must drop its own
audio profiles first (`org.bluez.Device1.DisconnectProfile` for A2DP
`110b`, AVRCP `110c` and `110e`, HFP `111e`; the speaker announces
that the computer disconnected) and keep only the control connection:
with an audio link of its own, the White dropped the computer's whole
link at the join to make room for the Black. The music keeps playing
through every mode change; no restart is needed.

From the GUI (2026-11-05, same speakers and firmware, BlueZ 5.87,
PipeWire 1.6.10, WirePlumber 0.5.18):

* Joins: 3 with this computer as the source (one of them over a link
  the computer opened at 44.1 kHz, below) and 2 with the phone, all
  accepted; stereo, party and leave worked once with each source. The
  only lockup is the one in the next point.
* Restarting an idle stream is not needed and not safe: restarting it
  right after a join, with no music playing, was followed a second
  later by the Black locking up. The GUI restarts the stream only when
  it is playing.
* The White sometimes answers a request after more than a second,
  joined or not (8 times in two hours of requests every minute, never
  twice in a row). The control connection is fine; closing it is not:
  joined with the phone as the source, the White then accepts no new
  connection ("Host is down") until party mode ends.
* `monitor.bluez.properties = { bluez5.default.rate = 44100 }` in a
  WirePlumber drop-in makes the links this computer opens use SBC at
  44.1 kHz (`Configuration` byte 0 `21` instead of `11`); restarting
  WirePlumber reconnects the open links at the new rate.

The speakers also lock up now and then when the phone is the source;
a locked-up speaker has to be switched off and on.

**Lock-ups right after power-on.** The White sometimes stops answering
soon after it connects its audio to this computer, and the link drops
20 s later ("Host is down"). It happened twice as the GUI opened its
control connection (2026-11-05, BlueZ 5.87), and once with no control
connection open at all (2026-12-04, BlueZ 5.88), so the GUI is not
needed for it. Waiting is not a known fix: on 2026-12-04, six control
connections opened 2 to 40 s after the audio connected all worked, with
the audio idle or playing.

## Block 05: media and volume

These packets were first listed by the original author, who could not
make media keys work; the replies were captured later on the devices
named below. None of them exists in the C code.

### `05 01` active source — `active_source()`

```text
> 05 01 01 00
< 05 01 03 09 00 02 01 xx xx xx xx xx xx
# 01: an address follows; xx…: the source that played last
< 05 01 03 03 00 0f 00                      # QC Ultra: no active source
< 05 01 03 09 00 02 01 00 00 00 00 00 00    # QC35 II: no active source
```

The meaning of `00 02` is unknown; it was the same on every capture on
the SoundLink Color II and the QC35 II; the QC Ultra sends `00 0f`. The
third byte is `01` when an address follows and `00` when none does; no
other value has been seen. The QC35 II (4.8.1) with its audio connected
but no active source sends `01` and an address of zeros; the library
reads both, `00` and the zeros, as no active source, on any device.
With only its control channel open and no audio, the QC35 II answers
`< 05 01 04 01 06`, an ERROR packet, which the library returns as an
error (see `05 05`). The source stays active after its music stops.

Verified on a QC Ultra, firmware 1.6.7, on 2026-12-11. Switched on and
connected to this computer only, with nothing played yet, it answered
`00 0f 00`; once this computer played to it, `00 0f 01` and the
computer's address, which stayed 20 s and 50 s after it stopped.
Switched off and on again, connected to the phone and this computer,
with nothing played yet, it answered `00 0f 00` again. The same day a
QC35 II (4.8.1) connected to the phone, with nothing playing, named the
phone.

### `05 02` music status — `music_status()`

```text
> 05 02 05 00
< 05 02 07 00                      # PROCESSING
< 05 03 03 02 01 fe                # (SoundLink Color II; QC Ultra: 05 03 03 01 1f)
< 05 04 03 03 ss pp pp             # play state, position in seconds
< 05 05 03 02 mm vv                # volume vv of mm
< 05 06 07 00                      # metadata follows (when the source sends it)
< 05 06 03 ll kk <utf-8 text>      # kk: 00 title, 01 artist, 02 album
< 05 06 06 00
< 05 02 06 00                      # RESULT
# ss: 00 stopped or unknown, 01 playing, 02 paused; pppp = ffff: unknown
< 05 02 04 01 0c                   # instead, when the device knows nothing
```

Verified on a SoundLink Color II, firmware 4.0.1, on 2026-11-25:

* Phone (Spotify) playing: `05 04 03 03 01 00 34` (playing at 52 s),
  then title "Hey, Soul Sister", artist "Train" and the album.
* Phone paused: `05 04 03 03 02 00 32`, with the metadata.
* This computer as the source, without an AVRCP media player
  registered with BlueZ: `05 04 03 03 00 ff ff` and no metadata. With
  `mpris-proxy` (BlueZ's MPRIS bridge) running, the title, artist and
  album of the player on this computer arrive, UTF-8 encoded.
* The volume is kept per source: `64 2e` (46 of 100) with the phone,
  `64 0c` and later `64 2f` with this computer.
* The speaker also sends `05 04` and `05 06` by itself when the source
  pauses, plays or changes track, without any request; the position in
  those is not updated on a track change (115 s, then 115 s again on
  the next track).

QC Ultra Headphones, firmware 1.6.7, phone (YouTube Music) playing:
the burst also carries `05 00 03 05 "1.1.0"`, the active source
(`05 01`), `05 07`, `05 0d`, `05 0f`, `05 10` and a 98-byte `05 11`,
and no metadata. Nothing is sent by itself; asking every 3 s showed the
pause, the play and the next track, with the position moving. Once,
right after the window connected, it reported `00` (stopped) while the
phone played, with the position moving; it reported `01` after the
phone's next play.

QC35 II, firmware 4.8.1, on 2026-12-11, phone (YouTube Music)
playing: `05 03 03 02 01 fe` as on the SoundLink Color II, the play
state `05 04 03 03 01 ff ff` (`02 ff ff` paused; the position is
unknown), the volume `05 05 03 02 19 0c` (12 of 25), then the title,
artist and album. With this computer as the source (Spotify, with
`mpris-proxy` running) it reported playing, with the title, artist and
album. Without an active source it answers `05 02 04 01 0c` (5 of 5
reads on 2026-12-28). Once, right after the window connected, it sent
`05 02 07 00`, `05 03 03 02 01 fe`, `05 04 04 01 07` and
`05 05 04 01 08` instead, and no final `05 02 06 00` in the 3 s the
library waits.

While the SoundLink Color II streams from the phone it answers new
connections slowly: the control connection took 20.9 s once and then
failed twice with "Host is down"; with the music paused it opened in
4.8 s.

### `05 03` media keys — `send_media_key(key)`

```text
> 05 03 05 01 xx
# xx: 01 play/pause, 02 pause, 03 next, 04 previous
< 05 03 07 00  05 03 06 00     # QC35 II, SoundLink Color II
```

SoundLink Color II (4.0.1): `04` restarts the current track when it has
been playing for a few seconds, like a physical button.

`02` pauses only when the source tells the speaker that it is playing.
With an Android phone playing Spotify (2026-11-02), `02` paused it and
`01` resumed it, each time within a second:

```text
> 05 03 05 01 02
< 05 03 07 00  05 03 06 00  05 04 03 03 02 00 51   # paused at 81 s
> 05 03 05 01 01
< 05 03 07 00  05 03 06 00  05 04 03 03 01 00 51   # playing
< 05 06 07 00  05 06 03 .. 00 <title>  ... 05 06 06 00
```

With the laptop as the source (an earlier test), `02` was acknowledged
the same way but the player saw nothing, whether it was playing or
paused.

Verified again on 2026-11-25 (SoundLink Color II, 4.0.1): with the
phone (YouTube Music) playing, `01` did nothing; `02` paused it and `01`
resumed it. On this speaker `01` is "play", not a toggle; the library
exposes `02` as `MediaKey::PauseOnly`. With this computer as the source
and no AVRCP media player registered, `01` paused Spotify through the
desktop's media-key handling and `02` did nothing.

The QC35 II (4.8.1) behaves the same with a phone: on 2026-12-10, with
YouTube Music playing, `01` did nothing and `02` paused it; `02` sent
again while it was paused locked nothing, and `01` played it
afterwards. Verified on a QC35 II, firmware 4.8.1, on 2026-12-11, with
the phone (YouTube Music) as the source:

```text
# playing: 05 02 reports 05 04 03 03 01 ff ff
> 05 03 05 01 02
< 05 03 07 00  05 03 06 00  05 04 03 03 02 ff ff   # the phone paused
# paused: 05 02 reports 05 04 03 03 02 ff ff
> 05 03 05 01 01
< 05 03 07 00  05 03 06 00  05 04 03 03 01 ff ff   # the phone played
< 05 06 07 00  05 06 03 .. 00 <title>  ...  05 06 06 00
```

With this computer as the source (Spotify, `mpris-proxy` running),
both the QC35 II and the SoundLink Color II (4.0.1) reported playing,
and `02` paused Spotify and `01` played it (2026-12-11). With
`mpris-proxy` the speaker knows the play state, which it did not in
the earlier laptop test above.

QC Ultra (1.6.7, 2026-10-07), with multipoint on, the phone playing
and the laptop connected on channel 1:

```text
> 05 03 05 01 03               # next: the track changed
< 05 03 07 01 03  05 03 06 01 03
> 05 03 05 01 01               # play/pause: nothing happened
< 05 03 07 01 01               # PROCESSING, never a RESULT
> 05 03 05 01 xx               # any key afterwards, 00 to 0f
< 05 03 04 01 0c
```

On 2026-12-10 the keys were sent by the source's state, with the
phone's Bluetooth HCI log on. On the QC Ultra `01` is play and `02` is
pause: the headphones send them to the source as AVRCP PLAY and AVRCP
PAUSE, and no key toggles. Verified on a QC Ultra, firmware 1.6.7, with
a phone (YouTube Music) as the source:

```text
# playing
> 05 03 05 01 02
< 05 03 07 01 02  05 03 06 01 02   # the phone paused, within a second
# paused
> 05 03 05 01 01
< 05 03 07 01 01  05 03 06 01 01   # the phone played
# paused
> 05 03 05 01 02
< 05 03 07 01 02                   # PAUSE reached the phone; no RESULT
> 05 03 05 01 03
< 05 03 04 01 0c                   # every key, until the phone plays
# playing
> 05 03 05 01 01
< 05 03 07 01 01                   # no PLAY reached the phone; no RESULT
```

The key that matches the source's state gets PROCESSING only, and every
key after it gets ERROR `0c`. The phone's own controls kept working,
and playing or pausing there released the lock, with no reconnection
(twice after the unanswered pause, once after the unanswered play). In
October the phone's controls seemed to stop too, until the phone
reconnected. After the unanswered play, a `03` sent once the phone was
paused from its app was accepted, and the pending
`05 03 06 01 01` arrived when the next track started. `03` gets its
RESULT about 1.5 s after PROCESSING, when the next track starts.

With this computer as the source (Spotify, BlueZ 5.88 with
`mpris-proxy`), the play state is `05 04 03 03 <state> ff ff`, the
position unknown:

```text
# paused
> 05 03 05 01 01
< 05 03 07 01 01  05 03 06 01 01   # Spotify played: 05 04 03 03 01 ff ff
# playing
> 05 03 05 01 02
< 05 03 07 01 02  05 03 06 01 02   # Spotify paused: 05 04 03 03 02 ff ff
```

`05 01` named the laptop as the active source while the phone was
paused and nothing played, yet `01` reached the phone. So the library
plays and pauses by state (`play_pause`) where no key toggles: it reads
`05 02` and sends `02` when the play state is `01` (playing), `01`
otherwise. The CLI's `pause` uses it on the QC Ultra, the QC35 II and
the SoundLink Color II. When the speaker does not know the state
(this computer as the source without `mpris-proxy`: `00 ff ff`), it
sends `01`, as before. The GUI's play/pause button already sends the
key that matches the state it shows, and reads the state again only on
the QC Ultra, where the CLI also refuses `pause-only`. The key is only
as right as the state: once, in October, the QC Ultra's `05 02` said
stopped while the phone played.

Verified with the CLI on 2026-12-11, on a QC35 II (4.8.1) and a
SoundLink Color II (4.0.1), each with the phone (YouTube Music) and
with this computer (Spotify, `mpris-proxy`) as the source:
`--send-media-key pause` sent `02` (`PauseOnly`) while the source
played and `01` while it was paused, and the source paused and played
each time.

QC45 (4.0.4, 2026-10-31), the source playing music:

```text
> 05 03 05 01 01               # play/pause
< 05 03 07 01 01               # PROCESSING, no RESULT within 10 s
```

With the laptop as the active source, playback paused, and the laptop's
and the headphones' own controls kept working. With the phone as the
active source, nothing happened. The CLI refuses `01` on the QC45 too.

### `05 05` volume — `get_volume()`, `set_volume(level)`

```text
> 05 05 01 00
< 05 05 03 02 mm vv     # GET: volume vv of mm, for the active source
< 05 05 04 01 07        # ERROR: no source (SoundLink Color II, QC35 II)
< 05 05 04 01 08        # ERROR: no active source (QC35 II)
> 05 05 02 01 xx
< 05 05 03 02 mm xx     # mm: top of the scale, xx: the level now set
< 05 05 04 01 06        # ERROR: out of range
```

`mm` is not the battery level: it never changes with the level or the
battery. Devices treat it differently:

| Device                     | `mm`       | Accepted | Above the range        |
| -------------------------- | ---------- | -------- | ---------------------- |
| QC35 II, firmware 4.8.1    | `19` (25)  | `00..19` | ERROR `05 05 04 01 06` |
| QC Ultra, firmware 1.6.7   | `1f` (31)  | `00..1f` | clamped to `1f`        |
| SoundLink Color II, 4.0.1  | `64` (100) | `00..63` | ERROR `05 05 04 01 06` |

The original note gave the QC35 range as `00 <= xx <= 18`; `19` is
accepted too. Each source seems to keep its own volume.

The GET reads the volume of the source that plays now; each source
keeps its own. Verified on 2026-12-01 with this computer as the source:

* QC35 II, firmware 4.8.1: `> 05 05 01 00` returns
  `< 05 05 03 02 19 0c` (12 of 25; the system volume was 50 %).
* QC Ultra, firmware 1.6.7: `> 05 05 01 00` returns
  `< 05 05 03 02 1f 0b` (11 of 31; the system volume was 35 %).
* SoundLink Color II, firmware 4.0.1: `> 05 05 01 00` returns
  `< 05 05 03 02 64 3c` (60 of 100). A SoundLink Color II without a
  source answers `< 05 05 04 01 07`.

The QC35 II, firmware 4.8.1, answers with two errors. Verified on
2026-12-28, connected to this computer only:

* Audio connected, but `> 05 01 01 00` returns no address
  (`< 05 01 03 09 00 02 01 00 00 00 00 00 00`): `< 05 05 04 01 08`, in 14
  of 14 reads over 36 s, also right after a silent sound was played.
  What brings this state up is not known. It was first seen that day
  after the control channel was opened before the audio, but later it
  came up in none of three connections made in that order, and in one of
  five with the audio first. Once there, it lasted until the next
  connection. It was also seen on 2026-12-24.
* Only the control channel open, no audio: `> 05 01 01 00` returns
  `< 05 01 04 01 06`, and `> 05 05 01 00` returns `< 05 05 04 01 07`.

`take_volume_change()` reads the changes the device sends by itself.
Verified on 2026-12-02 with a phone as the source:

* SoundLink Color II, firmware 4.0.1: sends `05 05 03 02 64 <level>`
  while its buttons change the volume, without a subscription. The last
  step of a held button can be missing: the last one sent was 17, and a
  GET then returned 16.
* QC Ultra, firmware 1.6.7: sends nothing by itself. After the
  subscription `> 09 02 02 02 01 20` (block 5, below) it sends
  `< 05 05 03 02 20 0c` (level 12) when the volume strip is used. The top
  of the scale is 32 there, and 31 in the reply to a GET.

SoundLink Color II capture:

```text
> 05 05 02 01 14
< 05 05 03 02 64 14
> 05 05 02 01 64
< 05 05 04 01 06
```

## Block 09: notifications

### `09 02` subscribe by function block — `enable_notifications(blocks)`, `read_notification()`

```text
> 09 02 02 04 01 05 02 37      mask 01 (enable), blocks 0, 1, 2, 4, 5, 9, 16, 18
> 09 02 02 02 01 04            mask 01, block 2 only
```

The payload is a mask byte (`00` overwrite, `01` enable, `02` disable)
and a big-endian bit set with block `n` at bit `n`; the Bose Music app
sends the first line. The subscription lasts for the connection. From
then on the device sends status packets (operator `3`) by itself.
Captured on the NC 700 (firmware 1.8.2) with the CLI's `--watch`:

* `01 05 03 03 0b <raw> 01`, then `01 0f 03 04 <index> <raw>…`: the
  noise-cancelling step changed, from the button or from the app.
* `05 05 03 02 10 <level>`: the volume changed (scale 16).
* A burst of about 40 packets when the playing source changes: name
  `01 02`, paired list `04 04`, device info `04 05` for each paired
  device, the active source `05 01` and now-playing `05 06`.

**There are no key-press packets on the NC 700.** `02 0c` (the app's
`StatusButton`) describes a button's configuration, and the NC 700
answers it with ERROR `04`; `02 01` answers ERROR `05`. The shortcut
button (tap and hold) produced no packet while a subscription was open.
A press can only be seen through what it changes.

**QC Ultra** (firmware 1.6.7, 2026-12-04), phone playing and the laptop
as a second client, subscribed to every block it has:

```text
> 09 02 01 00                 < 09 02 03 04 00 00 00 00   # nothing subscribed
> 09 02 02 05 01 80 04 22 ff  < 09 02 03 04 80 04 22 ff   # blocks 0-7, 9, 13, 18, 31
```

| Event                           | Packets                                           |
| ------------------------------- | ------------------------------------------------- |
| every 55 s                      | battery `02 02`                                   |
| volume strip                    | `05 05`                                           |
| play, pause, next track         | play state `05 04`, now-playing `05 06`           |
| taken off and put back on       | only the pause and the play it causes             |
| audio mode changed (button)     | `1f 03`, `05 0f`, `05 10`                         |
| audio mode changed (a client)   | `05 0f`, when the immersive audio changes         |
| phone disconnected, reconnected | `06 04 03 07 <addr> 0a`, `04 01 06 07 <addr> ff`  |

It sent nothing when the active source changed between the phone and the
laptop (`05 01`), or when another client changed the equalizer (`01 07`)
or "Remember my mode" (`1f 05`).

## Block 10: voice assistant (QC35 II)

### `10 02` assistant of the Action button — through `set_device_shortcut`

```text
> 10 01 05 00                             # status of the block
< 10 01 07 00
< 10 02 03 02 00 03
< 10 01 06 00
> 10 02 01 00
< 10 02 03 02 xx 03
# xx: 00 Google Assistant, 7f none; 03 unknown, constant
> 10 02 02 01 00
< 10 02 03 02 00 03                       # answered twice
< 10 02 03 02 00 03
```

QC35 II, firmware 4.8.1 (2026-12-07). The Bose Connect app also lists
Alexa; its value was not captured. The Action button starts the
assistant only when one is chosen, see `01 09`.

## Block 1f: audio modes (QC Ultra, QC45, QuietComfort Headphones (2nd Gen))

Captured on a QC Ultra, firmware 1.6.7. The QC45 differences are below;
the QuietComfort Headphones (2nd Gen) send a 48-byte payload (the
47-byte layout plus one more byte) and have 11 slots, see its device
note.

```text
> 1f 03 01 00                       # Current audio mode — audio_mode()
< 1f 03 03 01 xx
# xx = slot index; ff = the mode was modified (e.g. immersive audio
#      changed away from the mode's own setting)

> 1f 06 01 01 xx                    # Audio mode of slot xx — audio_modes()
< 1f 06 03 2f xx 00 01 00 00 01 51 75 69 65 74 00 ...
# 47-byte payload: slot index, 5 bytes of settings, the name NUL-padded
# to 32 bytes ("Quiet"), then 9 more bytes of settings.
< 1f 06 04 01 08                    # Error for slot 10 and above

> 1f 03 05 02 xx 00                 # Switch to slot xx — set_audio_mode(xx)
< 1f 03 06 01 xx
# The last request byte 00 switches without the voice-prompt announce.
```

The settings bytes of the three built-in modes:

| Slot | Name      | Bytes 1–5          | Last 9 bytes                    |
| ---- | --------- | ------------------ | ------------------------------- |
| 0    | Quiet     | `00 01 00 00 01`   | `00 00 00 00 00 00 00 00 00`    |
| 1    | Aware     | `00 02 00 00 01`   | `00 00 00 02 0a 00 00 00 00`    |
| 2    | Immersion | `00 22 00 00 01`   | `00 00 00 00 00 00 02 00 00`    |
| 3–9  | None      | `00 00 01 00 00`   | `00 00 00 0d 0a 00 00 01 00`    |

### Custom audio modes — `write_audio_mode`, `reset_audio_mode`

Verified on a QC Ultra, firmware 1.6.7, 2026-12-03, in the free slot 4:

```text
# Create or replace the mode of a slot (39-byte payload)
> 1f 06 02 27 04 00 00 <name, NUL-padded to 32 bytes> 05 00 00 00
< 1f 06 03 2f 04 00 00 01 01 00 <name> 00 00 00 0d 05 00 00 01 00

> 1f 03 05 02 04 00                 # Switch to it
< 1f 03 06 01 04
> 01 05 01 00                       # its noise cancelling is in use
< 01 05 03 03 0b 05 03

> 1f 09 05 01 04                    # Delete it: the slot reads "None" again
< 1f 09 06 00
```

Deleting a mode that is one of the only two favourites answers ERROR
`08` (`< 1f 09 04 01 08`) and the mode stays, see "Favourite audio modes"
below.

The last four bytes of the write are the noise cancelling (`00`
strongest, `0a` hears the surroundings), a byte only tried as `00`, the
immersive audio and the wind block. In the 47-byte reply, counting from
0:

| Byte | Meaning                                                              |
| ---- | -------------------------------------------------------------------- |
| 1–2  | name id, big-endian (see below)                                      |
| 3    | `01` in the slots for the user's modes                               |
| 4    | `01` once such a slot holds a mode                                   |
| 5    | `01` when the mode is a favourite                                    |
| 42   | noise cancelling                                                     |
| 44   | immersive audio (`00` off, `01` still, `02` motion)                  |
| 46   | wind block; with `01`, a noise cancelling of `03` was stored as `00` |

Bytes 41, 43 and 45 are unknown: changing the name, the wind block or
the immersive audio (off to still) in the Bose app left them as they
were.

The name id goes with the name picked from the list in the Bose app.
Verified on a QC Ultra, firmware 1.6.7, 2026-12-04, by giving a test mode
each name of the list (translated here: the app was in Spanish). The
first three ids are the built-in modes:

| Id   | Name      | Id   | Name    | Id   | Name  |
| ---- | --------- | ---- | ------- | ---- | ----- |
| `01` | Quiet     | `09` | Workout | `0e` | Relax |
| `02` | Aware     | `0a` | Home    | `14` | Run   |
| `22` | Immersion | `0b` | Work    | `15` | Walk  |
| `07` | Commute   | `0c` | Music   |      |       |
| `08` | Outdoors  | `0d` | Focus   |      |       |

The write above only sent `00 00` there, the id of an empty slot.

Writing the slots of the built-in modes (0–2) has not been tried; the
library refuses it.

Other functions of the block:

```text
> 1f 00 01 00   < 1f 00 03 05 "1.0.0"          # block version
> 1f 02 01 00   < 1f 02 03 07 03 07 00 00 00 1f 02   # unknown
> 1f 05 01 00   < 1f 05 03 01 01               # "Remember my mode" — remember_audio_mode()
> 1f 08 01 00   < 1f 08 03 03 0a 00 07         # favourite modes
```

The payload of `1f 08` is the number of slots (10 on the QC Ultra) and a
big-endian bit set of the favourite modes: removing the star of Aware
(slot 1) in the Bose app changed `00 07` to `00 05`. `1f 02` reads the
same in the three built-in modes, and did not change when a mode was
added, edited or deleted. The write of `1f 08` is below.

`1f 05 02 01 xx` sets "Remember my mode" (verified).

### Favourite audio modes — `get_audio_mode_favorites`, `set_audio_mode_favorites`

Verified on 2026-12-23 on the QuietComfort Headphones (2nd Gen), firmware
10.12.14+gde0210e, and on the QC Ultra, firmware 1.6.7. The QC45 value is
unknown.

```text
# QuietComfort Headphones (2nd Gen)
> 1f 08 01 00
< 1f 08 03 03 0b 00 07             # 11 slots; favourites = slots 0, 1, 2
> 1f 08 02 03 0b 00 0f             # star Cinema (slot 3)
< 1f 08 03 03 0b 00 0f
> 1f 08 02 03 0b 00 07             # restore
< 1f 08 03 03 0b 00 07

# QC Ultra
> 1f 08 02 03 0a 00 05             # 10 slots; remove the star of Aware (slot 1)
< 1f 08 03 03 0a 00 05             # a read in another connection says the same
> 1f 08 02 03 0a 00 07             # restore
< 1f 08 03 03 0a 00 07
```

The reply and the write payload are `[slot_count, mask_hi, mask_lo]`;
bit `n` marks slot `n`.

Writing updates byte 5 of the affected `1f 06` slot payload (`00` not
favourite, `01` favourite), on both.

Free-slot bits are accepted and preserved, on both. On the QuietComfort
Headphones (2nd Gen), with slot 4 free, `00 17` reads back `00 17` and
slot 4's favourite byte becomes `01`. A mode created in a free slot
inherits its bit: on the QC Ultra (2026-12-24), a mode created in a slot
that had the bit started as a favourite (`00 0b` before and after), and
one created in a slot without it did not. Deleting a mode clears its bit,
on both.

The QC Ultra, firmware 1.6.7, wants at least two favourites (2026-12-24):

```text
# With two favourites
> 1f 08 02 03 0a 00 04             # leave only one
< 1f 08 04 01 08                   # ERROR; the same with 00 02, 00 01 and 00 00
> 1f 08 02 03 0a 00 05             # still two: slots 0 and 2
< 1f 08 03 03 0a 00 05             # 00 03, 00 06, 00 07, 00 09 and 00 18 work too

> 1f 09 05 01 03                   # delete one of the only two favourites
< 1f 09 04 01 08                   # ERROR, and the mode stays
```

It counts bits, those of free slots too: `00 09` and `00 18` were accepted
with slots 3 and 4 free. The deletion was refused in 4 of 4 tries, with
the lists `00 09`, `00 0a` and `00 0c`; with three or more favourites, or
when the mode is not a favourite, it works (`< 1f 09 06 00`).

The QuietComfort Headphones (2nd Gen), firmware 10.12.14+gde0210e, refuse
a list with only one favourite too (2026-12-28, AudioVek 0.19.0): with
`00 07`, `--audio-mode-favorites 0`, which asks for only Quiet
(`1f 08 02 03 0b 00 01`), got ERROR `08`, and the list stayed `00 07`.
Two are enough: without the star of Aware, the button went only between
Quiet and Immersion. Not tried there: a single favourite in another slot,
whether the bits of free slots count, and deleting one of the only two
favourites.

The rest was observed on the QuietComfort Headphones (2nd Gen) only,
except for the last paragraph. A local write emits `1f 06` for the
affected slot and `1f 08` with the new mask; a change made in the Bose
app emits `1f 06` only.

Validation:

* The count must match the device: `1f 08 02 03 0a 00 0f` answers ERROR
  `08`.
* Bits outside the slot count: the mask `0f ff` was accepted and read back
  as `07 ff`; `08 00` (slot 11 only) and `80 00` (bit 15) answer ERROR
  `08`.
* An empty mask (`00 00`), or one with only slot 0 (`00 01`), answers
  ERROR `08`.

The Action button cycles only favourite modes that hold a mode, so a
favourite free slot is skipped: with `00 07` (slots 0-2) it went Quiet ->
Aware -> Immersion -> Quiet, skipping Cinema; after starring Cinema
(`00 0f`) it went Quiet -> Aware -> Immersion -> Cinema -> Quiet.
Restoring `00 07` removed Cinema from the cycle.

The button of the QC Ultra, firmware 1.6.7, also goes only through the
favourites (2026-12-23): with Quiet and Immersion (`00 05`), seven changes
made with the button went only between slots 2 and 0, never to Aware
(slot 1).

### Audio modes on the QC45

Captured on firmware 4.0.4-4360+de6a887, 2026-10-31. Same requests and
the same 47-byte `1f 06` payload, with these differences:

```text
> 1f 06 01 01 04                    # slot 4 and above
< 1f 06 04 01 06                    # ERROR 06, not 08

> 1f 03 05 02 xx 00                 # Switch to slot xx
< 1f 03 07 00                       # PROCESSING only, no RESULT within 10 s
> 1f 03 01 00                       # sent right after: already the new slot
< 1f 03 03 01 xx
```

`set_audio_mode` reads the slot back with a GET after a PROCESSING
packet.

| Slot | Name    | Bytes 1–5          | Last 9 bytes                    |
| ---- | ------- | ------------------ | ------------------------------- |
| 0    | Quiet   | `00 01 00 00 01`   | `00 00 00 01 00 00 00 00 00`    |
| 1    | Aware   | `00 02 00 00 01`   | `00 00 00 01 0a 00 00 00 00`    |
| 2    | Commute | `00 07 01 01 01`   | `00 00 00 09 00 00 00 00 01`    |
| 3    | (empty) | `00 00 01 01 00`   | `00 00 00 09 05 00 00 00 00`    |

Slot 3 has an empty name instead of "None"; `audio_modes()` skips it.

```text
> 1f 00 01 00   < 1f 00 03 05 "1.0.0"          # block version
> 1f 02 01 00   < 1f 02 03 06 02 02 00 00 00 09   # unknown
> 1f 05 01 00   < 1f 05 03 01 00               # "Remember my mode"
> 1f 08 01 00   < 1f 08 03 02 04 07            # unknown
```

`1f 05 02 01 xx` sets "Remember my mode" (verified).

## Other blocks (QC Ultra)

A GET of function `00` of every block from `00` to `3f` (firmware
1.6.7) answers the block version for `00`–`07`, `09`, `0d`, `12` and
`1f` (all "1.1.0" except `03` "1.2.0" and `1f` "1.0.0"), ERROR `18`
for `08` and `16`–`1a`, and ERROR `03` for the rest. A GET of every
function `00`–`1f` of the existing blocks answered 111 times; the
known ones are in the sections above. Some others:

| Request    | Reply payload                                | Note                         |
| ---------- | -------------------------------------------- | ---------------------------- |
| `00 0c`    | 16 bytes                                     | an id                        |
| `00 0f`    | "Bose QC Ultra Headphones"                   | product name                 |
| `00 11`    | `00` + own address                           |                              |
| `04 09`    | the laptop's address                         | the requesting device?       |
| `05 0f`    | `00`/`01`/`02`                               | immersive audio, see below   |
| `05 11`    | 98 bytes                                     | unknown; see 2nd Gen's note  |
| `07 01`    | `08 73`                                      | unknown                      |
| `0d 01`    | `1f 83`                                      | unknown                      |
| `12 09`    | a PEM public key                             | authentication               |
| `12 0c`    | "Lonestarr"                                  | platform codename            |
| `12 0d`    | "OTG-QCC-384"                                | Qualcomm QCC384x chip        |

### `05 0f` immersive audio — `immersive_audio()`, `set_immersive_audio(setting)`

```text
> 05 0f 01 00
< 05 0f 03 01 xx
# xx: 00 off, 01 still ("Fijo"), 02 motion ("Movimiento")
> 05 0f 02 01 01    # set still: the app followed and the sound stayed in front
```

Any value other than the mode's own makes `1f 03` read `ff` and `01 05`
answer ERROR `08`.

## Device notes

### QC35 II

Product `4020`, firmware 4.8.1. Channel 8. Status dump with extra
packets (above). Volume scale 25. Media keys work.

Checked against the Bose Connect app 28.0 (2026-12-06), with its
traffic captured: the app offers noise cancelling (`01 06`), the
Action button (`01 09` and `10 02`), self voice (`01 0b`),
auto-off (`01 04`), voice prompts and their language (`01 03`), the
connections (block `04`) and "Music sharing". It has no equalizer, no
audio modes and no party mode. `01 05`, `01 0e`, `01 0f`, `01 14`,
`01 18`, `01 1b` and `05 0f` answer ERROR `04`, block `1f` ERROR `03`,
`04 0b` ERROR `01`, and `01 07` gets no answer.

### QC Ultra Headphones

Product `4066`, firmware 1.6.7, codename "Lonestarr", Qualcomm
QCC384x. Channels 2 and 1, one client each. Longer payloads for
firmware, battery, language and auto-off; no noise cancelling, audio
modes instead. Volume scale 31, clamped. "Next" works; `01` only
plays and `02` only pauses, and the key that matches the source's
state locks every media key (see block 05). With multipoint off it accepts
one source at a time, so the laptop needs multipoint on to connect
next to the phone. Refuses a new connection for about a second after
the previous one. Sends notifications to a second client only after a
subscription (see `09 02`).

It answers a connect (`04 01`) with PROCESSING after 0.1 to 0.2 s and
never sends the RESULT (none in 32 s). `04 05` read the phone as
connected 0.73 to 2.22 s after the request (five connects, 2026-12-22;
see block 04). With the phone's Bluetooth off it sent PROCESSING and
then neither RESULT nor ERROR in 25 s, and `04 05` kept reading
disconnected; another time, with the phone's Bluetooth switched off a few
seconds before, it sent ERROR `0d` after 13 s.

Verified on a QC Ultra, firmware 1.6.7, 2026-12-22: after a connect to a
phone whose Bluetooth was off, later connects to that phone were
acknowledged but the phone never saw a connection, with its Bluetooth on
again (2 of 2). Reconnecting the computer did not help (tried once);
switching the headphones off and on did (1 of 1). Switching the phone's
Bluetooth off and on without a connect in between did no harm (1 of 1).
After the connect that ended in ERROR `0d`, the phone connected by itself
when its Bluetooth came back; a connect from the headphones was not tried.

Checked against the Bose app 13.4.2 (2026-12-06), with its traffic
captured: the app offers the audio modes and their noise-cancelling
level (block `1f`), multipoint (`01 0a`), immersive audio (`05 0f`),
the equalizer (`01 07`), the shortcut (`01 09`), self voice (`01 0b`),
auto-off (`01 04`), on-head detection (`01 18`, `01 1b`), voice prompts
(`01 03`) and pairing mode (`04 08`). It has no party mode and no
noise-cancelling level outside the modes. `01 06`, `01 0e`, `01 0f`,
`01 14` and `04 0b` answer ERROR `04`.

### QC45

Product `4039`, firmware 4.0.4-4360+de6a887. Channel 8. No `01 06`:
`01 06 01 00` answers ERROR `04`, so no noise cancelling, audio modes
instead (four slots, see block 1f). The 7-byte `01 03` payload of the
QC Ultra, without its battery prompt; voice prompts and language
verified (see `01 03`). Equalizer, shortcut and self-voice as on the
QC Ultra (see `01 07`, `01 09`, `01 0b`). Play/pause never completes (see block
05). Immersive audio, auto play/pause and auto answer are not tested.

### QuietComfort Headphones (2nd Gen)

Product `4083`, firmware 10.12.14+gde0210e, observed on 2026-12-22.
Audio modes instead of noise-cancelling levels: `01 06` answers ERROR
`04`, and `01 05` reads the current mode's level (`01 05 03 03 0b 00
03`) but a write is answered with ERROR `05`. Block `1f` has four
built-in modes (slots 0..=3) and seven editable slots (4..=10); slot 11
answers ERROR `08`. Its `1f 06` payload is 48 bytes (`30`), the 47-byte
layout plus one more byte: `00` when the slot holds a custom mode, `01`
when it holds a built-in one or is free:

```text
> 1f 03 01 00
< 1f 03 03 01 00                 # current mode: slot 0 (Quiet)
> 1f 06 01 01 00
< 1f 06 03 30 00 00 01 00 00 01 "Quiet" ... 01
> 1f 06 01 01 01
< 1f 06 03 30 01 00 02 00 00 01 "Aware" ... 01
> 1f 06 01 01 02
< 1f 06 03 30 02 00 22 00 00 01 "Immersion" ... 01
> 1f 06 01 01 03
< 1f 06 03 30 03 00 24 00 00 00 "Cinema" ... 01
```

garionberg tested that last byte on these headphones (comment on #265).
It was `01` in the built-in slots 0 to 3 and in the free slots 4 to 10.
It was `00` in custom modes in slots 4, 5 and 6, also with the name of a
built-in mode, after modifying the mode, while it was the current mode
and after reconnecting, and `01` again once the mode was deleted. The
custom mode of slot 10 below has `00` too. Observed on this product
only.

Switching modes (`1f 03 05 02 <slot> 00`) was verified between Quiet and
Aware; creating and deleting a custom mode in slot 4 was verified. A
custom mode saved in slot 10, with slots 4 to 9 in use (`--save-mode
name=Slot10Test,nc=7,immersive=still` takes the first free slot),
answers:

```text
> 1f 06 01 01 0a
< 1f 06 03 30 0a 00 00 01 01 00 53 6c 6f 74 31 30 54 65 73 74 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 1d 03 00 01 01 00 00
> 1f 03 05 02 0a 00
< 1f 03 03 01 0a                 # switched to slot 10
```

After deleting it (`1f 09 05 01 0a`), the slot reads as free again, with
the same payload as before. `01 0e`, `01 0f`, `01 14`, `05 0f`, `01 18`,
`01 1b`, `1f 05` and `04 0b` answer ERROR `04`. Self voice (`01 0b`),
the equalizer (`01 07`) and pairing mode (`04 08`) answer; self-voice
and equalizer writes were verified. The battery-prompt write is ignored.
`01 09` reads the 11-byte QC45 payload and writes work for voice
assistant (`01`), Spotify (`10`), immersive audio (`13`) and off (`0e`);
battery level (`03`) and noise cancelling (`02`) were ignored.

Further captures on 2026-12-23, same firmware:

Pairing mode (`04 08`) writes work:

```text
> 04 08 05 01 01
< 04 08 07 00
> 04 08 01 00
< 04 08 03 01 01
> 04 08 05 01 00
< 04 08 07 00
> 04 08 01 00
< 04 08 03 01 00
```

Media keys: `05 03 05 01 01` (play) while playing returned ERROR `06`
without locking the media keys; `05 03 05 01 02` (pause) paused; `05 03
05 01 01` while paused played. Volume notifications: no `05 05`
notifications arrived in 20 s without a subscription while the volume
controls were pressed; after `09 02` subscription, `05 05` notifications
`[1f 11]` and `[1f 0f]` arrived.

garionberg then ran the command-line tool on these headphones, same
firmware (comment on #272). `--pairing on` put them in pairing mode, and
after `--pairing off`, `04 08 01 00` read `04 08 03 01 00`.
`--send-media-key pause` paused the music and, repeated while it was
paused, sent play and resumed it. `--watch 30` subscribed with
`09 02 02 04 01 05 02 37` (mask `01`, blocks 0, 1, 2, 4, 5, 9, 16 and
18), and the volume controls sent `05 05` notifications: `[1f 10]` at
6.9 s and `[1f 0e]` at 8.3 s.

`1f 0a` reads `1f 0a 03 05 00 00 00 00 01`; byte 2 is `00` off, `01`
still and `02` motion. The first byte was `00` or `0a` depending on the
state and is not decoded. The app's notifications carried `1f 0a [00 00
01 00 01]` for Still and `1f 0a [00 00 02 00 01]` for Motion.

`05 11` returns a 98-byte payload. Running "Calibrate Immersive Audio"
in the Bose app changed only `05 11`; all other settings, slots,
favourites, mode, volume and `--info` stayed the same. In the 98-byte
payload, byte 0 changed `00` to `01`, bytes 50-59 and 62-65 changed, and
bytes 80-81 and 96-97 changed from `ff ff` to `f7 9d`. The calibrated
state persisted across a Bluetooth disconnect/reconnect. The semantics
are unknown and the app offered no reset.

What these headphones do not do, also from garionberg's tests of
2026-12-23 (#266):

* Multipoint (`01 0a`): a write is ignored, and it still reads `07`.
* Voice prompts: writes with 1, 2 and 7 bytes of payload are ignored.
* Auto-off (`01 04`): 1440 minutes is not supported; it reads back as
  160 minutes.
* The media key `previous` (`05 03 05 01 04`) is answered with success
  and has no effect.
* Switching LE Audio on or off in the Bose app restarts the headphones,
  and nothing read over RFCOMM shows which one it is.

### SoundLink Color II

Product `400d`, firmware 4.0.1. Verified on two speakers with a raw
RFCOMM client that reads every byte of each reply.

**The speaker switches itself off at its 10th RFCOMM connection to
channel 8, or at its 9th while other channels are open.** On one
speaker, every count seen fits this rule, and so do the runs from
Windows 11 on a second one. Every opening and every closing of a
connection to channel 8 uses one of 19 places for good, so each
connection uses two. A few other channels each take one of the places
while they are open and give it back when they close:

* the phonebook (PBAP) channel the speaker opens to the computer
  after the hands-free link comes up, when the computer offers PBAP
  (BlueZ does while `obexd` runs);
* the remote control (AVRCP) channel;
* music playing while the AVRCP channel is open.

The hands-free (HFP) link, an open A2DP stream (playing or not) while
AVRCP is closed, and SDP queries take no place. Opening a new AVRCP or
A2DP channel needs a free place at that moment, even though an open
A2DP stream then takes none; a request the speaker refuses needs none.
The speaker switches itself off at the first request that needs a
place when none is left: an opening or a closing on channel 8, or a
new AVRCP or A2DP channel it would accept. Music playing while AVRCP is
closed, and a new AVRCP channel when no place is left, were only tested
with the PBAP channel open.

The first four rows were measured from Linux on one SoundLink Color II
(firmware 4.0.1, 2026-12-12 to 2026-12-15), with the phone's Bluetooth
off and the laptop opening one connection after another, each row seen
at least twice. The last two were measured from Windows 11 on another
speaker, as described below the table:

| Open during the laptop's connections             | The speaker switches off at |
| ------------------------------------------------ | --------------------------- |
| nothing, HFP only, or an A2DP stream not playing | the closing of the 10th     |
| PBAP (with HFP), with or without music playing   | the opening of the 10th     |
| PBAP and AVRCP, no music playing                 | the closing of the 9th      |
| PBAP and AVRCP, music playing                    | the opening of the 9th      |
| HFP, A2DP and AVRCP, no PBAP, no music playing   | the opening of the 10th     |
| HFP, A2DP and AVRCP, no PBAP, music playing      | the closing of the 9th      |

The older observations further down that ended at the 9th connection
did not record which of these channels were open.

The first row also holds from Windows 11 (one run of the command-line
tool, 2026-12-21, on a speaker whose count started from zero): 10
connections to channel 8 and no other channel open, every one answered;
the speaker never answered the DISC frame of the 10th and beeped 2.5 s
later, the link dropped at its 20 s supervision timeout, and the 11th
command got no answer. Windows had the speaker's link key from Linux
and had set up none of its services.

The last two rows were measured from Windows 11 (Intel AC 9260 adapter,
2026-12-23) on the speaker of that 2026-12-21 run, not the one of the
first four rows; model and firmware are the same. It was paired in the
normal way from the Windows Settings, so that Windows set up its audio
services: HFP, A2DP and AVRCP were open in every run, and PBAP was not,
because Windows set up no such service. Windows opened the channels in
the first of the four runs, right after the pairing; in the other three
the speaker did, when it reconnected by itself after being switched on.
Each row was seen in both of its two runs, with the phone's Bluetooth
off, the count starting from zero and the command-line tool run once per
connection:

* No music playing (the A2DP stream open but not started): 9 connections
  and AVRCP use the 19 places, so the opening of the 10th finds none.
* Music playing (a 400 Hz tone over A2DP, without a gap during the whole
  run): the opening of the 9th takes the last place (9 openings, 8
  closings, AVRCP and the music), so its closing finds none. The AVRCP
  play status Windows gave the speaker was "Stopped" all the time.

In the four runs the beep came 2.1 to 2.5 s after that last opening or
closing, and the link dropped at its 20 s supervision timeout. The
laptop was the central, also when the speaker had reconnected by itself.
A play status of "Playing" and a call (an open SCO link) were not tested
in these runs.

On a closing, the speaker acknowledges the RFCOMM DISC frame at the
baseband but never answers it (no UA). On an opening, it accepts the
connection but answers no request on it. In the recorded tests it then
beeped once (a low tone, then a higher one) 2 to 5 s later and
switched itself off with every light dark. The link dropped at its
supervision timeout: 20 s when the laptop was the central, 5 s when the
speaker was (with the phone connected). It has to be put on charge to
power on again. The last connection, with nothing else open:

```text
# 10th connection: its opening takes the 19th and last place
> 00 01 01 00
< 00 01 03 05 31 2e 30 2e 34
> 02 02 01 00
< 02 02 03 01 64
# the laptop closes it: no place left, no UA, one beep, it goes off
```

What is sent does not matter: the handshake and a battery query are
enough, and a connection that gets no reply counts too. An attempt
that never connects (Page Timeout, `EHOSTDOWN`) does not. Neither does
the spacing between connections (from 2 s to 30 s). Disconnecting and
reconnecting the speaker does not reset the count. Switching it off and
on with its power button while on charge does not reset it either:
after 3 connections and a power-off and power-on with the button, the
6th connection switched it off. Nor does switching itself off when idle
and being switched on again (seen once). After the speaker has switched
itself off at the limit, the count starts again from zero: every test
above started from there. A single connection kept open for minutes
with many requests is fine.

The hands-free connections the computer opens use no place, whether
they stay open or close. After a fresh power-on with the phone's
Bluetooth off, BlueZ opened 13 Bluetooth links and 24 RFCOMM channels
of its own (hands-free profile and the like) and the speaker stayed on
(2026-10-29). The connections the speaker opens to the phone on every
Bluetooth link (the phone's channel 19) leave nothing behind once
closed: after four such links, the laptop's 9th connection was still
the one that switched it off (one speaker, 2026-12-12). After a
disconnect the speaker may not answer a new connection (Page Timeout)
for 10 to 30 s.

Every connection to channel 8 counts, whoever opens it, so a few
launches of the phone's app leave room for only a few CLI connections.
The phone's Bose Connect app 28.0 opens channel 8 each time it starts.
After it had opened it 5 times since the speaker was switched on
(counted in the phone's Bluetooth capture; one of them came before a
power-off and power-on with the button), the laptop's first 3
connections were answered and its 4th, the 9th in all, switched the
speaker off (one speaker, 2026-12-12). The Bose Music app 13.4.2 did
not open channel 8 of this speaker in the cases tried: the speaker or
another headset connecting to the phone, and the app open on screen
for 60 s.

**Joining two speakers (party mode) uses places on both.** Measured on
two speakers (firmware 4.0.1, 2026-12-24; the last run, 2026-12-25).
Places used besides those of the laptop's own connections, on the speaker
asked for the join (the first one) and on the one joined to it (the other
one); a left and right swap asks the other one for the next join. The
first two runs were made with no sound, the phone's Bluetooth off and
both counts at zero before each one:

| Music source and client   | Joins and separations                             | On the first speaker         | On the other one                               |
| ------------------------- | ------------------------------------------------- | ---------------------------- | ---------------------------------------------- |
| laptop, party mode only   | 4 and 4                                           | 8                            | 8                                              |
| laptop, party mode only   | 4 and 3                                           | 10, still joined (seen once) | 8, after the first one had switched itself off |
| phone, stereo             | 4 and 4; 3 joins by the swap                      | 8                            | 8 or 9: one channel may still have been open   |
| laptop, command-line tool | 1 and 1                                           | 2                            | 2                                              |
| laptop, desktop app       | 3 and 3; 2 joins in stereo, 1 of them by the swap | 7                            | 7                                              |
| laptop, desktop app       | 3 and 3; 2 joins in stereo, both by the swap      | 6                            | 7                                              |

So every join that finished left 2 places used on each speaker, however
it ended, and took 4 on the first one while it lasted. In the run before
the last each speaker had used one place more than that: 11 with those of
the laptop's 2 connections. One of the two switched itself off one
connection earlier than 2 places per connection and per join predict. In
the last run, with two swaps, it was still one place more at most: the
first speaker had used exactly what its 3 connections and its joins
account for, 12 in all, and the other one, one place more, 11 in all with
its 2 connections. In no run did a speaker use more than one place more.
What uses that place is not known; the captures do not tell.

A join asked for while the other speaker was switched off got ERROR `0d`
after 20.6 s and left 2 places used on the speaker asked for it (measured
once). While a join lasts, the joined speaker does not answer the laptop
(2 tries of 2, 17 s of waiting).

Not measured: what a join takes on the joined speaker while it lasts,
whether the 2 that stay are used at the join or at the separation, and
music playing. The library counts 4 places on both speakers while a join
lasts, in those cases too, and one spare place on each speaker, once, with
the first join since its count started: a count too high only warns too
early, and one too low switches the speaker off (see
`session_count::JoinCounter`).

After it powers on again from that switch-off, the speaker answers no
request until a client sends the handshake (`00 01 01 00`): 8
connections that sent only a battery query got no reply. Once one
connection has sent it, the next ones are answered without it. The
library always sends it. Verified on a SoundLink Color II, firmware
4.0.1, in three connections right after such a power-on:

```text
# 1st connection, no handshake: no reply
> 02 02 01 00
# 2nd connection
> 00 01 01 00
< 00 01 03 05 31 2e 30 2e 34
> 02 02 01 00
< 02 02 03 01 64
# 3rd connection, no handshake
> 02 02 01 00
< 02 02 03 01 64
```

With a 3.5 mm cable plugged in, the speaker switches Bluetooth off
completely (its Bluetooth light goes off and connections fail with
`EHOSTDOWN`), so nothing can be read over RFCOMM in that mode.

Every CLI invocation opens and closes one connection, so on this speaker
a handful of commands in a row is enough to switch it off. Long-lived
clients (the GUI) should keep one connection open.

Media keys work; volume scale 100 with 99 the highest accepted level;
the volume reply comes twice; the paired-device replies differ from
the C acknowledgements (see block 04). Keeps at most two connections.
Pairing mode works (see block 04).

Checked against the Bose Connect app 28.0 (2026-12-06), with its
traffic captured: the app offers the name (`01 02`), the connections
(block `04`), party mode (`04 01`, `04 0b`), auto-off (`01 04`) and
voice prompts with 13 languages (`01 03`). It has no equalizer, self
voice or noise cancelling. `01 05`, `01 06`, `01 09`, `01 0e`, `01 0f`,
`01 14`, `01 18`, `01 1b` and `05 0f` answer ERROR `04`, block `1f`
ERROR `03`, and `01 07` gets no answer.

### NC 700 Headphones

Product `4024`, firmware 1.8.2-11524+e0f7590 (2026-11-04). Control
channel RFCOMM 8. The Bose Music app also talks BMAP to it over BLE;
that is not implemented here.

Every setting below was read from a laptop and compared with the Bose
Music app's screens. Each write was read back from the device and the
setting then put back. Noise cancelling, the favourites, the shortcut,
the equalizer, the volume and self voice were also checked by ear or in
the Bose Music app after a write from the laptop. The remember-last-setting
and motion auto-off switches, the voice prompts and the auto-off were
confirmed by read-back only.

* **Settings:** noise cancelling in steps (`01 05`), remember last
  setting (`01 0e`), favourites (`01 0f`), motion auto-off (`01 14`),
  equalizer (`01 07`, bass, mid and treble in `-10..=10`, same layout as
  the QC Ultra), self voice (`01 0b`, same reply `01 02 0f`), auto-off
  (`01 04`, 1-byte layout: 20 minutes and never were written; the app
  lists 5, 20, 40, 60, 180 minutes and never), voice prompts (`01 03`),
  volume (`05 05`, scale 16: `05 05 03 02 10 0a` is level 10 of 16;
  levels 9 and 10 were written), shortcut (`01 09`) and the paired list
  (`04 04`, read only).
* **Shortcut:** the reply is `01 09 03 0b 80 05 07 00 01 20 88 00 00 00 80`:
  button `80`, **event `05`** (the QC Ultra and QC45 use `09`) and the
  action `07`, the wake-word toggle. The action numbers are the same as
  on the QC models: `03` battery level, `10` Spotify, `0e` off, `01`
  voice assistant. `01 09 02 03 80 05 xx` was verified for battery,
  Spotify and the wake word.
* **The device does not answer some writes:** `01 04` (auto-off), `01 05`,
  `01 0e` and `01 0f` get no reply to a write, so the library reads the
  value back. `01 14` was echoed in the capture.
* **Voice prompts:** the payload is 5 bytes (`e1 00 01 81 5e`). Writing
  `01 03 02 01 xx` changes the language byte; the device stores it
  without the unknown flag in bit 6 (`e1` is read back as `a1`), so the
  confirmation compares the language and prompts bits only.
* **Not supported (ERROR `04` or `03`):** `01 06` (noise-cancelling
  levels of the QC35), `01 10` (on-head detection), `01 13` (LED
  brightness), `01 18` (auto play/pause), and block `1f` (audio modes).
* **Prompt language:** `--prompt-language fr` and back to `en` were
  written and read back (`a1` to `a2` to `a1`). The last two bytes of the
  reply, `81 5e`, look like a bit set of the supported languages, one bit
  per language code: English, French, Italian, German, Spanish, Chinese
  and Japanese.
* **Paired devices:** the list byte of `04 04` has one bit per listed
  device: `03` is both connected, `02` is only the second one (the phone
  was disconnected). A connect (`04 01 05 07 00 <address>`) is
  acknowledged with `04 01 07 06 <address>` (PROCESSING) and nothing
  else for at least 8 s. A disconnect (`04 02 05 06 <address>`) gets no
  reply at all. Both take effect, so the library accepts a PROCESSING
  without a RESULT and the CLI then checks the connection state. A phone
  usually reconnects by itself within seconds of a disconnect. The
  phone's Bose app holds the control channel when it is open: with the
  app running, the laptop gets "busy" or "connection refused".
* **Pairing mode (`04 08`):** `04 08 05 01 01` turns it on (the headphones
  say "ready to connect") and `04 08 05 01 00` turns it off. The write is
  answered with PROCESSING (`04 08 07 00`) or not at all, so the library
  reads `04 08 01 00` back: the reply is `04 08 06 02 <flag> <other>`, and
  the **first byte is the pairing flag**, `01` while pairing and `00`
  otherwise. The second byte changed between `00`, `01` and `03` and is
  not decoded. Mode stayed on for over a minute until it was turned off,
  and the off packet cleared the flag within 3 s. On the first try the
  headphones reset the control connection and dropped the laptop's
  Bluetooth link, which had to be reconnected with `bluetoothctl
  connect`; later runs did not.
* **Multipoint (`01 0a`):** reads `03`. The app's decoder takes bit 0 as
  enabled, bit 1 as supported and bit 2 as "disable supported", so
  multipoint is on and cannot be switched off on this model; nothing was
  written.
* **Remove a paired device (`04 03 05 06 <address>`):** removed a Pixel 7a
  from a list of three. The device sent no RESULT and no PROCESSING for the
  address (the call waited its full 15 s), but the list read back with two
  devices. The CLI therefore checks the list after a timeout instead of
  retrying.
