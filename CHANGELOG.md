# Changelog

All notable changes to this project are documented here. The format
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and
the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased][]

## [0.19.1][] - 2026-12-29

### Added

* Library: `take_device_changes`, also a method of `BoseDevice`, reads
  the packets a device sent by itself and returns `DeviceChanges`: the
  newest volume and the newest noise-cancelling level (`01 06`) among
  them. `take_volume_change` stays as it was.
* Desktop app, for people who work on it without the device:
  `AUDIOVEK_GUI_SIMULATOR=qc-headphones-2nd-gen` opens the window with
  simulated QuietComfort Headphones (2nd Gen), with their four built-in
  audio modes, seven free slots and volume scale of 31, and the value
  `no-volume` opens it with a headset that reports no volume.

### Changed

* Desktop app: an unknown value of `AUDIOVEK_GUI_SIMULATOR` ends the
  program with code 2 and a line with the valid ones. It was ignored, so
  a typing mistake opened the window with the real devices. An empty
  value still counts as not set.
* Desktop app: the volume of the simulated QC Ultra goes up to 31, like
  that of the real one, instead of 25.
* Desktop app, for people who build it inside the GNOME SDK, on an older
  system: the test command of `CONTRIBUTING.md` runs every test, and
  they all pass. It left out seven of them, because five failed there.

### Fixed

* Desktop app: the window follows the button that changes the noise
  cancelling at once. The QuietComfort 35 II sends the new level at each
  press of its Action button, but the window dropped it while it looked
  for volume changes, and showed the level only at its next read of the
  whole device, up to 60 seconds later. A press while the headphones
  answer another request still waits for that read.
* The QuietComfort 35 II is known not to have a party mode: it answers
  its read with an error, and the Bose Connect app offers none. With the
  experimental features on, the desktop app no longer shows the "Party
  mode" group on it, which never worked there. The command-line tool
  refuses `--party-join`, `--party-leave` and `--party-mode` on it, also
  with `--experimental`, and `--probe` no longer asks for the mode. In
  the library, `support` answers `Unsupported` for it instead of
  `Unknown`.
* Desktop app: the "Device volume" row stays in its place while the
  device reports no volume, as a SoundLink Color II or a QuietComfort
  35 II without an active source. The row used to go away, and
  everything below it moved, and moved back when the volume returned: a
  click could then land on another control. It is now disabled and
  without a number until the device reports a volume.
* A QuietComfort 35 II with its audio connected but no active source
  reads as none. It sends an address of zeros then, which
  `--active-device` printed as `Active device: 00:00:00:00:00:00`, and
  `get_active_source` and `BoseDevice::active_source` returned as an
  address. The option now prints `Active device: none` and both
  functions return `None`. The deprecated `get_active_device` returns
  `BoseError::AckMismatch` there, as it does on a QC Ultra.
* The help of `--audio-mode-favorites` asks for at least two modes. It
  said that one was enough on the QuietComfort Headphones (2nd Gen), but
  they refuse a list with only one, as the QC Ultra does.

## [0.19.0][] - 2026-12-28

### Added

* Audio-mode favourites (`1f 08`): `AudioModeFavorites`,
  `get_audio_mode_favorites`, `set_audio_mode_favorites`,
  `BoseDevice::audio_mode_favorites`, `BoseDevice::set_audio_mode_favorites`,
  `Feature::AudioModeFavorites`, `has_audio_mode_favorites` and the
  `--audio-mode-favorites` option.
  `--device-status` prints the favourites. Verified on the QuietComfort
  Headphones (2nd Gen) and the QC Ultra. The C API has the new number
  `AUDIOVEK_FEATURE_AUDIO_MODE_FAVORITES` (15).
* Library: `session_count::JoinCounter` counts the places a join takes on
  two SoundLink Color II, and `SessionCounter::read_mode` corrects the
  count with the party mode a speaker reports. `SessionStore::count` and
  `SessionCounter::count` also tell whether a join and the spare place
  are counted.
  `join_party_tracked` tells whether a join that failed was sent, and
  `leave_party` whether the speaker confirmed the separation; both are
  methods of `BoseDevice` too (`leave_party_confirmed`).
* The profile of the Bose QuietComfort Headphones (2nd Gen) (product
  `0x4083`, firmware 10.12.14): audio modes Quiet, Aware, Immersion and
  Cinema with seven editable slots, self voice, equalizer, pairing mode,
  the play and pause keys, the volume notifications of `--watch` and the
  shortcut (voice assistant, Spotify, immersive audio, off). The
  headphones use audio modes instead of the QC35 noise-cancelling
  levels and do not remember the last mode, so `--remember-mode` is
  refused and `--device-status` omits it. `get_audio_modes_for` and
  `BoseDevice::audio_modes_for` read a product's slot count, so the
  command-line tool lists all 11 slots.
* Desktop app: a "Profiles" group for the headphones with
  noise-cancelling levels (QC35 series), right before the headset
  controls. Each of the four profiles (Focus, Travel, Home and Quiet)
  sets the noise cancelling, the voice prompts and the auto-off in one
  go; the one marked is the one whose settings the headphones report.
  Below them, the quiet mode uses the settings of the Quiet profile;
  turning it off brings back the three settings from before, also after
  closing the app, using another device, or an error half way through
  turning it on. With the experimental features on, the group also shows
  for products whose noise-cancelling levels nobody has tested. The
  SoundLink Color II, the QC Ultra and the NC 700 do not have it.
* Desktop app: a star on each audio mode marks the favourites, the only
  modes the button on the headphones goes through (QC Ultra and
  QuietComfort Headphones (2nd Gen)). A click on the star adds the mode
  to the favourites or takes it away. At least two modes have to stay
  favourites, so that the button always has a mode to change to (the QC
  Ultra refuses a shorter list): with only two, neither can lose its star
  or be deleted until another mode has one.
* Desktop app, for people who review or test a change: CI makes a Flatpak
  of the window of every pull request, "AudioVek (Devel)"
  (`io.github.airvzxf.audiovek.Devel`). It installs beside a release, with
  its own settings and its own entry in the menu, and both can be open at
  once; its header bar has stripes. `CONTRIBUTING.md` says how to download
  it and what to check first. `packaging/flatpak/build-flatpak.sh` without
  a signing key now makes this one too, instead of a bundle that took the
  place of the release and could not update itself.

### Changed

* Library (breaking): `Feature::ALL` grows from 15 to 16 features, so its
  type is now `[Feature; 16]`.
* Library (breaking): `session_count::ResetEnd` has a new public field,
  `saved`: whether the count was saved as zero at the end of the reset.
  Code that takes a `ResetEnd` apart without `..`, or builds one, has to
  name it.
* Library (breaking): `profile::Profile` has a new public field,
  `remember_audio_mode`: whether the product remembers its last audio
  mode. The same applies to code that takes a `Profile` apart or builds
  one.
* Desktop app: with a phone as the music source, swapping left and right
  disconnects this computer's audio from the speaker once more, right
  before the speakers join again. Until now the last time was about a
  minute earlier, and with an audio link opened since then the speaker
  could drop this computer at the join. It is a precaution: in the two
  swaps measured with a phone, no audio link was opened again before the
  join.
