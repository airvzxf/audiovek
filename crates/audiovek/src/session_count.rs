//! Session count of the SoundLink Color II.
//!
//! A SoundLink Color II (product `400d`, firmware 4.0.1) switches
//! itself off when it runs out of places for connections to its
//! control channel. It has 19 places, and the count only starts again
//! from zero after it has switched itself off that way: its power
//! button does not reset it. See "SoundLink Color II" in
//! `docs/protocol.md`.
//!
//! * Every opening and every closing of a control connection uses a
//!   place for good, so a session (one connection, opened and closed)
//!   uses two, whoever opens it: this library, another program, or the
//!   phone's Bose Connect app.
//! * The phonebook (PBAP) channel, the remote control (AVRCP) channel
//!   and music playing while AVRCP is open each take one place while
//!   they last ([`OpenChannels`]).
//! * The speaker switches itself off at the first opening or closing
//!   that needs a place when none is left.
//!
//! [`sessions_left`] turns the places used into the sessions the
//! speaker can still open and close before the one that switches it
//! off. [`SessionStore`] keeps the places used per speaker in a file
//! that every program on this computer shares, so the command-line
//! tool and the graphical application count together. The count is an
//! upper bound: nothing on this computer sees the sessions a phone
//! opens.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use crate::address::{parse_bdaddr, reverse_ba2str};
use crate::types::BdAddr;

/// Places of a SoundLink Color II for control connections.
pub const PLACES: u32 = 19;

/// Places a session uses: its opening and its closing.
pub const PLACES_PER_SESSION: u32 = 2;

/// The `Modalias` BlueZ reports for a SoundLink Color II (vendor
/// `009e`, product `400d`, version `0401`), read from both test
/// speakers. A program can recognise the speaker from it without
/// opening a connection, which would use two places.
pub const SOUNDLINK_COLOR_II_MODALIAS: &str = "bluetooth:v009Ep400Dd0401";

/// True when `modalias`, as BlueZ reports it in `org.bluez.Device1`,
/// is a SoundLink Color II's. Case is ignored.
pub fn is_soundlink_color_ii(modalias: &str) -> bool {
    modalias.eq_ignore_ascii_case(SOUNDLINK_COLOR_II_MODALIAS)
}

/// The channels of a SoundLink Color II that take a place while they
/// are open, besides the control connections.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OpenChannels {
    /// The phonebook (PBAP) channel the speaker opens to a computer
    /// that offers PBAP, once the hands-free link is up.
    pub phonebook: bool,
    /// The remote control (AVRCP) channel.
    pub remote_control: bool,
    /// Music playing. It takes a place only while the remote control
    /// channel is open.
    pub music: bool,
}

impl OpenChannels {
    /// Places these channels take.
    pub fn places(self) -> u32 {
        u32::from(self.phonebook)
            + u32::from(self.remote_control)
            + u32::from(self.remote_control && self.music)
    }
}

/// Sessions a SoundLink Color II can still open and close after `used`
/// places, with `open` taking their places: the next session after
/// these switches it off. `used` counts the closing of a connection
/// that is still open, as [`SessionStore::reserve_session`] does.
pub fn sessions_left(used: u32, open: OpenChannels) -> u32 {
    PLACES.saturating_sub(used).saturating_sub(open.places()) / PLACES_PER_SESSION
}

/// Name of the count file inside its folder.
const FILE_NAME: &str = "session-count";
/// Name of the lock file inside the same folder.
const LOCK_NAME: &str = "session-count.lock";

/// The places used on each SoundLink Color II, in a text file shared
/// by every program on this computer. A speaker the file does not list
/// has an unknown count: nobody here saw it switch itself off at its
/// limit, so the places it used before are unknown.
///
/// Every change takes an exclusive `flock` on a lock file next to the
/// count file and replaces the count file with a rename, so two
/// programs never lose each other's changes and a reader never sees a
/// half-written file.
#[derive(Debug, Clone)]
pub struct SessionStore {
    path: PathBuf,
}

impl SessionStore {
    /// A store kept at `path`. Its folder is created at the first
    /// change.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The store at [`SessionStore::default_path`], or `None` when
    /// neither `XDG_STATE_HOME` nor `HOME` is set.
    pub fn open_default() -> Option<Self> {
        Self::default_path().map(Self::new)
    }