* Desktop app, for people who build it: it now needs GTK 4.14,
  libadwaita 1.5 and Rust 1.92, instead of GTK 4.22, libadwaita 1.9 and
  Rust 1.95. That adds Ubuntu 24.04, Linux Mint 22, Debian 13 and
  Fedora 43. The packages still ask for the same versions as before.

### Fixed

* The session count of a SoundLink Color II includes the places its joins
  use (party mode); it said that more sessions were left than there were.
  On two speakers, firmware 4.0.1, every join left 2 of the 19 places
  used on each one and took 4 on the first one while it lasted. The
  command-line tool and the desktop app now count 4 on both speakers
  before a join and give 2 back when it ends: when the speaker confirms
  the separation or its party mode reads off. A speaker found joined by
  another program, such as the phone's app, is counted too. The first
  join also counts one spare place on each speaker, which stays until its
  count starts again: in two of the six runs measured, a speaker had used
  one place more than its sessions and joins account for (both speakers in
  one run, only one of them in the other), and what uses it is not known.
  A count too high only warns too early; one too low switches the speaker
  off.
  `--party-join` is refused when a speaker does not have enough free
  places for the join, or the one it connects to for that connection
  too, unless `--force` is given, and so are the desktop app's join and
  its left and right swap, the swap before it separates the speakers.
  `--sessions` says when a join is taking places. `--party-leave` says
  when the speaker did not confirm the separation, instead of always
  printing "Separated". The count file has a new `joined` line for each
  joined speaker and a new `spare` line for each one with the spare
  place, which older versions ignore.
* Without a folder to keep the session count in (on Linux, with neither
  `XDG_STATE_HOME` nor `HOME` set), the command-line tool no longer
  suggests `--reset-sessions`, which would leave the count unknown.
  `--reset-sessions` itself now refuses to run there, before it asks
  for confirmation and before it connects to the speaker: it used to
  switch the speaker off and then say that its count started from zero,
  with nothing saved.
* The desktop app no longer offers to reset the session count when
  there is no folder to keep it in: in the Flatpak, when the folder is
  not shared with it or is shared read-only; elsewhere, with neither
  `XDG_STATE_HOME` nor `HOME` set. The speaker's page says why instead. A
  reset asked from a page that is out of date is refused before the
  window closes its connection: it used to switch the speaker off and
  then say that its count started from zero, with nothing saved.
* The Flatpak no longer counts sessions in a folder that is not the
  computer's. When the permission for `~/.local/state/audiovek` is taken
  away, Flatpak leaves an empty folder there: the window took it as the
  shared one, counted in it and offered the reset, and the count was gone
  when the window closed. With a read-only folder the window showed a
  count without its own session, one session too many. It now counts
  nothing in either case.
* `--reset-sessions` also refuses to run when it cannot save the session
  count in its folder, such as one on a read-only or full disk, and
  says which path failed and why. It finds out with a real write that
  changes no count (`SessionStore::check_writable`, new in the library)
  before it asks for confirmation and before it connects to the
  speaker: it used to switch the speaker off and then say that its
  count started from zero, with nothing saved. The desktop app does the
  same check once the reset is confirmed and before the window closes its
  connection: no session runs, the dialog says why, and the page keeps
  its count and its button.
* When only the last save of a reset fails, with the speaker already
  switched off, the command-line tool and the desktop app say that the
  count could not be saved. Both used to say that it starts from zero,
  and it did not. `--reset-sessions` now ends with an error that tells
  how to correct the count file without spending sessions. In the desktop
  app, the reset's dialog says that the count was not saved, and the
  speaker's page shows no count until the next read, instead of 0 places
  used.
* The log of the desktop app says only once per run that the sessions of
  a SoundLink Color II are not counted, and why. It repeated that line
  several times for each connection.
* Media keys, connecting, disconnecting and removing a paired device,
  and joining and leaving party mode no longer wait for ever for a
  device that keeps sending other packets and never the result. The time
  limit of that wait (5 s for a media key, 30 s for a join and, for the
  others, 15 s from the start of the device's answer) was checked only
  when the device went quiet. It now ends the wait in both cases, with
  the same outcome. Reproduced with a simulated device; not seen on a
  real one.
* Connecting a paired device returns as soon as the phone is connected,
  also with headphones that never send the result of a connect, such as
  the QC Ultra Headphones: `--connect-device` took 15.6 to 15.9 s there,
  because it waited for the whole time limit. From 1 s after the
  headphones acknowledge the connect, the library now asks them about
  once per second whether the phone is connected (`04 05`). A phone that
  does not connect can still take the 15 s. Disconnecting and removing a
  device wait as before.
* A clear message when this computer still has a connection to the
  device. The command-line tool used to end with the system's error,
  `failed to connect to <address>: Device or resource busy (os error 16)`
  on Linux and `os error 10048` on Windows, and the desktop app showed
  the same text. It happens while another program on this computer uses
  the device, and for up to 20 s after a SoundLink Color II switched
  itself off as a session closed. Both now say that this computer
  already has a connection to the device, open or still closing, and to
  close any other program that uses it, check that it is on, and try
  again in half a minute. C programs get `failed to connect to <address>:
  this computer already has a connection to the device, open or still
  closing` in `message`, with the same code (-4), and swapping left and
  right in the desktop app says the same. In the library,
  `BoseError::is_channel_busy`, new, tells this case apart; the error is
  still a `BoseError::Connect` with the same system error inside.
* A clear message when a device accepts the connection and then does not
  answer. The command-line tool used to end with the system's error,
  `i/o error: Resource temporarily unavailable (os error 11)` on Linux
  and `os error 10035` on Windows, and the desktop app showed the same
  text. The command-line tool now says that the device accepted the
  connection but did not answer, and the desktop app that it does not
  answer; both say to check that it is still on, or to switch it off and
  on again. A later command that gets no answer says `the device did not
  answer in time`, and so does swapping left and right in the desktop
  app. C programs get that text in `message`, with the same code (-12).
  In the library, `BoseError::is_no_answer`, new, tells this case apart;
  the error is still a `BoseError::Io` with the same system error
  inside. Seen with a SoundLink Color II from Windows 11; the new
  message was tested from Linux with the same model.
* The tray icon of the desktop app follows the battery and the
  connection. The app never told the panel that they had changed, so the
  panel kept what it read at the start, before any device was connected,
  and KDE Plasma hid the icon. Hovering the icon shows the battery.
* A click on the tray icon of the desktop app shows its window, also when
  it is minimised or behind other windows. It used to do nothing.
* The tray icon of the desktop app also appears when the tray starts
  after the app, at login for example, and comes back when the tray
  restarts while the app is open. The app used to register its icon only
  once, at the start.
* The desktop app no longer crashes when the session bus closes while it
  is open, at the end of a session for example: it just ends. The Flatpak
  did not have this crash.
* Some rows of the desktop app showed a missing-image icon, because no
  icon theme has every name the app used. On GNOME, also in the Flatpak:
  "Auto-off", "Physical Bluetooth address", "Firmware version",
  "Versions", "Visible for pairing" and, in party mode, "Audio link from
  this computer". On KDE Plasma: "Shortcut", and "Audio on this computer"
  without an audio link. Where GNOME's older icons are installed, the two
  version rows had a colour icon instead.

### Security

* `zbus`, the D-Bus library of the command-line tool and of the desktop
  app's notifications, is 6.9.0, which fixes RUSTSEC-2026-0724: one D-Bus
  message with an unknown header field could cut a program off from
  D-Bus. On a computer whose D-Bus daemon passes such messages on, any
  local user could make the command-line tool fail to read the state of
  the audio link from BlueZ. Commands to the device do not use D-Bus.
* `field-offset` is 0.3.8: crates.io withdrew 0.3.6.

## [0.18.0][] - 2026-12-21

### Added

* The `test-util` feature of the library: `test_util::MemoryStream`,
  an in-memory connection with two ends that implements `BoseIo`, so
  code that uses the protocol functions can be tested without a socket
  or a headset, on any platform. It has a read timeout, as an RFCOMM
  socket does. The library's own tests now use it instead of a
  `UnixStream` pair.
* An experimental RFCOMM transport for Windows, over Winsock: the
  library and the command-line tool connect to a paired device there.
  Before channels 8, 2 and 1, they try the channels of the serial ports
  (SPP) that the device publishes in its service records (SDP), taken
  from the records Windows keeps or else asked of the device, because a
  QC Ultra Headphones publishes its channels 1 and 2, and on Windows a
  refused channel 8 holds up the next connection for about 20 s. A
  failed connection means the same as on Linux (refused, busy, no
  answer), so the channel fallback and the retries work as they do
  there. Tested on Windows 11 with a QC Ultra Headphones, a QC35 II and
  a SoundLink Color II, which with no other channel open switches itself
  off at its 10th connection, as on Linux.
  The releases have no Windows build of
  the tool: build it there with `cargo build --release -p audiovek-cli`.

### Changed

* No retry of a failed connection starts more than 30 s after the
  first try. Only Windows can get there, where connecting to one
  channel can take 20 s.
* The library and the command-line tool now compile on Windows and
  macOS; on macOS they cannot open a connection yet. The session
  count file is locked with `LockFileEx` on Windows, and its default
  folder is `%LOCALAPPDATA%\audiovek` on Windows and
  `~/Library/Application Support/audiovek` on macOS. The command-line
  tool needs BlueZ only on Linux: elsewhere `--audio-state` and
  `--reset-sessions` say they are not available, `--info` has no
  `Audio:` line, `--party-join` needs `--party-source`, and
  `--sessions` warns that the commands run there and the speaker's open
  channels are not counted. Nothing changes on Linux.

## [0.17.0][] - 2026-12-18

### Added

* The session count of the SoundLink Color II, which switches itself
  off after about 9 sessions (connections opened and closed). The
  library has `session_count`: the model (19 places, two per session,
  one more for each open phonebook or remote control channel and for
  music playing with remote control open), and `SessionStore`, a count
  per speaker in `~/.local/state/audiovek/session-count` that every
  program on the computer shares. `BoseError::reached_device` tells
  whether a failed open still used a session. The CLI recognises the
  speaker from BlueZ without connecting, says before every command how
  many sessions are left after it, and refuses the one that would
  switch the speaker off unless `--force` is given. `--sessions` prints
  the count without connecting, and `--reset-sessions` opens sessions
  until the speaker switches itself off, so that its count starts from
  zero.
* The session count in the desktop app. The page of a SoundLink Color
  II says how many sessions are left (only a short note while the
  count is unknown) and can reset the count, after a confirmation, in
  a dialog that shows how the reset goes and can stop it. The window
  keeps one connection open, one session; it refuses the session that
  would switch the speaker off and offers "Connect anyway" instead.
  The Flatpak reaches the count file that the CLI keeps in
  `~/.local/state/audiovek`.

### Fixed

* `make install` puts the desktop file, the metainfo and the icons
  under the application id (`io.github.airvzxf.audiovek`), as the
  packages do. It installed them as `audiovek-gui`, so the launcher
  entry (`Icon=io.github.airvzxf.audiovek`) had no icon and did not
  match the metainfo or the notifications. `make install` and `make
  uninstall` also remove the files of the old names, so an update over
  an earlier install leaves no second launcher entry.
* The SoundLink Color II notes: the speaker switches itself off at its
  10th connection, or at its 9th while its phonebook (PBAP) and remote
  control (AVRCP) channels are open. Every opening and every closing
  of a connection to channel 8 uses one of 19 places for good, and
  each of those channels, and music playing with AVRCP open, takes one
  of them while it lasts. The phone's Bose Connect app connections count
  too, and switching the speaker off with its power button (on charge)
  does not reset the count. After that switch-off the speaker answers
  no request until a client sends the handshake (the library always
  sends it). Verified on a SoundLink Color II, firmware 4.0.1; see
  `docs/protocol.md`.

## [0.16.0][] - 2026-12-11

### Breaking changes (library API)

* `BoseError` is `#[non_exhaustive]`: a `match` on it outside the
  library needs a wildcard arm (`_ =>`). New errors can then come in a
  release that is not a breaking one; `Unreachable` broke such matches
  in 0.15.0.

### Deprecated

* `get_active_device` and `BoseDevice::active_device`: use
  `get_active_source` and `BoseDevice::active_source`. They return
  `None` when the device has no active source, where the old ones
  return `BoseError::AckMismatch`, the same error as a malformed reply.

## [0.15.2][] - 2026-12-11

### Fixed

* A connection fails at once when retrying cannot help, for example
  with the Bluetooth adapter switched off (3 ms instead of 2 s). Only
  a refused connection (`ECONNREFUSED`) or a busy channel (`EBUSY`)
  moves on to the next channel and is retried. A device that does not
  answer and a link set up or torn down at the same moment (`EALREADY`,
  `ECONNRESET`, `ECONNABORTED`) are retried on the same channel.
  Verified on a QC35 II, firmware 4.8.1, and a QC Ultra, firmware
  1.6.7: with channel 2 of the QC Ultra held by another connection
  from this computer, the CLI still connects on channel 1.
* When a connection from this computer holds the channel, the error
  says `Device or resource busy` instead of the `Connection refused`
  of the last channel tried.

## [0.15.1][] - 2026-12-11

### Added

* `get_active_source` and `BoseDevice::active_source`: the address of
  the active source, the one that played last, or `None` when the
  device has none. `get_active_device` still returns
  `BoseError::AckMismatch` then.

### Fixed

* QC Ultra: `--active-device` failed with "device response did not
  match expected ACK" when no source had played through the headphones
  since they were switched on. The reply then carries no address
  (`05 01 03 03 00 0f 00`), and the CLI prints `Active device: none`.
  Verified on a QC Ultra, firmware 1.6.7.
* `--send-media-key` names the key it sent by what it does: `play`,
  `pause`, `play/pause`, `next` or `previous`. It printed `Pause` when
  it sent play and `PauseOnly` when it sent pause.

## [0.15.0][] - 2026-12-11

### Added

* `BoseError::Unreachable`: `connect()` failed with `EHOSTDOWN` or
  `ETIMEDOUT`, or got no answer within the 5 s send timeout. FFI
  return code `-14`. A `match` on `BoseError` needs an arm for it.

### Changed

* `Profile::play_pause_by_state` now means only that no key toggles,
  and is set for the QC35 II and the SoundLink Color II too. The lock
  of the QC Ultra is `Feature::PauseKey` being unsupported.

### Fixed

* QC35 II and SoundLink Color II: `--send-media-key pause` now pauses
  music that plays. Their play key (`01`) only plays a phone, so the
  CLI reads the play state (`05 02`) first and sends pause (`02`) when
  the source plays, play otherwise, as on the QC Ultra. Verified on
  both, with a phone and with this computer (`mpris-proxy`) as the
  source. `pause-only` stays allowed on them; the GUI already picked
  the key by the state it shows and does not change.
* A device that is switched off or out of range now fails in about
  17 s instead of 48 s, with a clear message. The library no longer
  tries channels 2 and 1 when channel 8 gets no answer, since the
  device answers on no channel; it still makes three attempts, as a
  SoundLink Color II streaming from a phone can leave one unanswered.
  The CLI prints `the device did not answer: it is switched off or out
  of range` instead of the OS error twice (`Host is down (os error
  112): Host is down (os error 112)`), and prints any other error's
  cause once. The GUI shows "Switched off or out of range." in the
  user's language. Verified with a QC35 II switched off or out of
  range (CLI 48.2 s before, 17.4 s after) and a QC Ultra switched off
  (GUI 17.4 s).

## [0.14.0][] - 2026-12-10

### Added

* Releases reach the AUR and Fedora COPR on their own: the release
  workflow ends by calling the new `packages` workflow, which pins
  the tarball checksum, builds and pushes `audiovek-cli` and
  `audiovek-gui` to the AUR, and starts the COPR build through its
  webhook and waits for it. The AUR recipes in the repository keep
  `sha256sums=('SKIP')`, so a release needs no checksum PR any more.
* QC Ultra: play and pause. Its `01` key only plays, `02` only pauses,
  and the one that matches the source's state locks every media key
  until the source changes state, so `--send-media-key pause` now
  reads the play state (`05 02`) first and sends pause when the source
  plays, play otherwise; the GUI's play/pause button does the same.
  `pause-only` stays refused there. Library: `play_pause`,
  `BoseDevice::play_pause` and `Profile::play_pause_by_state`.

### Changed

* `Profile` has a new field, `play_pause_by_state`.

### Fixed

* GUI: a click on a button under a pointer that had not moved since
  the page was last redrawn did nothing, so pressing play right after
  pause, or next twice, needed a mouse move in between. GTK sends a
  click to the widget it found under the pointer at the last motion,
  and the redraw removed the old page before the new one had a size.
  The new page now goes on top of the old one, which is removed once
  the new one is laid out. In the simulator, the play/pause keys now
  switch the play state.

## [0.13.0][] - 2026-12-09

### Added

* QC35 II: the Action button of the left earcup. `--shortcut
  assistant` or `--shortcut noise-cancelling` (each press cycles high,
  low and off), and `--device-status` shows it. Library:
  `ShortcutAction::NoiseCancelling`, `shortcut_button`,
  `set_shortcut_button` and `set_device_shortcut`, which uses the
  device's own button and event bytes and, on the QC35 II, chooses the
  Google Assistant when no assistant is chosen (otherwise the button
  does nothing). `has_shortcut` is true for the QC35 II.
* GUI: a "Shortcut" row in the headset controls of the QC35 II, the QC
  Ultra, the QC45 and the NC 700, with the actions each one offers.
  Library: `shortcut_actions` and the `Profile::shortcut_actions` field.
* A signed Flatpak repository of the window, published by each release
  on GitHub Pages: `flatpak install --user
  https://airvzxf.github.io/audiovek/io.github.airvzxf.audiovek.flatpakref`,
  then `flatpak update` installs each new release. The `.flatpak` file
  of the release updates from it too.

### Changed

* `ShortcutAction` has a new variant; exhaustive matches need an arm.
  `Profile` has three new fields, `shortcut_button`,
  `shortcut_actions` and `voice_assistant_select`.
* The `01 09` reply is read whatever its button byte, so the QC35 II's
  is no longer rejected.
* The published binaries are built with serde 1.0.230; 1.0.229 was
  yanked from crates.io.

## [0.12.2][] - 2026-12-07

### Security

* Desktop app: no longer uses chrono, which is unmaintained
  (RUSTSEC-2026-0543); the activity log takes its time stamps from the
  standard library.
* Dependencies refreshed to their latest compatible versions, which
  replaces pin-project-lite 0.2.18, yanked from crates.io.

## [0.12.1][] - 2026-12-07

### Security

* Desktop app: built with serde_json 1.0.157, which fixes
  RUSTSEC-2026-0649. The advisory concerns `RawValue`, which AudioVek
  does not use, so 0.12.0 is not known to be affected; this release
  moves the published binaries and packages to the fixed version.

## [0.12.0][] - 2026-12-07

### Added

* Desktop app: "Swap left/right" for two SoundLink Color II in stereo
  mode, with this computer or a phone as the music source. The speaker
  the app talks to plays the left channel, so the swap separates the
  speakers and joins them again from the other one, in about three
  minutes; the README has the command-line steps.

### Changed

* Desktop app and `--party-join`: before joining a SoundLink Color II,
  put it in pairing mode and disconnect it from this computer and any
  phone. In the tests, all but one of the joins with the speaker in
  that state worked, and both joins without pairing mode locked up the
  speaker in use.

* Device profiles, compared with the official Bose apps and their
  captured traffic: pairing mode (`--pairing`, the GUI switch) is now
  verified on the QuietComfort Ultra Headphones, which send the same
  bytes as the Bose app. Every feature of the SoundLink Color II and
  the QC Ultra, and all but the shortcut and party mode of the QC35 II,
  is now known to be there or missing, so `--experimental` no longer
  offers the missing ones (noise cancelling, audio modes, equalizer
  and the like) on these products. On the QC Ultra the stepped noise
  cancelling of `01 05` is read-only and is no longer offered.

## [0.11.1][] - 2026-12-06

### Added

* Packaging: the COPR repository also builds for Fedora 45.

### Fixed

* The AppStream metadata passes `appstreamcli validate` again: the
  old application ids `com.airvzxf.bose-connect-gui` and
  `io.github.airvzxf.bose-connect-app-linux` share one `<replaces>`
  block (the first one had been renamed to an id that never existed),
  and the developer is named in a `<developer>` block. CI validates
  the metadata and the desktop file.

## [0.11.0][] - 2026-12-05

### Added

* `--probe` in the CLI: reads every feature nobody has tested on the
  device and prints each request with the reply, the error code or
  `no answer`, as evidence for its profile. Only read requests are
  sent. `protocol::probe`, `Feature::ALL` and
  `Feature::probe_functions()` in the library do the work.
* `--experimental` in the CLI: a feature nobody has tested on the
  device is refused unless it is given, and then sent with a warning;
  `--device-status` also reads the untested settings, marked
  `(experimental)`. A feature known to be missing is refused with
  `the <product> does not support <feature>`. `Feature::name()` and
  `profile::product_name()` in the library name them in messages.
* "Experimental features" in the GUI menu, off by default: it also
  shows and reads the features nobody has tested on the device, in an
  "Experimental" group (party mode and audio modes keep their own
  group, marked "(experimental)"). An untested setting that does not
  answer is left empty instead of dropping the connection. Features
  the device is known not to have stay hidden.
* `audiovek_feature_support(device_id, feature)` in the C API: the
  profile's three states as an integer (`AUDIOVEK_SUPPORT_SUPPORTED`,
  `_UNSUPPORTED`, `_UNKNOWN`, or `_INVALID_FEATURE` for a number it does
  not know), with one `AUDIOVEK_FEATURE_*` constant per feature.