    /// `$XDG_STATE_HOME/audiovek/session-count`, or
    /// `$HOME/.local/state/audiovek/session-count` when
    /// `XDG_STATE_HOME` is unset or not an absolute path.
    pub fn default_path() -> Option<PathBuf> {
        let state = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .map(|home| home.join(".local/state"))
            })?;
        Some(state.join("audiovek").join(FILE_NAME))
    }

    /// Path of the count file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Places used on the speaker at `address`, or `None` when its
    /// count is unknown.
    pub fn used(&self, address: BdAddr) -> io::Result<Option<u32>> {
        let _lock = self.lock(false)?;
        Ok(self.read()?.get(address))
    }

    /// Replace the count of the speaker at `address` with what
    /// `change` returns for it (`None`: unknown), and return that.
    pub fn update<F>(&self, address: BdAddr, change: F) -> io::Result<Option<u32>>
    where
        F: FnOnce(Option<u32>) -> Option<u32>,
    {
        let _lock = self.lock(true)?;
        let mut counts = self.read()?;
        let new = change(counts.get(address));
        counts.set(address, new);
        self.write(&counts)?;
        Ok(new)
    }

    /// Count a session about to be opened: its opening and its closing,
    /// before the connection exists, so a program that is killed still
    /// leaves them counted. Returns the new count, or `None` when it is
    /// unknown.
    pub fn reserve_session(&self, address: BdAddr) -> io::Result<Option<u32>> {
        self.update(address, |used| {
            used.map(|n| n.saturating_add(PLACES_PER_SESSION))
        })
    }

    /// Give back the places of a session that
    /// [`SessionStore::reserve_session`] counted but that never
    /// reached the speaker (see [`crate::BoseError::reached_device`]).
    pub fn release_session(&self, address: BdAddr) -> io::Result<Option<u32>> {
        self.update(address, |used| {
            used.map(|n| n.saturating_sub(PLACES_PER_SESSION))
        })
    }

    /// Start the count from zero: the speaker has just switched itself
    /// off at its limit.
    pub fn reset(&self, address: BdAddr) -> io::Result<()> {
        self.update(address, |_| Some(0)).map(drop)
    }

    /// Make the count unknown.
    pub fn forget(&self, address: BdAddr) -> io::Result<()> {
        self.update(address, |_| None).map(drop)
    }

    /// Take the lock. A reader (`write` false) creates nothing: with no
    /// lock file nothing was ever written, so there is nothing to wait
    /// for.
    fn lock(&self, write: bool) -> io::Result<Option<File>> {
        let folder = self.folder();
        if write {
            std::fs::create_dir_all(folder)?;
        }
        let file = match OpenOptions::new()
            .read(true)
            .write(write)
            .create(write)
            .truncate(false)
            .open(folder.join(LOCK_NAME))
        {
            Ok(file) => file,
            Err(e) if !write && e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        loop {
            // SAFETY: `flock` on a file descriptor we own; the lock is
            // released when `file` is closed.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0 {
                return Ok(Some(file));
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }

    fn folder(&self) -> &Path {
        self.path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    }

    fn read(&self) -> io::Result<Counts> {
        let mut text = String::new();
        match File::open(&self.path) {
            Ok(mut file) => file.read_to_string(&mut text)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Counts::default()),
            Err(e) => return Err(e),
        };
        Ok(Counts::parse(&text))
    }

    fn write(&self, counts: &Counts) -> io::Result<()> {
        let temporary = self.path.with_extension("tmp");
        let mut file = File::create(&temporary)?;
        file.write_all(counts.render().as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temporary, &self.path)
    }
}

/// The parsed count file: one `AA:BB:CC:DD:EE:FF <places>` line per
/// speaker. Lines that do not parse are dropped, which leaves those
/// speakers unknown.
#[derive(Debug, Default, PartialEq, Eq)]
struct Counts(Vec<(BdAddr, u32)>);