* Library examples: `device_tour` in Rust, `device_info.py` in Python
  with `ctypes`, and `feature_support.c` in C (built and run in CI).
* `util::parse_hex_packet()` in the library: the parser of
  `--send-packet`, shared by the CLI and the C API.
* `Dockerfile` that builds the CLI and the C library without a local
  Rust toolchain: `docker build --target artifacts --output
  type=local,dest=dist .`
* `profile` module in the library: a per-product table of features in
  three states (`Supported`, `Unsupported`, `Unknown`), with `lookup()`,
  `support()` and `is_supported()`. The `has_*` predicates now read it
  and answer as before.
* The profile also holds the other per-product differences: the
  `PauseKey` feature (refused where it is `Unsupported`: QC Ultra and
  QC45), the number of audio-mode slots, and the quirks `speaker`,
  `avrcp_player` and `volume_subscription`, with `is_unsupported()`,
  `audio_mode_slots()` and `quirk()`. The CLI and the GUI read them
  instead of checking product ids or `has_audio_modes`; behaviour is
  unchanged.

### Changed

* The project is now called **AudioVek**. Bose is a trademark of Bose
  Corporation; AudioVek is not affiliated with or endorsed by Bose.
* Repository: `airvzxf/bose-connect-app-linux` → `airvzxf/audiovek`
  (GitHub redirects the old URL).
* Crates: `bose-connect` → `audiovek`, `bose-connect-cli` →
  `audiovek-cli`, `bose-connect-gui` → `audiovek-gui`. The last
  `bose-connect*` versions point here and are yanked.
* Binaries: `bose-connect-app-linux` → `audiovek`, `bose-connect-gui`
  → `audiovek-gui`, `bose-connect-probe` → `audiovek-probe`.
* C API: `bose_connect.h` → `audiovek.h`, `libbose_connect` →
  `libaudiovek`, functions `bose_connect_*` → `audiovek_*`, constants
  `BOSE_CONNECT_*` → `AUDIOVEK_*`, `BoseConnectHandle` →
  `AudiovekHandle`, `BOSE_CONNECT_HEADER_PATH` →
  `AUDIOVEK_HEADER_PATH`.
* Application id: `io.github.airvzxf.bose-connect-app-linux` →
  `io.github.airvzxf.audiovek` (desktop file, metainfo, icons,
  Flatpak). Flatpak users install the new id; the settings of the
  old Flatpak are not moved.
* Packages: COPR `airvzxf/audiovek` (it obsoletes `bose-connect`),
  AUR `audiovek-cli` and `audiovek-gui`, Debian package `audiovek`.
* Environment variables: `BOSE_CONNECT_GUI_SIMULATOR` →
  `AUDIOVEK_GUI_SIMULATOR`, `BOSE_GUI_GRESOURCE` →
  `AUDIOVEK_GUI_GRESOURCE`.
* The window moves `~/.config/bose-connect/` to `~/.config/audiovek/`
  and the WirePlumber drop-in `60-bose-connect-44100.conf` to
  `60-audiovek-44100.conf` on its first start, when the new path does
  not exist yet.
* The `BoseDevice`, `BoseIo`, `BoseError` and other Rust types keep
  their names: they name the devices.

### Fixed

* `bose_connect.h` compiles as C again: `BoseConnectHandle` is an
  opaque type instead of a struct with a field C could not see.
* `--remove-device`, `--connect-device` and `--disconnect-device` wait
  up to 3 s for the device to start answering, instead of taking 1 s of
  silence as success.

## [0.10.0][] - 2026-12-04

### Added

* `--save-mode` creates or changes a custom audio mode on the QC Ultra
  and `--delete-mode` deletes it. In the library:
  `BoseDevice::audio_mode_slot()`, `write_audio_mode()`,
  `reset_audio_mode()` and the `AudioModeSlot` and `AudioModeSettings`
  types.
* `--prompt-language` and the GUI change the prompt language on the QC
  Ultra. In the library: `set_language_keep_prompts()`.
* Library: `BoseDevice::self_voice()` and `pairing()` read the
  self-voice level and the pairing mode.
* GUI: the overview page lists the QC Ultra's audio modes, switches
  between them, and creates, changes and deletes the user's own.
* GUI: a command that fails shows a message with the reason.
* Each release has a Flatpak bundle of the window
  (`bose-connect-gui-<version>-x86_64.flatpak`), for distributions
  without GTK 4.22.

### Changed

* The window's application id is now
  `io.github.airvzxf.bose-connect-app-linux`, as are the names of its
  desktop file, AppStream metadata and icons. A launcher pinned under
  the old id has to be pinned again.

### Fixed

* GUI: a device that connects or disconnects, audio that starts or
  stops, and paired or removed devices show at once instead of on the
  next 60 s read.
* GUI: while the window waits for the device, the settings show the
  value the user picked, not the old one.
* GUI: the self-voice row and the "Visible for pairing" switch show the
  device's own values instead of always "Medium" and off.
* GUI: "Visible for pairing" is hidden on devices without support for
  it, such as the QC Ultra, where it dropped the connection.

### Removed

* Library (breaking): `has_legacy_settings`, which was only false for
  the QC Ultra's prompt language.

## [0.9.0][] - 2026-12-02

### Added

* `--get-volume` prints the volume of the active source and the top of
  the device's scale. In the library: `BoseDevice::volume()`,
  `take_volume_change()` and the `Volume` type.
* GUI: the volume slider shows the real volume on the device's own
  scale and follows the changes made with the device's buttons.
* GUI: when this computer is the music source, the slider sets the
  volume of its audio link, so the desktop's volume follows it.
* GUI: when a SoundLink Color II cannot reach this computer's volume
  because BlueZ's mpris-proxy does not run, a row offers to start it.
* GUI: in party mode, the "Party mode" group says which volume
  controls change which speaker, and the window asks before it uses
  the second speaker, because that breaks the party.
* Packaging: an RPM spec for Fedora 44, published on COPR.

### Changed

* Library (breaking): `AudioState::classify` takes only the device's
  connection state and the transport states, and
  `DEVICE_STARTED_STREAM_FAILS` is gone.

### Fixed

* `--audio-state` and the GUI no longer say that a QC Ultra which
  connected by itself has no working audio stream: with BlueZ 5.88 that
  stream plays. The reconnect hint now shows only when BlueZ has no
  media transport for the device.
* CLI: `--disconnect-device` with this computer's own address no
  longer fails with "connection reset by peer" after a QC35 II obeyed
  it; the result is checked with BlueZ instead. A disconnect of
  another source is now really checked (the source has to read as
  disconnected), and the link is opened again for that check when the
  headphones closed it. A lost link is never retried on the same
  socket.