impl Counts {
    fn parse(text: &str) -> Self {
        let mut counts = Self::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut words = line.split_whitespace();
            let (Some(address), Some(used), None) = (words.next(), words.next(), words.next())
            else {
                continue;
            };
            if let (Some(address), Ok(used)) = (parse_bdaddr(address), used.parse()) {
                counts.set(address, Some(used));
            }
        }
        counts
    }

    fn render(&self) -> String {
        let mut text = String::from(
            "# AudioVek: places used on each SoundLink Color II since it last\n\
             # switched itself off at its limit (19 places, two per session).\n",
        );
        for (address, used) in &self.0 {
            let canonical = reverse_ba2str(address);
            let canonical = std::str::from_utf8(&canonical[..17]).unwrap_or_default();
            text.push_str(&format!("{canonical} {used}\n"));
        }
        text
    }

    fn get(&self, address: BdAddr) -> Option<u32> {
        self.0.iter().find(|(a, _)| *a == address).map(|(_, n)| *n)
    }

    fn set(&mut self, address: BdAddr, used: Option<u32>) {
        self.0.retain(|(a, _)| *a != address);
        if let Some(used) = used {
            self.0.push((address, used));
            self.0.sort_by_key(|(a, _)| a.b);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: BdAddr = BdAddr {
        b: [0x04, 0x52, 0xc7, 0xba, 0x68, 0x0d],
    };
    const BLACK: BdAddr = BdAddr {
        b: [0x2c, 0x41, 0xa1, 0x0b, 0x7c, 0x82],
    };

    /// A store in a new folder of the system's temporary folder.
    fn store(name: &str) -> SessionStore {
        let folder = std::env::temp_dir().join(format!(
            "audiovek-session-count-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        SessionStore::new(folder.join("sub").join(FILE_NAME))
    }

    const NOTHING: OpenChannels = OpenChannels {
        phonebook: false,
        remote_control: false,
        music: false,
    };

    /// The sessions a speaker survives from zero with `open`, the way
    /// the speaker counts: it switches off at the first opening or
    /// closing with no place left.
    fn sessions_survived(open: OpenChannels) -> u32 {
        let free = PLACES - open.places();
        let mut used = 0;
        let mut sessions = 0;
        loop {
            // Opening, then closing.
            for _ in 0..PLACES_PER_SESSION {
                if used == free {
                    return sessions;
                }
                used += 1;
            }
            sessions += 1;
        }
    }

    #[test]
    fn the_sessions_left_match_the_recorded_switch_offs() {
        // docs/protocol.md, SoundLink Color II: nothing open, it
        // switches off at the closing of the 10th connection; PBAP and
        // AVRCP open, at the closing of the 9th; with music playing
        // too, at the opening of the 9th.
        let pbap = OpenChannels {
            phonebook: true,
            ..NOTHING
        };
        let avrcp = OpenChannels {
            remote_control: true,
            ..pbap
        };
        let music = OpenChannels {
            music: true,
            ..avrcp
        };
        for (open, safe) in [(NOTHING, 9), (pbap, 9), (avrcp, 8), (music, 8)] {
            assert_eq!(sessions_left(0, open), safe, "{open:?}");
            assert_eq!(sessions_survived(open), safe, "{open:?}");
        }
    }

    #[test]
    fn music_takes_a_place_only_with_the_remote_control_channel() {
        let music = OpenChannels {
            music: true,
            ..NOTHING
        };
        assert_eq!(music.places(), 0);
    }

    #[test]
    fn every_session_uses_one_of_the_sessions_left() {
        for used in (0..=PLACES).step_by(2) {
            assert_eq!(sessions_left(used, NOTHING), (PLACES - used) / 2);
        }
        // An open connection whose closing is counted.
        assert_eq!(sessions_left(17, NOTHING), 1);
        assert_eq!(sessions_left(18, NOTHING), 0);
        assert_eq!(sessions_left(40, NOTHING), 0);
    }

    #[test]
    fn the_soundlink_color_ii_is_recognised_by_its_modalias() {
        assert!(is_soundlink_color_ii("bluetooth:v009Ep400Dd0401"));
        assert!(is_soundlink_color_ii("BLUETOOTH:V009EP400DD0401"));
        // QC35 II.
        assert!(!is_soundlink_color_ii("bluetooth:v009Ep4020d0481"));
    }

    #[test]
    fn a_speaker_starts_unknown_and_stays_so_until_a_reset() {
        let store = store("unknown");
        assert_eq!(store.used(WHITE).unwrap(), None);
        assert_eq!(store.reserve_session(WHITE).unwrap(), None);
        assert_eq!(store.used(WHITE).unwrap(), None);
        store.reset(WHITE).unwrap();
        assert_eq!(store.used(WHITE).unwrap(), Some(0));
    }

    #[test]
    fn sessions_are_reserved_and_released_per_speaker() {
        let store = store("reserve");
        store.reset(WHITE).unwrap();
        store.reset(BLACK).unwrap();
        assert_eq!(store.reserve_session(WHITE).unwrap(), Some(2));
        assert_eq!(store.reserve_session(WHITE).unwrap(), Some(4));
        assert_eq!(store.reserve_session(BLACK).unwrap(), Some(2));
        assert_eq!(store.release_session(WHITE).unwrap(), Some(2));
        assert_eq!(store.used(WHITE).unwrap(), Some(2));
        assert_eq!(store.used(BLACK).unwrap(), Some(2));
        store.forget(WHITE).unwrap();
        assert_eq!(store.used(WHITE).unwrap(), None);
        assert_eq!(store.used(BLACK).unwrap(), Some(2));
    }

    #[test]
    fn the_file_lists_one_speaker_per_line() {
        let store = store("file");
        store.reset(BLACK).unwrap();
        store.update(WHITE, |_| Some(6)).unwrap();
        let text = std::fs::read_to_string(store.path()).unwrap();
        let lines: Vec<_> = text.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(lines, ["04:52:C7:BA:68:0D 6", "2C:41:A1:0B:7C:82 0"]);
    }

    #[test]
    fn lines_that_do_not_parse_leave_their_speaker_unknown() {
        let counts = Counts::parse(
            "# comment\n\
             04:52:C7:BA:68:0D 6\n\
             2C:41:A1:0B:7C:82\n\
             2C:41:A1:0B:7C:82 -1\n\
             2C:41:A1:0B:7C:82 3 4\n\
             not-an-address 2\n",
        );
        assert_eq!(counts.get(WHITE), Some(6));
        assert_eq!(counts.get(BLACK), None);
    }

    #[test]
    fn programs_that_count_at_the_same_time_lose_nothing() {
        let store = store("threads");
        store.reset(WHITE).unwrap();
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let store = store.clone();
                std::thread::spawn(move || {
                    for _ in 0..10 {
                        store.reserve_session(WHITE).unwrap();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(store.used(WHITE).unwrap(), Some(160));
    }

    #[test]
    fn the_default_path_is_under_the_state_folder() {
        let path = SessionStore::default_path();
        if let Some(path) = path {
            assert!(path.ends_with("audiovek/session-count"), "{path:?}");
        }
    }
}