## [0.8.0][] - 2026-11-28

### Added

* GUI: the playback row follows this computer's media player as it
  changes (MPRIS `PropertiesChanged` and `Seeked`), so a pause or a
  new track in the player shows at once instead of on the next 10 s
  read.
* GUI: before a party-mode join with this computer as the source, the
  wait dialog says which music it paused (title and artist, from the
  player).
* Packaging: an Arch recipe for the command line tool alone,
  `packaging/aur/bose-connect-cli/PKGBUILD`, which builds without
  GTK. The window's recipe moved to
  `packaging/aur/bose-connect-gui/PKGBUILD` and no longer installs
  the command line tool, which the window does not use.

### Fixed

* GUI: a double click on "Join with…" opened two join dialogs;
  answering the first left the second on screen, still offering a
  join with the default source. Only one opens now.
* Build: the minimum Rust version was 1.85 for the whole workspace,
  but only the library builds with it. The command line tool now
  declares 1.89 and the window 1.95, the versions their
  dependencies need; CI builds the library and the tool with them.
* Packaging: the Arch recipe of the window and the Debian package
  (`cargo deb -p bose-connect-gui`, configured in the GUI's
  `Cargo.toml`) build again. Both install the window, the desktop
  file, the metainfo, the icons and the bash completion from their
  real paths, and require GTK 4.22 and libadwaita 1.9; the Debian
  package also installs the command line tool. The desktop file
  lost two actions whose options the window does not have.
* Packaging: every release attaches a Debian / Ubuntu package
  (`bose-connect_<version>-1_amd64.deb`, built on Ubuntu 26.04 by
  `packaging/debian/build-deb.sh`); CI builds and installs it on
  every pull request.

## [0.7.0][] - 2026-11-25

### Added

* Music status (`05 02`), verified on a SoundLink Color II and a QC
  Ultra: library `get_music_status` / `BoseDevice::music_status`
  (`MusicStatus`, `PlayState`) and the CLI's `--music-status`: play
  state, position and, when the source sends them, title, artist and
  album.
* `MediaKey::PauseOnly` (`05 03 05 01 02`, CLI `pause-only`): a
  SoundLink Color II pauses a playing phone with it, while `Pause`
  (`01`) only resumes there.
* GUI: the playback row shows what plays (title, artist, album and
  the time into the track, which advances every second while it plays;
  the length too when this computer plays it) and a play/pause button
  that matches it, re-read every 10 s on the device page. With this
  computer as the source the row reads and controls its media player
  (MPRIS) directly; otherwise it uses the device. On a QC Ultra the
  play/pause key stays disabled for a phone source, since it locks the
  headphones' media controls.

### Removed

* GUI: the battery bar ("last 32 readings") under the battery level.

### Fixed

* GUI: switching between the device page and "My Bose devices" is
  immediate. It used to wait behind the device calls in progress; with
  a device that had switched itself off, each one took up to 48 s.
* GUI: a device that switches itself off or goes out of range shows
  as "not answering" within a minute, instead of its last state, and
  the window stops trying to reach it every minute. The window
  connects again by itself two minutes after the device's Bluetooth
  link is back (45 s when only the control connection closed).
* GUI: after changing a setting, every control stays disabled under
  "Waiting for the device…" until the device answers, as the party
  mode controls already did.

### Breaking changes (library API)

* `MediaKey` gains `PauseOnly`; exhaustive matches need a new arm.

## [0.6.1][] - 2026-11-25

### Fixed

* GUI: no longer installs a `.desktop` file, icons or a
  `hicolor/index.theme` into `~/.local/share` at start (#126). The
  index hid the system's `hicolor` index, so icons of other
  applications stopped resolving. At start the GUI removes that index
  (and the `icon-theme.cache` built from it) when it is byte-for-byte
  the one older versions wrote. Notifications now carry the icon
  themselves and name the application `com.airvzxf.bose-connect-gui`,
  the `.desktop` file and icon name that the packages install.

### Changed

* CLI: reads BlueZ through zbus 6 (#117).
* Build: drops the unused `nix` dependency and the crates' `homepage`
  field, which repeated `repository`, so Rust 1.100's new lints pass.

## [0.6.0][] - 2026-11-05

### Changed

* GUI: joining with this computer as the source no longer always waits
  a minute. The GUI watches the audio link to the speaker every two
  seconds; when it has already been quiet for a minute the join starts
  at once, otherwise the countdown shows the time left and a "Join
  now" button skips it.

### Added

* GUI: party and stereo mode for two SoundLink Color II, in a "Party
  mode" group on the speaker's page: "Join with…" (the other speaker,
  from this computer's and the speaker's paired devices, and the
  music source: this computer or a phone connected to the speaker), a
  Party/Stereo switch and "Separate". With this computer as the
  source it pauses the media players (MPRIS), waits for a minute
  without audio before joining, and restarts the audio stream after a
  mode change while music plays; with a phone as the source it first
  drops this computer's audio profiles so the speaker keeps the
  control connection. The controls stay disabled until the speaker
  answers, and a failed command is shown in the group. A row shows the
  sample rate of the audio link, with a "Use 44.1 kHz" button that
  writes a WirePlumber drop-in and restarts WirePlumber, and a warning
  that the speakers lock up now and then. Tested on two speakers,
  firmware 4.0.1, with both sources.
* `BoseDevice::paired_device` (`get_paired_device`, `PairedDevice`):
  the same `04 05` request as `device_info`, also returning the
  product id of a paired Bose device.

### Fixed

* GUI: a reply that comes late no longer closes the connection; three
  in a row do. A SoundLink Color II sometimes answers after more than
  a second, and in party mode with a phone as the source it accepts no
  new connection, so the GUI lost the speaker until party mode ended.
* GUI: errors are also written to the terminal log.

## [0.5.0][] - 2026-11-05

### Added

* NC 700 Headphones (`0x4024`, RFCOMM channel 8), contributed by
  @ciarancoffey (#109) and verified on firmware 1.8.2: stepped noise
  cancelling `01 05` (`-c off|high|0..10`, the Bose Music app's scale;
  the device counts the other way round), favourites `01 0f`
  (`--nc-favorites`), remember last setting `01 0e` (`--remember-mode`),
  motion auto-off `01 14` (`--motion-auto-off`), the shortcut with
  event byte `05` and a `wake-word` action
  (`ShortcutAction::ToggleWakeWord`), and the existing equalizer, self
  voice, auto-off, voice prompts, volume, prompt language, pairing and
  paired-device commands.
* `--watch <SECONDS>` (`enable_notifications`, `read_notification`):
  subscribe to the device's own notifications (`09 02`) and print them.

* Party and stereo mode for two SoundLink Color II speakers:
  `BoseDevice::join_party`, `leave_party`, `party_mode` and
  `set_party_mode` (`PartyMode`, `has_party_mode`), and the CLI flags
  `--party-join`, `--party-source`, `--party-leave` and `--party-mode`.
  Verified on two speakers, firmware 4.0.1; `docs/protocol.md` records
  the captures and what made it work with the computer as the music
  source (44.1 kHz, a minute of silence before joining, an audio-stream
  restart after every mode change).

* GUI: the device menu (top left) and the "My Bose" page list the Bose
  devices paired with this computer, read from BlueZ (`Modalias`
  vendor `009E`), say which ones BlueZ has connected, and mark the one
  in use; "Manage devices…" is always there. With no Bose device
  paired the window explains how to pair one; with none connected it
  shows the normal layout, empty, with "connect to a device". A new
  "Disconnect" frees the device for other clients. Tested on a QC
  Ultra and a QC35 II.
* GUI in English by default, with Spanish as the alternative, following
  the desktop language. One translation layer (Fluent): a new language
  is one `crates/bose-connect-gui/locales/<language>.ftl` file;
  `CONTRIBUTING.md` explains how to add one.
* `PromptLanguage::from_status_byte` and `LANGUAGE_CODE_MASK` decode a
  prompt-language status byte whatever its flag bits.

### Changed

* Connect and disconnect (`write_paired`) succeed when the device
  acknowledges the address with PROCESSING and sends no RESULT within
  15 s (the NC 700 never sends one); the CLI then checks the connection
  state or the paired list instead of retrying.
* `set_pairing` and `set_auto_off` read the value back when the device
  does not answer the write.
* The prompt-language check compares the language and prompts bits
  only, not bit 6 (the NC 700 drops it when it stores the byte).
* `ShortcutAction` has a new variant; exhaustive matches need an arm.
* GUI: `--real`, `--real-bluetooth` and `--mock` are gone; the app
  always talks to real devices. At startup it connects to the last
  device only while BlueZ has it connected (else to a connected Bose
  device). The simulated device is for tests and screenshots only
  (`BOSE_CONNECT_GUI_SIMULATOR=1`, `disconnected` or `no-devices`),
  uses locally administered addresses and never overwrites the last
  device.
* GUI: switching devices closes the old RFCOMM connection before
  opening the new one and clears the old device's data at once.
* GUI: the prompt language is read-only on the QC Ultra, as in the
  CLI; elsewhere the write keeps the device's other bits of the byte.
* GUI: placeholder controls that did nothing (packet injection, a
  fixed "last response", the scan and "forget" buttons of "My Bose")
  are removed.

### Fixed

* `--paired-devices` failed with an ACK mismatch when only the second
  listed device was connected (`cc = 02`) or none had an audio link
  (`cc = 00`, a QC35 II after its phone was disconnected); the byte has
  one bit per list position. `DevicesConnected::Zero` is new.
* `--pairing on|off` changed the QC35 II's pairing mode but reported an
  ACK mismatch: firmware 4.8.1 answers with the state
  `04 08 06 02 <flag> 01`, not a one-byte echo.
* GUI: a QC Ultra set to Spanish showed its prompt language as
  "English" (verified on firmware 1.6.7: `< 01 03 03 07 a6 …` now
  shows Español, as the CLI's `ES`).
* GUI: a failed connection kept showing the previous device's data.
* GUI: the simulator's battery drain stopped right after start.

## [0.4.0][] - 2026-11-03

### Added

* `bose-connect-gui --real --address AA:BB:CC:DD:EE:FF` talks to the
  device through the library over one persistent RFCOMM connection
  (reopened after a socket error), instead of the simulated device.
  Device calls run off the GTK main thread, one at a time; a real
  device is re-read every 60 s. The last address is remembered.
  Pause is refused on the QC Ultra, as in the CLI. Tested on a QC
  Ultra, a QC35 II and a SoundLink Color II.
* `--audio-state` and a GUI row show how BlueZ sees the device's audio
  link to this computer (`org.bluez.Device1` and
  `org.bluez.MediaTransport1` over D-Bus), with a hint to reconnect
  from this computer when it is connected without a working audio
  stream. On the QC Ultra, a transport outside the device's stream
  endpoints (`dev_XX/fd0` instead of `dev_XX/sepN/fd0`) counts as not
  working: that is what BlueZ leaves after a headphone-started
  connection that plays nothing there. On a QC35 II the same kind of
  transport plays, so other products are not flagged. `--info`
  prints it too. Library: `AudioState`.
* `--pairing` (and the GUI pairing switch) on the SoundLink Color II.
  Entering pairing mode disconnects every audio source.
* Audio modes and "remember my mode" on the QC45 (device id
  `0x4039`): `has_audio_modes` is true for it, so `--audio-mode`,
  `--remember-mode` and the audio mode in `--device-status` work there.
* Per-feature predicates `has_equalizer`, `has_battery_prompt`,
  `has_immersive_audio`, `has_auto_play_pause`, `has_auto_answer` and
  `has_shortcut`, true for the QC Ultra only so far. `--device-status`
  prints each setting only on the devices that have it.
* Equalizer and shortcut on the QC45: `has_equalizer` and
  `has_shortcut` are true for it, so `--equalizer`, `--shortcut` and
  both lines in `--device-status` work there.
* Voice prompts and prompt language on the QC45: `--voice-prompts`
  and `--prompt-language` work there (`has_legacy_settings` is true
  for it).
* Self-voice on the QC45: `has_self_voice` is true for it, so
  `--self-voice` works there.

### Changed

* License metadata now matches the `LICENSE` file: AGPL-3.0-or-later
  in `Cargo.toml` (crates.io), the Debian and AUR recipes, the
  AppStream metainfo and the GUI's About dialog. They said GPL-3.0.
* README: the project is presented as a Rust app and library inspired
  by Denton-L/based-connect rather than as a fork of it; the CLI usage
  block is the current `--help`.
* TODO.md lists open work only.

### Fixed

* `set_audio_mode` accepts a PROCESSING reply without a RESULT (QC45)
  and reads the new mode back with a GET.
* `get_audio_modes` stops at the first slot that answers ERROR `06` or
  `08` instead of failing; the QC45 has four slots, not ten.
* GUI: the page flickered after every device answer, including the
  60 s refresh, because it was rebuilt each time. It is now rebuilt
  only when the device snapshot changed or a setter failed, and keeps
  its scroll position when it is.
* GUI Bluetooth discovery found no devices (object paths were read as
  strings) and would have panicked on `InterfacesAdded` (an
  `a{sa{sv}}` dict passed to `VariantDict`). Bose devices are now
  recognised by BlueZ's `Modalias` vendor id `009E`; none of the
  tested devices lists the Bose Connect UUID.
* `device_info` read the name of a Bose device (another SoundLink
  Color II in the list) with a leading `01` byte: such devices have 3
  bytes between the status and the name, not 2. The status byte's
  high bits no longer turn a connected device into "disconnected".
* GUI mock: every setting change froze the window (each setter took
  a read lock while holding the write lock).
* GUI: the voice-prompts switch and the profiles no longer reset the
  prompt language to English.
* `set_language_keep_voice_prompts` (`--prompt-language`) keeps the
  voice-prompts setting and the other bits of the prompt-language
  byte. It used to turn voice prompts on every time and to clear the
  unknown bit `0x80` of the QC Ultra and the QC45.
* `set_prompt_language` (also behind `--voice-prompts`) no longer
  fails when the write is not answered (QC45): it reads the byte back
  with a GET until it matches.

## [0.3.0][] - 2026-10-27

Based on hardware sessions with a SoundLink Color II (firmware 4.0.1),
a QC35 II (4.8.1) and a QC Ultra (1.6.7) on 2026-10-07/08; the
captures are in `docs/protocol.md` and replayed by the tests.

### Added

* QC Ultra settings, each read and written from a laptop on hardware:
  equalizer (`get_equalizer`, `set_equalizer_band`), immersive audio,
  battery-level prompt at power-on, automatic play/pause, automatic
  call answering, "remember my mode" and the earcup shortcut. CLI:
  `--equalizer`, `--immersive-audio`, `--battery-prompt`,
  `--auto-play-pause`, `--auto-answer`, `--remember-mode`,
  `--shortcut`; `--device-status` prints them.
* Auto-off on the QC Ultra (3-byte layout), including
  `AutoOff::Min1440` (24 hours); `--auto-off` and `--voice-prompts`
  work there.
* RFCOMM channel 1 as a second fallback (8, then 2, then 1): the QC
  Ultra has two control channels and the phone's Bose app holds one.
* `BoseIo::bose_send` and `BoseIo::bose_discard_pending`.

### Fixed

* Unsolicited packets (a second volume reply, active-source changes,
  track metadata, late results) no longer answer the next request on
  the same connection: stale input is dropped before each request and
  packets of other functions are skipped.
* Every reply, the C acknowledgements included, is read from its
  header; ERROR packets are `BoseError::DeviceError` everywhere.
* `connect_device`, `disconnect_device` and `remove_device` wait for
  the final RESULT (up to 15 s) instead of taking the first PROCESSING
  packet, or an ERROR, as success. The SoundLink Color II reply
  `04 01 04 07 0b` is an error ("not a paired source").
* The CLI no longer retries a paired-device operation after a
  `DeviceError`.
* `set_self_voice` no longer sends the stray trailing `38` of the C
  packet, which the device read as the start of the next request
  (verified on a QC Ultra and a QC35 II).
* `send_media_key` waits up to 5 s for the RESULT, which the QC Ultra
  sends 1-3 s after PROCESSING; `get_device_status` no longer fails
  when a setting outside the report comes as an ERROR packet.

### Changed

* `--send-media-key pause` is refused on the QC Ultra: it never
  completes there and locks media control until the phone reconnects.
* `DeviceStatusReport.minutes` is decoded on the QC Ultra.
* The protocol notes moved from `DEVELOPMENT.md` to `docs/protocol.md`,
  organised by command, with the device and firmware of each capture
  and the Rust call that sends it.

### Breaking changes (library API)

* `AutoOff` gains `Min1440`; exhaustive matches need a new arm.
* `BoseIo` gains the required method `bose_discard_pending` (the trait
  is sealed, so only this crate implements it).

## [0.2.0][] - 2026-10-05

### Added

* Bose QuietComfort (QC) Ultra Headphones support (#60): RFCOMM
  channel fallback (8, then 2) with connection retries, audio modes
  (`--audio-mode`, `get_audio_mode`, `get_audio_modes`,
  `set_audio_mode`) and `--self-voice` on that device.
* Volume, media keys, active source and own Bluetooth address (#63):
  `--set-volume`, `--send-media-key`, `--active-device`,
  `--device-bd-addr`, and `set_volume`, `send_media_key`,
  `get_active_device`, `get_device_bd_addr` in the library.
* `BoseError::DeviceError` (FFI code `-13`): the device answered with
  an ERROR packet (#60, #63).
* `libbose_connect.so` is built alongside the rlib (#55).
* `bose-connect-gui`: a GTK4 + libadwaita desktop app with KDE Plasma
  integration (#64). **Still a mockup:** it runs on a simulated device
  and is not yet connected to the library. Not part of the release
  artefacts or crates.io.

### Changed

* Every reply is parsed from its `block, function, operator, length`
  header instead of fixed-size acknowledgements (#60).
* `send_packet` does one write and one read, as the C version did; it
  no longer waits for a receive timeout after the device answered
  (#63).
* Minimum supported Rust version is now 1.85 (the previously declared
  1.75 could not build the dependency tree).

### Fixed

* `--info` on a QC35 II with firmware 4.8.1: the device-status reply
  has extra packets the fixed-size parser rejected (#60).
* An ERROR reply to `set_volume` no longer leaves a byte in the socket
  that desynchronised the next request (#63).

### Breaking changes (library API)

* `DeviceStatusReport` gains `device_id`, and `minutes` is now
  `Option<u16>` (`None` where the auto-off layout is not decoded, for
  example on the QC Ultra; the FFI writes `0xffff`).
* `BoseError` gains the `DeviceError` variant.

### Known issues

* A SoundLink Color II (firmware 4.0.1) switches itself off after its
  9th RFCOMM connection since power-on. Each CLI invocation opens one
  connection. See `DEVELOPMENT.md`.
* The QC Ultra rejects media keys (ERROR `0c`).
* The first byte of the `set_volume` reply is the top of the device's
  volume scale, which each product treats differently; see the table
  in `DEVELOPMENT.md`.

## [0.1.0][] - 2026-09-27

First Rust release: a port of the original C implementation, with the
`bose-connect` library, the `bose-connect-app-linux` CLI and a C FFI
(`bose_connect.h`).

[Unreleased]: https://github.com/airvzxf/audiovek/compare/v0.19.1...HEAD
[0.19.1]: https://github.com/airvzxf/audiovek/compare/v0.19.0...v0.19.1
[0.19.0]: https://github.com/airvzxf/audiovek/compare/v0.18.0...v0.19.0
[0.18.0]: https://github.com/airvzxf/audiovek/compare/v0.17.0...v0.18.0
[0.17.0]: https://github.com/airvzxf/audiovek/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/airvzxf/audiovek/compare/v0.15.2...v0.16.0
[0.15.2]: https://github.com/airvzxf/audiovek/compare/v0.15.1...v0.15.2
[0.15.1]: https://github.com/airvzxf/audiovek/compare/v0.15.0...v0.15.1
[0.15.0]: https://github.com/airvzxf/audiovek/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/airvzxf/audiovek/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/airvzxf/audiovek/compare/v0.12.2...v0.13.0
[0.12.2]: https://github.com/airvzxf/audiovek/compare/v0.12.1...v0.12.2
[0.12.1]: https://github.com/airvzxf/audiovek/compare/v0.12.0...v0.12.1
[0.12.0]: https://github.com/airvzxf/audiovek/compare/v0.11.1...v0.12.0
[0.11.1]: https://github.com/airvzxf/audiovek/compare/v0.11.0...v0.11.1
[0.11.0]: https://github.com/airvzxf/audiovek/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/airvzxf/bose-connect-app-linux/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/airvzxf/bose-connect-app-linux/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/airvzxf/bose-connect-app-linux/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/airvzxf/bose-connect-app-linux/compare/v0.6.1...v0.7.0
[0.6.1]: https://github.com/airvzxf/bose-connect-app-linux/compare/v0.6.0...v0.6.1
[0.6.0]: https://github.com/airvzxf/bose-connect-app-linux/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/airvzxf/bose-connect-app-linux/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/airvzxf/bose-connect-app-linux/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/airvzxf/bose-connect-app-linux/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/airvzxf/bose-connect-app-linux/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/airvzxf/bose-connect-app-linux/releases/tag/v0.1.0
