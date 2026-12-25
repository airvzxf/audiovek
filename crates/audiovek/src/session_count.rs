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
//! * Joining two speakers (party mode) uses places on both, besides the
//!   sessions. Measured on two speakers, with a computer or a phone as the
//!   source and no music playing: every join that finished left 2 places
//!   used on each speaker, and it took 4 on the first one, which was asked
//!   for the join, while it lasted (seen once). In two of the six runs a
//!   speaker had used 1 place more than that, both of them in one run and
//!   only one of them in the other, and in none more than 1; what uses it
//!   is not known.
//!
//! [`sessions_left`] turns the places used into the sessions the
//! speaker can still open and close before the one that switches it
//! off. [`SessionStore`] keeps the places used per speaker in a file
//! that every program on this computer shares, so the command-line
//! tool and the graphical application count together. The count is an
//! upper bound: nothing on this computer sees the sessions a phone
//! opens. [`SessionCounter`] counts the sessions a program opens on one
//! speaker, refuses the one that would switch it off, and resets the
//! count by opening sessions until the speaker switches itself off
//! ([`SessionCounter::reset`]).
//!
//! # Joins
//!
//! [`JoinCounter`] counts the joins a program asks for. Not measured, and
//! so counted on the high side: the 4 places are taken on the joined
//! speaker too while the join lasts, and with music playing.
//!
//! * A join adds [`PLACES_PER_JOIN`] to the count of each speaker before
//!   it is asked for, and marks both as joined in the file: a join
//!   outlives the program that asked for it.
//! * The first join counted on a speaker since its count started adds
//!   [`SPARE_PLACES`] more, once: a count too high only warns too early,
//!   and one too low switches the speaker off. The file remembers it, and
//!   only a new start of the count takes it off.
//! * Both speakers need that many free places, or the join is refused.
//! * Its end gives back all but [`PLACES_KEPT_BY_JOIN`] and removes the
//!   mark: on both speakers when the first one confirms the separation,
//!   and on one speaker when its party mode reads `00`
//!   ([`SessionCounter::read_mode`]).
//! * A join that failed once it was asked for stays counted until then:
//!   the speakers may still finish it. One asked for while the other
//!   speaker was switched off got an error and left 2 places used on the
//!   speaker asked for it (measured once).
//! * A speaker in party mode without the mark was joined by another
//!   program, such as the phone's app: reading its mode counts the join on
//!   it. Nothing tells which speaker it is joined to, so that one's count
//!   misses the join until its own mode is read; the joined speaker did
//!   not answer the computer while the join lasted (2 of 2 tries).

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::address::{parse_bdaddr, reverse_ba2str};
use crate::error::{BoseError, BoseResult};
use crate::types::{BdAddr, PartyMode};

/// Places of a SoundLink Color II for control connections.
pub const PLACES: u32 = 19;

/// Places a session uses: its opening and its closing.
pub const PLACES_PER_SESSION: u32 = 2;

/// Places a join is counted to take on each speaker while it lasts, and
/// the free places each one needs for it, besides the [`SPARE_PLACES`]
/// when they are not counted yet.
pub const PLACES_PER_JOIN: u32 = 4;

/// Of [`PLACES_PER_JOIN`], those that stay used once the join ends.
pub const PLACES_KEPT_BY_JOIN: u32 = 2;

/// Places added to the count of a speaker with the first join counted on
/// it since that count started, once. In the runs measured a speaker had
/// used at most this many more than its sessions and joins account for;
/// what uses them is not known.
pub const SPARE_PLACES: u32 = 1;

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

    /// The channels open in either.
    fn or(self, other: Self) -> Self {
        Self {
            phonebook: self.phonebook || other.phonebook,
            remote_control: self.remote_control || other.remote_control,
            music: self.music || other.music,
        }
    }
}

/// Sessions a SoundLink Color II can still open and close after `used`
/// places, with `open` taking their places: the next session after
/// these switches it off. `used` counts the closing of a connection
/// that is still open, as [`SessionStore::reserve_session`] does.
pub fn sessions_left(used: u32, open: OpenChannels) -> u32 {
    free_places(used, open) / PLACES_PER_SESSION
}

/// Places left after `used`, with `open` taking theirs.
fn free_places(used: u32, open: OpenChannels) -> u32 {
    PLACES.saturating_sub(used).saturating_sub(open.places())
}

/// The count of one speaker, as the file keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeakerCount {
    /// Places used, those of a counted join and the spare ones included.
    pub used: u32,
    /// The mark of a counted join whose end nobody has seen yet.
    pub joined: bool,
    /// The [`SPARE_PLACES`] are counted: a join was, since the count
    /// started.
    pub spare: bool,
}

impl SpeakerCount {
    /// Places a join asked for now adds, with the spare ones when they
    /// are not counted yet. A marked speaker already has a join counted,
    /// and the places it gives back at its end pay for the new one: either
    /// that join has ended, or the new request fails.
    pub fn places_of_a_join(self) -> u32 {
        let join = if self.joined {
            PLACES_KEPT_BY_JOIN
        } else {
            PLACES_PER_JOIN
        };
        join + self.spare_places_to_add()
    }

    /// Free places a join asked for now needs. The mark changes nothing:
    /// the join it stands for may still be on.
    fn free_places_for_a_join(self) -> u32 {
        PLACES_PER_JOIN + self.spare_places_to_add()
    }

    /// The spare places the next join adds.
    fn spare_places_to_add(self) -> u32 {
        if self.spare {
            0
        } else {
            SPARE_PLACES
        }
    }

    /// Count a join, and the spare places with the first one.
    fn start_join(&mut self) {
        self.used = self.used.saturating_add(self.places_of_a_join());
        self.joined = true;
        self.spare = true;
    }

    /// Give back what a join takes only while it lasts; the spare places
    /// stay. Without the mark there is none to end.
    fn end_join(&mut self) {
        if self.joined {
            let back = PLACES_PER_JOIN - PLACES_KEPT_BY_JOIN;
            self.used = self.used.saturating_sub(back);
            self.joined = false;
        }
    }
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
/// Every change takes an exclusive lock on a lock file next to the
/// count file (`flock` on Unix, `LockFileEx` on Windows) and replaces
/// the count file with a rename, so two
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

    /// The store at [`SessionStore::default_path`], or `None` when the
    /// environment names no folder for it.
    pub fn open_default() -> Option<Self> {
        Self::default_path().map(Self::new)
    }

    /// The count file in this computer's folder for application state,
    /// or `None` when the environment names none. Variables that do not
    /// hold an absolute path are ignored.
    ///
    /// * Windows: `%LOCALAPPDATA%\audiovek\session-count`.
    /// * macOS: `$HOME/Library/Application Support/audiovek/session-count`.
    /// * Linux and other systems: `$XDG_STATE_HOME/audiovek/session-count`,
    ///   or `$HOME/.local/state/audiovek/session-count` when
    ///   `XDG_STATE_HOME` is unset.
    pub fn default_path() -> Option<PathBuf> {
        default_path_from(|name| std::env::var_os(name))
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

    /// The count of the speaker at `address`, with the mark of its join and
    /// whether the spare places are counted, or `None` when its count is
    /// unknown.
    pub fn count(&self, address: BdAddr) -> io::Result<Option<SpeakerCount>> {
        let _lock = self.lock(false)?;
        Ok(self.read()?.speaker(address))
    }

    /// Replace the count of the speaker at `address` with what
    /// `change` returns for it (`None`: unknown), and return that. The
    /// mark of a join and the spare places stay, unless the count becomes
    /// unknown.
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

    /// Change the counts of any speakers at once. Writes nothing when
    /// `change` leaves them as they were.
    fn change<T>(&self, change: impl FnOnce(&mut Counts) -> T) -> io::Result<T> {
        let _lock = self.lock(true)?;
        let before = self.read()?;
        let mut counts = before.clone();
        let result = change(&mut counts);
        if counts != before {
            self.write(&counts)?;
        }
        Ok(result)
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

    /// Start the count from zero, without the mark of a join or the spare
    /// places: the speaker has just switched itself off at its limit.
    pub fn reset(&self, address: BdAddr) -> io::Result<()> {
        self.change(|counts| {
            counts.set(address, None);
            counts.set(address, Some(0));
        })
    }

    /// Make the count unknown, and remove the mark of a join and the spare
    /// places.
    pub fn forget(&self, address: BdAddr) -> io::Result<()> {
        self.update(address, |_| None).map(drop)
    }

    /// Check that a change of the count can be saved, with a real write:
    /// it takes the lock and replaces the count file with the same text,
    /// so it changes no count. When they are missing it creates the
    /// folder, the lock file and a count file that lists no speaker. The
    /// error names the path that failed.
    pub fn check_writable(&self) -> io::Result<()> {
        fn at(path: &Path, e: io::Error) -> io::Error {
            io::Error::new(e.kind(), format!("{}: {e}", path.display()))
        }
        let _lock = self.lock(true).map_err(|e| {
            let folder = self.folder();
            if folder.is_dir() {
                at(&folder.join(LOCK_NAME), e)
            } else {
                at(folder, e)
            }
        })?;
        let text = self
            .read_text()
            .map_err(|e| at(&self.path, e))?
            // Writing nothing would work on a full disk.
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| Counts::default().render());
        let temporary = self.temporary();
        let was_there = temporary.symlink_metadata().is_ok();
        self.write_text(&text).map_err(|(path, e)| {
            // A write that fails halfway, as on a full disk, leaves it.
            if !was_there {
                let _ = std::fs::remove_file(&temporary);
            }
            at(&path, e)
        })
    }

    /// Take the lock. A reader (`write` false) creates nothing: with no
    /// lock file nothing was ever written, so there is nothing to wait
    /// for.
    fn lock(&self, write: bool) -> io::Result<Option<FileLock>> {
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
        lock_exclusive(&file)?;
        Ok(Some(FileLock(file)))
    }

    fn folder(&self) -> &Path {
        self.path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    }

    /// The file a change is written to before it replaces the count file.
    fn temporary(&self) -> PathBuf {
        self.path.with_extension("tmp")
    }

    fn read(&self) -> io::Result<Counts> {
        Ok(Counts::parse(&self.read_text()?.unwrap_or_default()))
    }

    /// The text of the count file, or `None` when there is no file.
    fn read_text(&self) -> io::Result<Option<String>> {
        let mut text = String::new();
        match File::open(&self.path) {
            Ok(mut file) => file.read_to_string(&mut text)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        Ok(Some(text))
    }

    fn write(&self, counts: &Counts) -> io::Result<()> {
        self.write_text(&counts.render()).map_err(|(_, e)| e)
    }

    /// Replace the count file with `text`. An error comes with the path
    /// that failed: the temporary file, or the count file when it cannot
    /// be replaced.
    fn write_text(&self, text: &str) -> Result<(), (PathBuf, io::Error)> {
        let temporary = self.temporary();
        // It closes the file before the rename, which Windows can refuse
        // on an open file.
        let fill = || {
            let mut file = File::create(&temporary)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()
        };
        fill().map_err(|e| (temporary.clone(), e))?;
        std::fs::rename(&temporary, &self.path).map_err(|e| (self.path.clone(), e))
    }
}

/// [`SessionStore::default_path`], with the environment variables read
/// through `var`.
fn default_path_from(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let absolute = |name| var(name).map(PathBuf::from).filter(|p| p.is_absolute());
    #[cfg(windows)]
    let state = absolute("LOCALAPPDATA")?;
    #[cfg(target_os = "macos")]
    let state = absolute("HOME")?.join("Library/Application Support");
    #[cfg(not(any(windows, target_os = "macos")))]
    let state = absolute("XDG_STATE_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/state")))?;
    Some(state.join("audiovek").join(FILE_NAME))
}

/// The exclusive lock of an open file, released when this is dropped.
struct FileLock(
    // Read only on Windows; elsewhere it only keeps the file open.
    #[cfg_attr(not(windows), allow(dead_code))] File,
);

/// Windows releases the lock of a closed file only when it gets to it,
/// so the lock is released before the file is closed.
#[cfg(windows)]
impl Drop for FileLock {
    fn drop(&mut self) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::UnlockFileEx;
        use windows_sys::Win32::System::IO::OVERLAPPED;
        let mut overlapped = OVERLAPPED::default();
        // SAFETY: the range `lock_exclusive` locked, on the handle it
        // locked, which is still open. If it fails, closing the file
        // releases the lock.
        unsafe {
            UnlockFileEx(
                self.0.as_raw_handle(),
                0,
                u32::MAX,
                u32::MAX,
                &mut overlapped,
            );
        }
    }
}

/// Wait until this process holds the exclusive lock of `file`. The
/// lock lasts until `file` is closed.
#[cfg(unix)]
fn lock_exclusive(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    loop {
        // SAFETY: `flock` on a file descriptor we own.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Wait until this process holds the exclusive lock of `file`. The
/// lock lasts until `file` is closed.
#[cfg(windows)]
fn lock_exclusive(file: &File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{LockFileEx, LOCKFILE_EXCLUSIVE_LOCK};
    use windows_sys::Win32::System::IO::OVERLAPPED;
    // Offset 0, no event.
    let mut overlapped = OVERLAPPED::default();
    // SAFETY: `LockFileEx` on a handle we own, which was not opened for
    // overlapped I/O, so the call returns only once it holds the lock
    // (or fails) and `overlapped` outlives it. The range is the whole
    // file, whatever its length.
    let locked = unsafe {
        LockFileEx(
            file.as_raw_handle(),
            LOCKFILE_EXCLUSIVE_LOCK,
            0,
            u32::MAX,
            u32::MAX,
            &mut overlapped,
        )
    };
    if locked == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Other systems have no lock here, so the count cannot be shared.
#[cfg(not(any(unix, windows)))]
fn lock_exclusive(_file: &File) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "locking the session count file is not supported on this platform",
    ))
}

/// The parsed count file: one `AA:BB:CC:DD:EE:FF <places>` line per
/// speaker, a `joined AA:BB:CC:DD:EE:FF` line for each one marked as
/// joined, and a `spare AA:BB:CC:DD:EE:FF` line for each one whose count
/// has the spare places. Lines that do not parse are dropped, which leaves
/// those speakers unknown, or without the mark.
///
/// The marks have lines of their own because versions without them drop a
/// count line with a third word. They drop the mark lines instead, which
/// can only make the count too high: reading the party mode of a speaker
/// that is still joined counts its join again, and the next join counted
/// adds the spare places again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Counts(Vec<(BdAddr, SpeakerCount)>);

/// First word of the line that marks a speaker as joined.
const JOINED: &str = "joined";
/// First word of the line that says a count has the spare places.
const SPARE: &str = "spare";

impl Counts {
    fn parse(text: &str) -> Self {
        let mut counts = Self::default();
        let mut marks = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut words = line.split_whitespace();
            let (Some(first), Some(second), None) = (words.next(), words.next(), words.next())
            else {
                continue;
            };
            if first == JOINED || first == SPARE {
                marks.extend(parse_bdaddr(second).map(|address| (first, address)));
            } else if let (Some(address), Ok(used)) = (parse_bdaddr(first), second.parse()) {
                counts.set(address, Some(used));
            }
        }
        for (mark, address) in marks {
            if let Some(count) = counts.speaker_mut(address) {
                if mark == JOINED {
                    count.joined = true;
                } else {
                    count.spare = true;
                }
            }
        }
        counts
    }

    fn render(&self) -> String {
        let mut text = String::from(
            "# AudioVek: places used on each SoundLink Color II since it last\n\
             # switched itself off at its limit (19 places, two per session).\n\
             # joined: 2 of them come back when its join (party mode) ends.\n\
             # spare: 1 of them was added with its first join, to be safe.\n",
        );
        for (address, count) in &self.0 {
            let canonical = reverse_ba2str(address);
            let canonical = std::str::from_utf8(&canonical[..17]).unwrap_or_default();
            text.push_str(&format!("{canonical} {}\n", count.used));
            if count.joined {
                text.push_str(&format!("{JOINED} {canonical}\n"));
            }
            if count.spare {
                text.push_str(&format!("{SPARE} {canonical}\n"));
            }
        }
        text
    }

    fn get(&self, address: BdAddr) -> Option<u32> {
        self.speaker(address).map(|count| count.used)
    }

    /// Set the places used, keeping the marks; `None` drops the speaker.
    fn set(&mut self, address: BdAddr, used: Option<u32>) {
        match (used, self.speaker_mut(address)) {
            (Some(used), Some(count)) => count.used = used,
            (Some(used), None) => {
                let count = SpeakerCount {
                    used,
                    joined: false,
                    spare: false,
                };
                self.0.push((address, count));
                self.0.sort_by_key(|(a, _)| a.b);
            }
            (None, _) => self.0.retain(|(a, _)| *a != address),
        }
    }

    fn speaker(&self, address: BdAddr) -> Option<SpeakerCount> {
        self.0.iter().find(|(a, _)| *a == address).map(|(_, c)| *c)
    }

    fn speaker_mut(&mut self, address: BdAddr) -> Option<&mut SpeakerCount> {
        self.0
            .iter_mut()
            .find(|(a, _)| *a == address)
            .map(|(_, c)| c)
    }
}

/// Sessions after which [`SessionCounter::reset`] gives up: more than
/// the 10th, the latest one seen to switch a speaker off. It opens one
/// more to tell whether the last of them did.
pub const RESET_MAX_SESSIONS: u32 = 12;
/// Pause between two sessions of a reset.
pub const RESET_PAUSE: Duration = Duration::from_secs(2);
/// Pause before a reset tries again an opening that did not reach the
/// speaker. Without audio profiles about half of the openings fail that
/// way.
pub const RESET_RETRY: Duration = Duration::from_secs(3);
/// How long the speaker stays unreachable after its last session before
/// a reset takes it as switched off. One that is on answers a new
/// connection within 30 s of a disconnect.
pub const RESET_GONE_AFTER: Duration = Duration::from_secs(90);
/// How long a reset keeps trying while BlueZ still reports the speaker
/// connected but no opening reaches it, as when another program holds
/// its controls.
pub const RESET_GIVE_UP_AFTER: Duration = Duration::from_secs(270);

/// The count of one SoundLink Color II: where it is kept, the speaker's
/// address and the channels that take places now. Without a store the
/// count is unknown and nothing is counted.
#[derive(Debug, Clone)]
pub struct SessionCounter {
    store: Option<SessionStore>,
    address: BdAddr,
    open: OpenChannels,
}

/// Why [`SessionCounter::open`] opened no session.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    /// The count says the session would switch the speaker off.
    #[error(
        "this SoundLink Color II has no sessions left: the next one switches it off, and it then \
         has to be put on charge to power on again"
    )]
    NoSessionsLeft,
    /// The opening failed.
    #[error(transparent)]
    Device(#[from] BoseError),
}

impl SessionCounter {
    /// The count of the speaker at `address` in `store`, with `open`
    /// taking places.
    pub fn new(store: Option<SessionStore>, address: BdAddr, open: OpenChannels) -> Self {
        Self {
            store,
            address,
            open,
        }
    }

    /// The speaker's address.
    pub fn address(&self) -> BdAddr {
        self.address
    }

    /// The channels that take places.
    pub fn open_channels(&self) -> OpenChannels {
        self.open
    }

    /// Where the count is kept.
    pub fn store(&self) -> Option<&SessionStore> {
        self.store.as_ref()
    }

    /// Places used, or `None` when the count is unknown.
    pub fn used(&self) -> io::Result<Option<u32>> {
        match &self.store {
            Some(store) => store.used(self.address),
            None => Ok(None),
        }
    }

    /// Places used, the mark of a join and whether the spare places are
    /// counted, or `None` when the count is unknown.
    pub fn count(&self) -> io::Result<Option<SpeakerCount>> {
        match &self.store {
            Some(store) => store.count(self.address),
            None => Ok(None),
        }
    }

    /// Sessions left, or `None` when the count is unknown.
    pub fn left(&self) -> io::Result<Option<u32>> {
        Ok(self.used()?.map(|used| sessions_left(used, self.open)))
    }

    /// Count a session about to be opened, both its places, unless
    /// `refuse_last` and the count says the session switches the
    /// speaker off: then count nothing and return false. The check and
    /// the count are one change of the file, so two programs cannot
    /// both take the last session.
    pub fn admit(&self, refuse_last: bool) -> io::Result<bool> {
        let Some(store) = &self.store else {
            return Ok(true);
        };
        let mut admitted = true;
        store.update(self.address, |used| match used {
            Some(n) if refuse_last && sessions_left(n, self.open) == 0 => {
                admitted = false;
                Some(n)
            }
            used => used.map(|n| n.saturating_add(PLACES_PER_SESSION)),
        })?;
        Ok(admitted)
    }

    /// Give back the places of a session that [`SessionCounter::admit`]
    /// counted but that never reached the speaker.
    pub fn release(&self) -> io::Result<()> {
        match &self.store {
            Some(store) => store.release_session(self.address).map(drop),
            None => Ok(()),
        }
    }

    /// Open a session with `connect` and count it: both places are
    /// counted before the connection exists, so a program that is
    /// killed still leaves them counted, and given back when it never
    /// reached the speaker. With `refuse_last`, refuses the session the
    /// count says switches the speaker off. An error of the count file
    /// goes to `warn`, and the session opens anyway.
    pub fn open<T>(
        &self,
        refuse_last: bool,
        connect: impl FnOnce() -> BoseResult<T>,
        mut warn: impl FnMut(&io::Error),
    ) -> Result<T, OpenError> {
        match self.admit(refuse_last) {
            Ok(true) => {}
            Ok(false) => return Err(OpenError::NoSessionsLeft),
            Err(e) => warn(&e),
        }
        let result = connect();
        if let Err(e) = &result {
            if !e.reached_device() {
                if let Err(e) = self.release() {
                    warn(&e);
                }
            }
        }
        Ok(result?)
    }

    /// Read the speaker's party mode with `read`, and correct its count
    /// with the answer:
    ///
    /// * [`PartyMode::Off`] ends the join of a marked speaker, unless its
    ///   count changed since before `read`: another program may have
    ///   counted a new join meanwhile.
    /// * Any other mode counts a join on a speaker without the mark. On a
    ///   marked one it changes nothing.
    ///
    /// Give `after_join` for a read that follows a join in the same
    /// command or action: [`PartyMode::Off`] then changes nothing, because
    /// the speakers may still finish that join. An error of the count file
    /// goes to `warn`.
    pub fn read_mode(
        &self,
        after_join: bool,
        read: impl FnOnce() -> BoseResult<PartyMode>,
        mut warn: impl FnMut(&io::Error),
    ) -> BoseResult<PartyMode> {
        let before = self.count().unwrap_or_else(|e| {
            warn(&e);
            None
        });
        let mode = read()?;
        if let (Some(store), Some(before)) = (&self.store, before) {
            let off = mode == PartyMode::Off;
            if off == before.joined && !(off && after_join) {
                let settled = store.change(|counts| match counts.speaker_mut(self.address) {
                    Some(now) if off && *now == before => now.end_join(),
                    Some(now) if !off && !now.joined => now.start_join(),
                    _ => {}
                });
                if let Err(e) = settled {
                    warn(&e);
                }
            }
        }
        Ok(mode)
    }

    /// Open sessions until the speaker switches itself off, then start
    /// its count from zero. [`ResetEnd::saved`] tells whether that could
    /// be saved.
    ///
    /// The speaker has switched itself off when no opening reaches it
    /// for [`RESET_GONE_AFTER`] after its last session and BlueZ no
    /// longer reports it connected; that last session was the one that
    /// did it, at its opening or at its closing. A session whose
    /// handshake got no reply still counts, and is only the last one if
    /// nothing reaches the speaker after it. Every session is counted
    /// as it runs, so a reset cut short leaves the count right.
    ///
    /// `just_closed` says that the program has just closed a session of
    /// its own, counted when it opened: that closing may be the one
    /// that switched the speaker off. It is session 1 of the reset, and
    /// the count before it is what [`ResetEnd::predicted`] compares.
    pub fn reset(
        &self,
        host: &mut impl ResetHost,
        just_closed: bool,
    ) -> Result<ResetEnd, ResetError> {
        let mut reached = u32::from(just_closed);
        let predicted = match self.used() {
            Ok(used) => used.map(|used| {
                sessions_left(used.saturating_sub(PLACES_PER_SESSION * reached), self.open)
            }),
            Err(e) => {
                host.report(ResetEvent::Store(&e));
                None
            }
        };
        let mut last_seen = host.now();
        if just_closed && !host.wait(RESET_PAUSE) {
            return Err(ResetError::Cancelled);
        }
        loop {
            if let Err(e) = self.admit(false) {
                host.report(ResetEvent::Store(&e));
            }
            match host.session() {
                Ok(()) => {
                    reached += 1;
                    host.report(ResetEvent::Session {
                        number: reached,
                        no_reply: None,
                    });
                }
                Err(e) if e.reached_device() => {
                    reached += 1;
                    host.report(ResetEvent::Session {
                        number: reached,
                        no_reply: Some(&e),
                    });
                }
                Err(e) => {
                    if let Err(e) = self.release() {
                        host.report(ResetEvent::Store(&e));
                    }
                    if !is_unanswered(&e) {
                        return Err(ResetError::Open(e));
                    }
                    let unanswered = host.now().saturating_duration_since(last_seen);
                    let mut still_connected = false;
                    if unanswered >= RESET_GONE_AFTER {
                        if !host.is_connected().map_err(ResetError::BlueZ)? {
                            if reached == 0 {
                                return Err(ResetError::NotAnswering(e));
                            }
                            return Ok(self.finish(host, reached - 1, predicted));
                        }
                        if unanswered >= RESET_GIVE_UP_AFTER {
                            return Err(ResetError::StillConnected);
                        }
                        still_connected = true;
                    }
                    host.report(ResetEvent::Unanswered {
                        error: &e,
                        still_connected,
                    });
                    if !host.wait(RESET_RETRY) {
                        return Err(ResetError::Cancelled);
                    }
                    continue;
                }
            }
            if reached > RESET_MAX_SESSIONS {
                return Err(ResetError::DidNotSwitchOff);
            }
            last_seen = host.now();
            if !host.wait(RESET_PAUSE) {
                return Err(ResetError::Cancelled);
            }
        }
    }

    /// The speaker switched itself off with `left` sessions left before
    /// the one that did it: start its count from zero, and tell in the end
    /// whether that was saved. It is an end also when it was not: the
    /// speaker is off.
    fn finish(&self, host: &mut impl ResetHost, left: u32, predicted: Option<u32>) -> ResetEnd {
        let saved = match self.store.as_ref().map(|store| store.reset(self.address)) {
            Some(Ok(())) => true,
            Some(Err(e)) => {
                host.report(ResetEvent::Store(&e));
                false
            }
            None => false,
        };
        ResetEnd {
            left,
            predicted,
            saved,
        }
    }
}

/// The counts of the two speakers of a join. One that is not a SoundLink
/// Color II has no counter and is left out; one with an unknown count is
/// neither counted nor a reason to refuse the join.
#[derive(Debug, Clone)]
pub struct JoinCounter {
    store: Option<SessionStore>,
    /// The speaker asked for the join.
    first: Option<Speaker>,
    /// The speaker joined to it.
    second: Option<Speaker>,
}

/// A speaker of a [`JoinCounter`].
#[derive(Debug, Clone, Copy)]
struct Speaker {
    address: BdAddr,
    open: OpenChannels,
}

/// What still happens before a join is asked for, for
/// [`JoinCounter::lacking`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeforeJoin {
    /// Nothing.
    Nothing,
    /// A session opens on the first speaker, to ask it for the join.
    Session,
    /// The speakers trade places: they are separated, this computer's
    /// link moves from the first one to the second one, and a session
    /// opens there to join the first one to it. The channels open on the
    /// first one now are taken as open on the second one then, except the
    /// music, which has to stop before a join.
    Swap,
}

/// Why [`JoinCounter::join`] or [`JoinCounter::separate_to_swap`] failed.
#[derive(Debug, thiserror::Error)]
pub enum JoinError {
    /// The count says that these speakers lack the free places for the
    /// join and, when one still has to open, for the control connection
    /// that asks for it. Nothing was sent or counted.
    #[error(
        "by the session count, there are not enough free places on {} for the join besides those \
         of the control connection; start that count from zero first",
        addresses(.0)
    )]
    NoPlaces(Vec<BdAddr>),
    /// The request failed.
    #[error(transparent)]
    Device(#[from] BoseError),
}

/// A speaker [`JoinCounter::admit`] counted a join on.
struct Admitted {
    address: BdAddr,
    /// Its count before the join was added.
    before: SpeakerCount,
    /// Its count with the join.
    after: SpeakerCount,
}

/// `AA:BB:CC:DD:EE:FF and AA:BB:CC:DD:EE:FF`.
fn addresses(speakers: &[BdAddr]) -> String {
    let text: Vec<_> = speakers
        .iter()
        .map(|address| String::from_utf8_lossy(&reverse_ba2str(address)[..17]).into_owned())
        .collect();
    text.join(" and ")
}

impl JoinCounter {
    /// The counts of the speaker asked for the join, `first`, and of the
    /// one joined to it, both kept in the same store. `None` for a speaker
    /// that is not a SoundLink Color II.
    pub fn new(first: Option<&SessionCounter>, second: Option<&SessionCounter>) -> Self {
        let speaker = |counter: &SessionCounter| Speaker {
            address: counter.address,
            open: counter.open,
        };
        let store = first.into_iter().chain(second).find_map(|c| c.store());
        let first = first.map(speaker);
        Self {
            store: store.cloned(),
            first,
            // A speaker joined to itself is one speaker.
            second: second
                .map(speaker)
                .filter(|s| first.is_none_or(|f| f.address != s.address)),
        }
    }

    fn speakers(&self) -> impl Iterator<Item = Speaker> {
        self.first.into_iter().chain(self.second)
    }

    /// The speakers whose count says that, after `before`, they will not
    /// have the free places the join needs: the join would be refused. The
    /// count of a marked speaker is taken as it is, because its join may
    /// still be on; only [`BeforeJoin::Swap`] ends it first.
    pub fn lacking(&self, before: BeforeJoin) -> io::Result<Vec<BdAddr>> {
        let Some(store) = &self.store else {
            return Ok(Vec::new());
        };
        let _lock = store.lock(false)?;
        Ok(self.lacking_in(&store.read()?, before))
    }

    fn lacking_in(&self, counts: &Counts, before: BeforeJoin) -> Vec<BdAddr> {
        let lacks = |speaker: Speaker, session: bool| {
            let mut count = counts.speaker(speaker.address)?;
            if before == BeforeJoin::Swap {
                count.end_join();
            }
            if session {
                count.used = count.used.saturating_add(PLACES_PER_SESSION);
            }
            let free = free_places(count.used, speaker.open);
            (free < count.free_places_for_a_join()).then_some(speaker.address)
        };
        let first = self.first;
        let mut second = self.second;
        if let (BeforeJoin::Swap, Some(first), Some(second)) = (before, first, &mut second) {
            second.open = second.open.or(OpenChannels {
                music: false,
                ..first.open
            });
        }
        first
            .and_then(|s| lacks(s, before == BeforeJoin::Session))
            .into_iter()
            .chain(second.and_then(|s| lacks(s, before == BeforeJoin::Swap)))
            .collect()
    }

    /// Ask for the join with `request` and count it on both speakers: in
    /// one change of the file, before the request is sent. With `refuse`,
    /// a speaker without the free places it needs refuses the join
    /// ([`JoinError::NoPlaces`]).
    ///
    /// `request` sets its argument right before it sends the join, as
    /// [`crate::BoseDevice::join_party_tracked`] does. An error before that
    /// takes the join off the count of each speaker, unless another program
    /// changed that count meanwhile; any other error leaves it counted,
    /// because the speakers may still finish it. An error of the count file
    /// goes to `warn`, and the join is asked for anyway.
    pub fn join(
        &self,
        refuse: bool,
        request: impl FnOnce(&mut bool) -> BoseResult<()>,
        mut warn: impl FnMut(&io::Error),
    ) -> Result<(), JoinError> {
        let admitted = match self.admit(refuse) {
            Ok(admitted) => admitted.map_err(JoinError::NoPlaces)?,
            Err(e) => {
                warn(&e);
                Vec::new()
            }
        };
        let mut sent = false;
        let result = request(&mut sent);
        if result.is_err() && !sent {
            if let Err(e) = self.undo(&admitted) {
                warn(&e);
            }
        }
        Ok(result?)
    }

    /// Count a join on both speakers; or, with `refuse`, on neither when one
    /// lacks the places, and return those that do as the error.
    fn admit(&self, refuse: bool) -> io::Result<Result<Vec<Admitted>, Vec<BdAddr>>> {
        let Some(store) = &self.store else {
            return Ok(Ok(Vec::new()));
        };
        store.change(|counts| {
            let lacking = self.lacking_in(counts, BeforeJoin::Nothing);
            if refuse && !lacking.is_empty() {
                return Err(lacking);
            }
            let add = |Speaker { address, .. }| {
                let count = counts.speaker_mut(address)?;
                let before = *count;
                count.start_join();
                Some(Admitted {
                    address,
                    before,
                    after: *count,
                })
            };
            Ok(self.speakers().filter_map(add).collect())
        })
    }

    /// Put back the count and the marks of each speaker as they were before
    /// [`JoinCounter::admit`]. A speaker whose count or marks changed since
    /// then stays as it is: another program counted something meanwhile,
    /// and too many places are better than too few.
    fn undo(&self, admitted: &[Admitted]) -> io::Result<()> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        store.change(|counts| {
            for speaker in admitted {
                if let Some(count) = counts.speaker_mut(speaker.address) {
                    if *count == speaker.after {
                        *count = speaker.before;
                    }
                }
            }
        })
    }

    /// Separate the speakers with `request`, which returns whether the
    /// first one confirmed it, as
    /// [`crate::BoseDevice::leave_party_confirmed`] does. That ends the
    /// join in the count of each marked speaker, unless its count changed
    /// since before the request: another program may have counted a new
    /// join meanwhile. A separation that is not confirmed changes nothing.
    /// An error of the count file goes to `warn`.
    pub fn separate(
        &self,
        request: impl FnOnce() -> BoseResult<bool>,
        mut warn: impl FnMut(&io::Error),
    ) -> BoseResult<bool> {
        let before = self.marked().unwrap_or_else(|e| {
            warn(&e);
            Vec::new()
        });
        let confirmed = request()?;
        if let (true, false, Some(store)) = (confirmed, before.is_empty(), &self.store) {
            let settled = store.change(|counts| {
                for (address, before) in before {
                    if let Some(now) = counts.speaker_mut(address).filter(|now| **now == before) {
                        now.end_join();
                    }
                }
            });
            if let Err(e) = settled {
                warn(&e);
            }
        }
        Ok(confirmed)
    }

    /// The counts of the speakers marked as joined.
    fn marked(&self) -> io::Result<Vec<(BdAddr, SpeakerCount)>> {
        let Some(store) = &self.store else {
            return Ok(Vec::new());
        };
        let _lock = store.lock(false)?;
        let counts = store.read()?;
        Ok(self
            .speakers()
            .filter_map(|s| Some((s.address, counts.speaker(s.address)?)))
            .filter(|(_, count)| count.joined)
            .collect())
    }

    /// [`JoinCounter::separate`] for a swap ([`BeforeJoin::Swap`]): refuses
    /// it, before the request, when a speaker will lack the places of the
    /// join that follows, which would leave the two of them separated.
    pub fn separate_to_swap(
        &self,
        request: impl FnOnce() -> BoseResult<bool>,
        mut warn: impl FnMut(&io::Error),
    ) -> Result<bool, JoinError> {
        match self.lacking(BeforeJoin::Swap) {
            Ok(lacking) if !lacking.is_empty() => return Err(JoinError::NoPlaces(lacking)),
            Ok(_) => {}
            Err(e) => warn(&e),
        }
        Ok(self.separate(request, warn)?)
    }
}

/// What [`SessionCounter::reset`] needs from the program that runs it.
pub trait ResetHost {
    /// Open a control connection to the speaker and close it again.
    fn session(&mut self) -> BoseResult<()>;
    /// True while BlueZ reports the speaker connected to this computer.
    fn is_connected(&mut self) -> io::Result<bool>;
    /// Wait for `pause`. Returning false stops the reset.
    fn wait(&mut self, pause: Duration) -> bool;
    /// Hear how the reset goes.
    fn report(&mut self, event: ResetEvent<'_>);
    /// The time now. Tests replace it.
    fn now(&mut self) -> Instant {
        Instant::now()
    }
}

/// How a reset goes, for [`ResetHost::report`].
#[derive(Debug)]
#[non_exhaustive]
pub enum ResetEvent<'a> {
    /// Session `number` reached the speaker. `no_reply` holds the error
    /// when its handshake got no reply; it still counts.
    Session {
        /// The sessions that reached the speaker so far.
        number: u32,
        /// Why the session got no reply, if it did not.
        no_reply: Option<&'a BoseError>,
    },
    /// An opening did not reach the speaker; the reset tries again
    /// after [`RESET_RETRY`].
    Unanswered {
        /// Why it did not.
        error: &'a BoseError,
        /// Nothing has reached the speaker for [`RESET_GONE_AFTER`], yet
        /// BlueZ still reports it connected.
        still_connected: bool,
    },
    /// The count file could not be read or written.
    Store(&'a io::Error),
}

/// How a reset ended: the speaker switched itself off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResetEnd {
    /// The sessions the speaker had left before the one that switched
    /// it off.
    pub left: u32,
    /// What the count said it had left, when it was known.
    pub predicted: Option<u32>,
    /// Whether its count was saved as zero; false when the save failed,
    /// which [`ResetEvent::Store`] has reported, or without a store.
    pub saved: bool,
}

/// Why a reset stopped before the speaker switched itself off. Its count
/// is right anyway: every session was counted as it ran.
#[derive(Debug, thiserror::Error)]
pub enum ResetError {
    /// No opening ever reached the speaker.
    #[error("the speaker does not answer ({0}): is it on and in range?")]
    NotAnswering(BoseError),
    /// Nothing reached the speaker for [`RESET_GIVE_UP_AFTER`], yet BlueZ
    /// still reports it connected.
    #[error(
        "no session has reached the speaker for {} s, yet BlueZ still reports it connected: is \
         another program using its controls? Its count was not reset.",
        RESET_GIVE_UP_AFTER.as_secs()
    )]
    StillConnected,
    /// It was still on after [`RESET_MAX_SESSIONS`] sessions.
    #[error("the speaker did not switch itself off after {RESET_MAX_SESSIONS} sessions")]
    DidNotSwitchOff,
    /// BlueZ could not tell whether the speaker is still connected.
    #[error("cannot ask BlueZ whether the speaker is still connected: {0}")]
    BlueZ(io::Error),
    /// An opening failed for another reason than an unanswered speaker,
    /// such as a Bluetooth adapter that is switched off.
    #[error("cannot open a session: {0}")]
    Open(BoseError),
    /// [`ResetHost::wait`] stopped it.
    #[error("the reset was stopped; the sessions it opened are counted")]
    Cancelled,
}

/// True when an opening failed because the speaker did not answer, or
/// because its link was being set up or torn down: what a speaker that
/// is off, or not answering for a moment, makes `connect()` return.
fn is_unanswered(error: &BoseError) -> bool {
    use crate::connection::ConnectFailure::{self, *};
    // Every variant is named, so a new one needs a decision here.
    match ConnectFailure::of(error) {
        Some(Unreachable | Refused | Busy | Transient | Reset | Aborted) => true,
        Some(AdapterOff) | None => false,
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
    fn checking_that_the_count_can_be_saved_changes_no_count() {
        let store = store("check");
        // With nothing there yet, it creates a file without speakers.
        store.check_writable().unwrap();
        let text = std::fs::read_to_string(store.path()).unwrap();
        assert_eq!(text, Counts::default().render());
        assert_eq!(store.used(WHITE).unwrap(), None);

        // Lines that do not parse stay too.
        let text = "# a note\r\n2C:41:A1:0B:7C:82 4\n04:52:C7:BA:68:0D 6 later\n\n";
        std::fs::write(store.path(), text).unwrap();
        store.check_writable().unwrap();
        assert_eq!(std::fs::read_to_string(store.path()).unwrap(), text);
        assert_eq!(store.used(BLACK).unwrap(), Some(4));
        assert!(!store.temporary().exists());

        // An empty file gets the text of one without speakers: writing
        // nothing would not tell whether there is room.
        std::fs::write(store.path(), "").unwrap();
        store.check_writable().unwrap();
        let text = std::fs::read_to_string(store.path()).unwrap();
        assert_eq!(text, Counts::default().render());
    }

    #[test]
    fn a_count_that_cannot_be_saved_names_the_path_that_failed() {
        // A file where the folder should be.
        let blocked = store("check-folder");
        let folder = blocked.folder();
        std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
        std::fs::write(folder, "").unwrap();
        let error = blocked.check_writable().unwrap_err().to_string();
        assert!(
            error.starts_with(&format!("{}: ", folder.display())),
            "{error}"
        );

        // A folder where each of the files should be.
        for name in [LOCK_NAME, FILE_NAME, "session-count.tmp"] {
            let store = store(&format!("check-{name}"));
            let blocked = store.folder().join(name);
            std::fs::create_dir_all(&blocked).unwrap();
            let error = store.check_writable().unwrap_err().to_string();
            assert!(
                error.starts_with(&format!("{}: ", blocked.display())),
                "{error}"
            );
            assert!(blocked.is_dir());
        }

        // The rename fails: a folder where the count file should be, seen
        // only now because nothing read it first.
        let store = store("check-rename");
        std::fs::create_dir_all(store.path()).unwrap();
        let (path, _) = store.write_text("").unwrap_err();
        assert_eq!(path, store.path());
    }

    /// `/dev/full` fails every write as a full disk does.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_full_disk_fails_the_check_and_keeps_the_count() {
        let store = store("check-full");
        store.update(BLACK, |_| Some(4)).unwrap();
        std::os::unix::fs::symlink("/dev/full", store.temporary()).unwrap();
        let error = store.check_writable().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull, "{error}");
        assert_eq!(store.used(BLACK).unwrap(), Some(4));
        // It deletes no temporary file that was there before.
        store.temporary().symlink_metadata().unwrap();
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

    /// The environment `vars` as `default_path_from` reads it.
    fn env<'a>(vars: &'a [(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn the_default_path_is_xdg_state_home_or_else_home() {
        let xdg = [("XDG_STATE_HOME", "/state"), ("HOME", "/home/me")];
        assert_eq!(
            default_path_from(env(&xdg)),
            Some(PathBuf::from("/state/audiovek/session-count"))
        );
        let relative = [("XDG_STATE_HOME", "state"), ("HOME", "/home/me")];
        let home = Some(PathBuf::from(
            "/home/me/.local/state/audiovek/session-count",
        ));
        assert_eq!(default_path_from(env(&relative)), home);
        assert_eq!(default_path_from(env(&[("HOME", "/home/me")])), home);
        assert_eq!(default_path_from(env(&[("HOME", "home")])), None);
        assert_eq!(default_path_from(env(&[])), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_default_path_is_under_application_support() {
        let home = [("HOME", "/Users/me"), ("XDG_STATE_HOME", "/state")];
        assert_eq!(
            default_path_from(env(&home)),
            Some(PathBuf::from(
                "/Users/me/Library/Application Support/audiovek/session-count"
            ))
        );
        assert_eq!(default_path_from(env(&[("HOME", "me")])), None);
        assert_eq!(default_path_from(env(&[])), None);
    }

    #[cfg(windows)]
    #[test]
    fn the_default_path_is_under_local_app_data() {
        let local = [
            ("LOCALAPPDATA", r"C:\Users\me\AppData\Local"),
            ("HOME", r"C:\Users\me"),
        ];
        assert_eq!(
            default_path_from(env(&local)),
            Some(PathBuf::from(
                r"C:\Users\me\AppData\Local\audiovek\session-count"
            ))
        );
        assert_eq!(default_path_from(env(&[("LOCALAPPDATA", "Local")])), None);
        assert_eq!(default_path_from(env(&[])), None);
    }

    /// A SoundLink Color II as it counts places, behind a fake clock.
    struct FakeSpeaker {
        /// Places used, as the speaker counts them.
        used: u32,
        free: u32,
        off: bool,
        /// BlueZ keeps reporting it connected after it switched off.
        stays_connected: bool,
        /// Every other opening fails before it reaches the speaker.
        flaky: bool,
        attempts: u32,
        start: Instant,
        clock: Duration,
        /// `wait` returns false once this many waits are done.
        stop_after_waits: Option<u32>,
        waits: u32,
        sessions: u32,
        /// Once it is off, BlueZ's answer comes with a folder where the
        /// count file of this store was: the save that follows fails, also
        /// as root and on every system.
        blocks_at_the_end: Option<SessionStore>,
        /// The errors of the count file it heard of.
        store_errors: u32,
    }

    impl FakeSpeaker {
        fn new(used: u32, open: OpenChannels) -> Self {
            Self {
                used,
                free: PLACES - open.places(),
                off: false,
                stays_connected: false,
                flaky: false,
                attempts: 0,
                start: Instant::now(),
                clock: Duration::ZERO,
                stop_after_waits: None,
                waits: 0,
                sessions: 0,
                blocks_at_the_end: None,
                store_errors: 0,
            }
        }

        /// Take a place; false when none is left, which switches it off.
        fn take(&mut self) -> bool {
            if self.used == self.free {
                self.off = true;
                return false;
            }
            self.used += 1;
            true
        }
    }

    impl ResetHost for FakeSpeaker {
        fn session(&mut self) -> BoseResult<()> {
            self.attempts += 1;
            self.clock += Duration::from_secs(1);
            let unreachable = BoseError::Unreachable {
                address: "04:52:C7:BA:68:0D".into(),
            };
            if self.off || (self.flaky && self.attempts % 2 == 0) {
                self.clock += Duration::from_secs(5);
                return Err(unreachable);
            }
            self.sessions += 1;
            if !self.take() {
                // It opens, but no request gets a reply.
                return Err(BoseError::InitFailed);
            }
            self.take();
            Ok(())
        }

        fn is_connected(&mut self) -> io::Result<bool> {
            let connected = !self.off || self.stays_connected;
            if let Some(store) = self.blocks_at_the_end.take_if(|_| !connected) {
                std::fs::remove_file(store.path())?;
                std::fs::create_dir(store.path())?;
            }
            Ok(connected)
        }

        fn wait(&mut self, pause: Duration) -> bool {
            self.clock += pause;
            self.waits += 1;
            self.stop_after_waits.is_none_or(|n| self.waits < n)
        }

        fn report(&mut self, event: ResetEvent<'_>) {
            if matches!(event, ResetEvent::Store(_)) {
                self.store_errors += 1;
            }
        }

        fn now(&mut self) -> Instant {
            self.start + self.clock
        }
    }

    fn counter(store: &SessionStore, open: OpenChannels) -> SessionCounter {
        SessionCounter::new(Some(store.clone()), WHITE, open)
    }

    #[test]
    fn a_reset_from_a_known_count_finds_what_it_predicted() {
        let pbap = OpenChannels {
            phonebook: true,
            remote_control: true,
            ..NOTHING
        };
        for (open, used) in [(NOTHING, 0), (NOTHING, 6), (pbap, 4), (pbap, 3)] {
            let store = store("reset-known");
            store.update(WHITE, |_| Some(used)).unwrap();
            let mut speaker = FakeSpeaker::new(used, open);
            let end = counter(&store, open).reset(&mut speaker, false).unwrap();
            let predicted = sessions_left(used, open);
            assert_eq!(end.predicted, Some(predicted), "{open:?} {used}");
            assert_eq!(end.left, predicted, "{open:?} {used}");
            assert_eq!(speaker.sessions, predicted + 1, "{open:?} {used}");
            assert!(end.saved, "{open:?} {used}");
            assert_eq!(speaker.store_errors, 0, "{open:?} {used}");
            assert_eq!(store.used(WHITE).unwrap(), Some(0));
        }
    }

    #[test]
    fn a_reset_whose_last_save_fails_ends_and_says_so() {
        let store = store("reset-not-saved");
        store.update(WHITE, |_| Some(14)).unwrap();
        let mut speaker = FakeSpeaker::new(14, NOTHING);
        speaker.blocks_at_the_end = Some(store.clone());
        let end = counter(&store, NOTHING).reset(&mut speaker, false).unwrap();
        assert_eq!(
            end,
            ResetEnd {
                left: 2,
                predicted: Some(2),
                saved: false
            }
        );
        // Only the last save failed, and the host heard why.
        assert_eq!(speaker.store_errors, 1);
        assert!(speaker.blocks_at_the_end.is_none());
        store.used(WHITE).unwrap_err();
    }

    #[test]
    fn a_reset_without_a_store_saves_nothing() {
        let mut speaker = FakeSpeaker::new(14, NOTHING);
        let end = SessionCounter::new(None, WHITE, NOTHING)
            .reset(&mut speaker, false)
            .unwrap();
        assert_eq!(
            end,
            ResetEnd {
                left: 2,
                predicted: None,
                saved: false
            }
        );
        assert_eq!(speaker.store_errors, 0);
    }

    #[test]
    fn a_reset_from_an_unknown_count_learns_it() {
        let store = store("reset-unknown");
        let mut speaker = FakeSpeaker::new(10, NOTHING);
        speaker.flaky = true;
        let end = counter(&store, NOTHING).reset(&mut speaker, false).unwrap();
        assert_eq!(
            end,
            ResetEnd {
                left: 4,
                predicted: None,
                saved: true
            }
        );
        assert_eq!(store.used(WHITE).unwrap(), Some(0));
    }

    #[test]
    fn a_reset_after_closing_its_own_session_counts_that_one_first() {
        // The program held the session the count said switches the
        // speaker off, opened at 18 places: its closing did.
        let own = store("reset-own");
        own.update(WHITE, |_| Some(20)).unwrap();
        let mut speaker = FakeSpeaker::new(19, NOTHING);
        speaker.off = true;
        let end = counter(&own, NOTHING).reset(&mut speaker, true).unwrap();
        assert_eq!(
            end,
            ResetEnd {
                left: 0,
                predicted: Some(0),
                saved: true
            }
        );
        assert_eq!(speaker.sessions, 0);
        // Opened at 14 places, two sessions left with it: the second
        // session of the reset switches the speaker off.
        let more = store("reset-own-more");
        more.update(WHITE, |_| Some(16)).unwrap();
        let mut speaker = FakeSpeaker::new(16, NOTHING);
        let end = counter(&more, NOTHING).reset(&mut speaker, true).unwrap();
        assert_eq!(
            end,
            ResetEnd {
                left: 2,
                predicted: Some(2),
                saved: true
            }
        );
        assert_eq!(speaker.sessions, 2);
    }

    #[test]
    fn a_reset_stops_without_a_speaker_or_with_one_held_by_another_program() {
        let store = store("reset-errors");
        let mut speaker = FakeSpeaker::new(0, NOTHING);
        speaker.off = true;
        let result = counter(&store, NOTHING).reset(&mut speaker, false);
        assert!(
            matches!(result, Err(ResetError::NotAnswering(_))),
            "{result:?}"
        );
        assert_eq!(store.used(WHITE).unwrap(), None);

        let mut speaker = FakeSpeaker::new(0, NOTHING);
        speaker.stays_connected = true;
        let result = counter(&store, NOTHING).reset(&mut speaker, false);
        assert!(
            matches!(result, Err(ResetError::StillConnected)),
            "{result:?}"
        );
        assert!(speaker.clock >= RESET_GIVE_UP_AFTER);
        assert_eq!(store.used(WHITE).unwrap(), None);
    }

    #[test]
    fn a_reset_gives_up_on_a_speaker_that_never_switches_off() {
        let store = store("reset-never");
        let mut speaker = FakeSpeaker::new(0, NOTHING);
        speaker.free = 1000;
        let result = counter(&store, NOTHING).reset(&mut speaker, false);
        assert!(
            matches!(result, Err(ResetError::DidNotSwitchOff)),
            "{result:?}"
        );
        assert_eq!(speaker.sessions, RESET_MAX_SESSIONS + 1);
    }

    #[test]
    fn a_stopped_reset_keeps_its_sessions_counted() {
        let store = store("reset-stop");
        store.reset(WHITE).unwrap();
        let mut speaker = FakeSpeaker::new(0, NOTHING);
        speaker.stop_after_waits = Some(3);
        let result = counter(&store, NOTHING).reset(&mut speaker, false);
        assert!(matches!(result, Err(ResetError::Cancelled)), "{result:?}");
        assert_eq!(speaker.sessions, 3);
        assert_eq!(store.used(WHITE).unwrap(), Some(6));
    }

    #[test]
    fn an_open_counts_refuses_the_last_session_and_gives_back_unreached_ones() {
        let store = store("open");
        let counter = counter(&store, NOTHING);
        let warn = |e: &io::Error| panic!("{e}");
        // Unknown: nothing is counted or refused.
        assert!(counter.open(true, || Ok(()), warn).is_ok());
        assert_eq!(counter.used().unwrap(), None);
        store.update(WHITE, |_| Some(16)).unwrap();
        assert!(counter.open(true, || Ok(()), warn).is_ok());
        assert_eq!(counter.left().unwrap(), Some(0));
        let refused = counter.open(true, || Ok(()), warn);
        assert!(matches!(refused, Err(OpenError::NoSessionsLeft)));
        assert_eq!(counter.used().unwrap(), Some(18));
        let unreached = counter.open(
            false,
            || {
                Err::<(), _>(BoseError::Unreachable {
                    address: String::new(),
                })
            },
            warn,
        );
        assert!(matches!(unreached, Err(OpenError::Device(_))));
        assert_eq!(counter.used().unwrap(), Some(18));
        let no_reply = counter.open(false, || Err::<(), _>(BoseError::InitFailed), warn);
        assert!(matches!(no_reply, Err(OpenError::Device(_))));
        assert_eq!(counter.used().unwrap(), Some(20));
    }

    // ---- Joins ----

    fn no_warning(e: &io::Error) {
        panic!("{e}")
    }

    /// White asked to join Black, with nothing open on either.
    fn join_counter(store: &SessionStore) -> JoinCounter {
        join_counter_with(store, NOTHING, NOTHING)
    }

    fn join_counter_with(
        store: &SessionStore,
        white: OpenChannels,
        black: OpenChannels,
    ) -> JoinCounter {
        let counter = |address, open| SessionCounter::new(Some(store.clone()), address, open);
        JoinCounter::new(Some(&counter(WHITE, white)), Some(&counter(BLACK, black)))
    }

    /// The counts of both speakers, White first; a `true` is the mark.
    fn counts(store: &SessionStore) -> [Option<(u32, bool)>; 2] {
        [WHITE, BLACK].map(|address| {
            let count = store.count(address).unwrap();
            count.map(|c| (c.used, c.joined))
        })
    }

    /// Whether the count of each speaker has the spare place, White first.
    fn spares(store: &SessionStore) -> [Option<bool>; 2] {
        [WHITE, BLACK].map(|address| store.count(address).unwrap().map(|c| c.spare))
    }

    /// Set the marks of every speaker in the store.
    fn mark(store: &SessionStore, joined: bool, spare: bool) {
        store
            .change(|counts| {
                for (_, count) in &mut counts.0 {
                    (count.joined, count.spare) = (joined, spare);
                }
            })
            .unwrap();
    }

    /// A store with these places used on White and on Black.
    fn store_with(name: &str, white: Option<u32>, black: Option<u32>) -> SessionStore {
        let store = store(name);
        store.update(WHITE, |_| white).unwrap();
        store.update(BLACK, |_| black).unwrap();
        store
    }

    /// The request is sent and `result` comes back.
    fn sent(result: BoseResult<()>) -> impl FnOnce(&mut bool) -> BoseResult<()> {
        move |sent| {
            *sent = true;
            result
        }
    }

    fn lost_reply() -> BoseError {
        BoseError::Io(io::ErrorKind::TimedOut.into())
    }

    fn join(store: &SessionStore) -> Result<(), JoinError> {
        join_counter(store).join(true, sent(Ok(())), no_warning)
    }

    fn separate(store: &SessionStore) {
        assert!(join_counter(store)
            .separate(|| Ok(true), no_warning)
            .unwrap());
    }

    /// Read `mode` from the speaker at `address`.
    fn read(store: &SessionStore, address: BdAddr, mode: PartyMode) {
        let counter = SessionCounter::new(Some(store.clone()), address, NOTHING);
        let got = counter.read_mode(false, || Ok(mode), no_warning).unwrap();
        assert_eq!(got, mode);
    }

    /// The speakers that refused a join.
    #[track_caller]
    fn lacking<T: std::fmt::Debug>(result: Result<T, JoinError>) -> Vec<BdAddr> {
        match result {
            Err(JoinError::NoPlaces(speakers)) => speakers,
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn a_join_is_counted_before_it_is_sent_and_its_separation_gives_back_two() {
        let store = store_with("join", Some(2), Some(0));
        join_counter(&store)
            .join(
                true,
                |sent| {
                    // The spare place is in the same change.
                    assert_eq!(counts(&store), [Some((7, true)), Some((5, true))]);
                    assert_eq!(spares(&store), [Some(true); 2]);
                    *sent = true;
                    Ok(())
                },
                no_warning,
            )
            .unwrap();
        assert_eq!(counts(&store), [Some((7, true)), Some((5, true))]);
        separate(&store);
        assert_eq!(counts(&store), [Some((5, false)), Some((3, false))]);
        // Without the mark there is no join to end.
        separate(&store);
        read(&store, WHITE, PartyMode::Off);
        assert_eq!(counts(&store), [Some((5, false)), Some((3, false))]);
    }

    #[test]
    fn the_spare_place_is_counted_once_per_speaker_until_its_count_starts_again() {
        let store = store_with("spare", Some(0), Some(0));
        assert_eq!(spares(&store), [Some(false); 2]);
        for joins in 1..=3 {
            join(&store).unwrap();
            separate(&store);
            // Neither the separation nor a mode `00` gives it back.
            read(&store, WHITE, PartyMode::Off);
            let used = Some((joins * PLACES_KEPT_BY_JOIN + SPARE_PLACES, false));
            assert_eq!(counts(&store), [used; 2], "{joins} joins");
            assert_eq!(spares(&store), [Some(true); 2]);
        }
        // A session, or any other change of the places, keeps it.
        store.reserve_session(WHITE).unwrap();
        assert_eq!(spares(&store), [Some(true); 2]);

        // Each speaker has its own: only White starts again.
        store.reset(WHITE).unwrap();
        assert_eq!(counts(&store), [Some((0, false)), Some((7, false))]);
        assert_eq!(spares(&store), [Some(false), Some(true)]);
        join(&store).unwrap();
        assert_eq!(counts(&store), [Some((5, true)), Some((11, true))]);
    }

    #[test]
    fn the_count_is_never_below_a_measured_run_and_at_most_one_above_it() {
        // docs/protocol.md, SoundLink Color II: the sessions, joins and
        // separations of each run, and the places used on each speaker. No
        // sessions: the places are those besides them.
        for (sessions, joins, separations, measured) in [
            (0, 4, 4, [8, 8]),
            (0, 4, 3, [10, 8]),
            // With a phone as the source; the other one used 8 or 9.
            (0, 4, 4, [8, 8]),
            (0, 4, 4, [8, 9]),
            (0, 1, 1, [2, 2]),
            (2, 3, 3, [11, 11]),
            // Two of the joins by the swap.
            (0, 3, 3, [6, 7]),
        ] {
            let store = store_with("join-measured", Some(0), Some(0));
            for _ in 0..sessions {
                store.reserve_session(WHITE).unwrap();
                store.reserve_session(BLACK).unwrap();
            }
            for n in 1..=joins {
                join(&store).unwrap();
                if n <= separations {
                    separate(&store);
                }
            }
            // The joined one was measured once the first one was off.
            read(&store, BLACK, PartyMode::Off);
            let used = counts(&store).map(|count| count.unwrap().0);
            for (used, measured) in used.into_iter().zip(measured) {
                assert!(
                    (measured..=measured + 1).contains(&used),
                    "{joins} joins, {separations} separations: {used} for {measured}"
                );
            }
        }
    }

    #[test]
    fn a_join_needs_four_free_places_and_the_spare_one_until_it_is_counted() {
        let marks = [(false, false), (false, true), (true, false), (true, true)];
        let steps = [BeforeJoin::Nothing, BeforeJoin::Session, BeforeJoin::Swap];
        for (before, (joined, spare)) in steps
            .into_iter()
            .flat_map(|before| marks.map(|marks| (before, marks)))
        {
            let case = format!("joined {joined}, spare {spare}, {before:?}");
            let needs = if spare { 4 } else { 5 };
            // The session that asks for the join is on the first speaker,
            // or on the other one after a swap, which ends their join.
            let (white, black) = match before {
                BeforeJoin::Nothing => (needs, needs),
                BeforeJoin::Session => (needs + 2, needs),
                BeforeJoin::Swap if joined => (needs - 2, needs),
                BeforeJoin::Swap => (needs, needs + 2),
            };
            for (missing, lacks) in [
                ((0, 0), vec![]),
                ((1, 0), vec![WHITE]),
                ((0, 1), vec![BLACK]),
            ] {
                let white = PLACES - white + missing.0;
                let black = PLACES - black + missing.1;
                let store = store_with("join-needs", Some(white), Some(black));
                mark(&store, joined, spare);
                let join = join_counter(&store);
                assert_eq!(join.lacking(before).unwrap(), lacks, "{case}");
                if before == BeforeJoin::Nothing {
                    // The join itself agrees, and never counts more places
                    // than the speaker has.
                    let result = join.join(true, sent(Ok(())), no_warning);
                    if lacks.is_empty() {
                        result.unwrap();
                        let used = counts(&store).map(|count| count.unwrap().0);
                        assert!(used.iter().all(|used| *used <= PLACES), "{case}: {used:?}");
                    } else {
                        assert_eq!(lacking(result), lacks, "{case}");
                        assert_eq!(spares(&store), [Some(spare); 2], "{case}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_join_without_its_free_places_on_each_speaker_changes_nothing() {
        let full = PLACES - 4;
        for (white, black, lacks) in [
            (full, 0, vec![WHITE]),
            (0, full, vec![BLACK]),
            (full, full, vec![WHITE, BLACK]),
        ] {
            let store = store_with("join-refused", Some(white), Some(black));
            let text = std::fs::read_to_string(store.path()).unwrap();
            let refused = join_counter(&store).join(true, |_| panic!("sent"), no_warning);
            assert_eq!(lacking(refused), lacks);
            assert_eq!(std::fs::read_to_string(store.path()).unwrap(), text);

            // Forced, it goes on and counts the same.
            join_counter(&store)
                .join(false, sent(Ok(())), no_warning)
                .unwrap();
            let forced = [Some((white + 5, true)), Some((black + 5, true))];
            assert_eq!(counts(&store), forced);
        }
        let store = store_with("join-room", Some(PLACES - 5), Some(PLACES - 5));
        join(&store).unwrap();
    }

    #[test]
    fn the_open_channels_take_places_from_a_join() {
        let remote_control = OpenChannels {
            remote_control: true,
            ..NOTHING
        };
        let store = store_with("join-channels", Some(PLACES - 5), Some(0));
        let open = join_counter_with(&store, remote_control, NOTHING);
        assert_eq!(open.lacking(BeforeJoin::Nothing).unwrap(), [WHITE]);
        assert_eq!(
            lacking(open.join(true, |_| panic!("sent"), no_warning)),
            [WHITE]
        );
        join(&store).unwrap();
    }

    #[test]
    fn a_command_needs_the_places_of_its_session_too() {
        let store = store_with("join-command", Some(PLACES - 6), Some(PLACES - 5));
        let join = join_counter(&store);
        assert_eq!(join.lacking(BeforeJoin::Nothing).unwrap(), []);
        assert_eq!(join.lacking(BeforeJoin::Session).unwrap(), [WHITE]);
        store.update(WHITE, |_| Some(PLACES - 7)).unwrap();
        assert_eq!(join.lacking(BeforeJoin::Session).unwrap(), []);
    }

    #[test]
    fn an_unknown_count_is_neither_counted_nor_a_reason_to_refuse() {
        let store = store_with("join-unknown", None, Some(1));
        join(&store).unwrap();
        assert_eq!(counts(&store), [None, Some((6, true))]);
        read(&store, WHITE, PartyMode::Stereo);
        separate(&store);
        assert_eq!(counts(&store), [None, Some((4, false))]);
        assert_eq!(spares(&store), [None, Some(true)]);
        // The other one still refuses.
        store.update(BLACK, |_| Some(PLACES)).unwrap();
        assert_eq!(lacking(join(&store)), [BLACK]);

        // Nor is a speaker that is not a SoundLink Color II counted, nor
        // anything without a store.
        store.update(BLACK, |_| Some(0)).unwrap();
        store.update(WHITE, |_| Some(0)).unwrap();
        let white = counter(&store, NOTHING);
        JoinCounter::new(Some(&white), None)
            .join(true, sent(Ok(())), no_warning)
            .unwrap();
        assert_eq!(counts(&store), [Some((5, true)), Some((0, false))]);
        JoinCounter::new(None, None)
            .join(true, sent(Ok(())), no_warning)
            .unwrap();
        let nowhere = SessionCounter::new(None, WHITE, NOTHING);
        let nowhere = JoinCounter::new(Some(&nowhere), None);
        nowhere.join(true, sent(Ok(())), no_warning).unwrap();
        assert!(nowhere.separate(|| Ok(true), no_warning).unwrap());
    }

    #[test]
    fn a_speaker_joined_to_itself_is_counted_once() {
        let store = store_with("join-itself", Some(0), Some(0));
        let white = counter(&store, NOTHING);
        JoinCounter::new(Some(&white), Some(&white))
            .join(true, sent(Err(BoseError::AckMismatch)), no_warning)
            .unwrap_err();
        assert_eq!(counts(&store), [Some((5, true)), Some((0, false))]);
    }

    #[test]
    fn a_join_whose_reply_was_lost_stays_counted_until_the_mode_reads_off() {
        for error in [
            lost_reply(),
            BoseError::ShortRead {
                expected: 4,
                actual: 0,
            },
            BoseError::DeviceError {
                block: 0x04,
                function: 0x01,
                code: 0x0d,
            },
        ] {
            let store = store_with("join-lost", Some(0), Some(0));
            let result = join_counter(&store).join(true, sent(Err(error)), no_warning);
            assert!(matches!(result, Err(JoinError::Device(_))), "{result:?}");
            assert_eq!(counts(&store), [Some((5, true)), Some((5, true))]);

            // The reads of the same command do not end it.
            let white = counter(&store, NOTHING);
            let off = || Ok(PartyMode::Off);
            white.read_mode(true, off, no_warning).unwrap();
            assert_eq!(counts(&store), [Some((5, true)), Some((5, true))]);

            // A later one does, on the speaker asked only.
            read(&store, WHITE, PartyMode::Off);
            assert_eq!(counts(&store), [Some((3, false)), Some((5, true))]);
            read(&store, BLACK, PartyMode::Off);
            assert_eq!(counts(&store), [Some((3, false)), Some((3, false))]);
        }
    }

    #[test]
    fn a_join_that_finishes_late_never_counts_fewer_than_four() {
        let store = store_with("join-late", Some(0), Some(0));
        join_counter(&store)
            .join(true, sent(Err(lost_reply())), no_warning)
            .unwrap_err();
        read(&store, WHITE, PartyMode::Off);
        read(&store, WHITE, PartyMode::Party);
        assert_eq!(counts(&store), [Some((7, true)), Some((5, true))]);
        // Nor does it add any more while it lasts.
        read(&store, WHITE, PartyMode::Stereo);
        read(&store, WHITE, PartyMode::Party);
        assert_eq!(counts(&store), [Some((7, true)), Some((5, true))]);
    }

    #[test]
    fn a_join_by_another_program_is_counted_on_the_speaker_that_shows_it() {
        for mode in [PartyMode::Party, PartyMode::Stereo] {
            let store = store_with("join-app", Some(2), Some(0));
            read(&store, WHITE, mode);
            assert_eq!(counts(&store), [Some((7, true)), Some((0, false))]);
            assert_eq!(spares(&store), [Some(true), Some(false)]);
            read(&store, WHITE, PartyMode::Off);
            assert_eq!(counts(&store), [Some((5, false)), Some((0, false))]);
            // Its next one adds no spare place.
            read(&store, WHITE, mode);
            assert_eq!(counts(&store), [Some((9, true)), Some((0, false))]);
        }
    }

    #[test]
    fn a_mode_that_could_not_be_read_changes_nothing() {
        let store = store_with("mode-error", Some(0), Some(0));
        join(&store).unwrap();
        let failed = counter(&store, NOTHING).read_mode(false, || Err(lost_reply()), no_warning);
        assert!(matches!(failed, Err(BoseError::Io(_))), "{failed:?}");
        assert_eq!(counts(&store), [Some((5, true)), Some((5, true))]);
    }

    #[test]
    fn a_join_repeated_on_a_marked_speaker_adds_two() {
        let store = store_with("join-again", Some(0), Some(0));
        join(&store).unwrap();
        // Black's own mode was read; White's was not.
        read(&store, BLACK, PartyMode::Off);
        join(&store).unwrap();
        assert_eq!(counts(&store), [Some((7, true)), Some((7, true))]);
        separate(&store);
        assert_eq!(counts(&store), [Some((5, false)), Some((5, false))]);

        // It needs four free places all the same: the first join may
        // still be on.
        let store = store_with("join-again-full", Some(PLACES - 8), Some(0));
        join(&store).unwrap();
        assert_eq!(lacking(join(&store)), [WHITE]);
    }

    #[test]
    fn a_join_that_was_never_sent_is_undone_exactly() {
        let not_sent = |_: &mut bool| Err(BoseError::Closed);
        let store = store_with("join-undone", Some(1), Some(0));
        join_counter(&store)
            .join(true, not_sent, no_warning)
            .unwrap_err();
        assert_eq!(counts(&store), [Some((1, false)), Some((0, false))]);
        assert_eq!(spares(&store), [Some(false); 2]);

        // On a marked speaker the mark stays, and the other one gets back
        // all four.
        join_counter(&store)
            .join(true, sent(Ok(())), no_warning)
            .unwrap();
        read(&store, BLACK, PartyMode::Off);
        let before = [Some((6, true)), Some((3, false))];
        assert_eq!(counts(&store), before);
        join_counter(&store)
            .join(true, not_sent, no_warning)
            .unwrap_err();
        assert_eq!(counts(&store), before);
        // The spare places of the join before it stay.
        assert_eq!(spares(&store), [Some(true); 2]);
    }

    #[test]
    fn a_join_undone_after_another_program_ended_it_gives_back_nothing_twice() {
        let store = store_with("join-undone-late", Some(0), Some(0));
        join(&store).unwrap();
        read(&store, BLACK, PartyMode::Off);
        // White is marked at 5 places, Black is not at 3.
        join_counter(&store)
            .join(
                true,
                |_| {
                    read(&store, WHITE, PartyMode::Off);
                    read(&store, BLACK, PartyMode::Off);
                    Err(BoseError::Closed)
                },
                no_warning,
            )
            .unwrap_err();
        // Each one had 7 places counted, and got 2 back from that program.
        assert_eq!(counts(&store), [Some((5, false)), Some((5, false))]);
    }

    #[test]
    fn a_join_undone_after_another_program_counted_something_keeps_that() {
        // Another program joins them again: its join and its marks stay.
        let store = store_with("join-undone-joined", Some(0), Some(0));
        join_counter(&store)
            .join(
                true,
                |_| {
                    join(&store).unwrap();
                    Err(BoseError::Closed)
                },
                no_warning,
            )
            .unwrap_err();
        assert_eq!(counts(&store), [Some((7, true)), Some((7, true))]);

        // It opens a session on White: only Black is as it was admitted.
        let store = store_with("join-undone-session", Some(0), Some(0));
        join_counter(&store)
            .join(
                true,
                |_| {
                    store.reserve_session(WHITE).unwrap();
                    Err(BoseError::Closed)
                },
                no_warning,
            )
            .unwrap_err();
        assert_eq!(counts(&store), [Some((7, true)), Some((0, false))]);
        assert_eq!(spares(&store), [Some(true), Some(false)]);
    }

    #[test]
    fn a_join_counted_while_the_mode_was_read_or_the_separation_confirmed_stays() {
        let store = store_with("join-between", Some(0), Some(0));
        join(&store).unwrap();
        // The mode is asked for; another program joins them again.
        counter(&store, NOTHING)
            .read_mode(
                false,
                || {
                    join(&store).unwrap();
                    Ok(PartyMode::Off)
                },
                no_warning,
            )
            .unwrap();
        assert_eq!(counts(&store), [Some((7, true)), Some((7, true))]);
        join_counter(&store)
            .separate(
                || {
                    join(&store).unwrap();
                    Ok(true)
                },
                no_warning,
            )
            .unwrap();
        assert_eq!(counts(&store), [Some((9, true)), Some((9, true))]);
    }

    #[test]
    fn only_a_confirmed_separation_ends_the_join() {
        let store = store_with("join-unconfirmed", Some(0), Some(0));
        join(&store).unwrap();
        let join = join_counter(&store);
        assert!(!join.separate(|| Ok(false), no_warning).unwrap());
        join.separate(|| Err(lost_reply()), no_warning).unwrap_err();
        assert_eq!(counts(&store), [Some((5, true)), Some((5, true))]);
    }

    #[test]
    fn a_reset_and_a_forgotten_count_remove_the_mark_and_the_spare_place() {
        let store = store_with("join-reset", Some(0), Some(0));
        join(&store).unwrap();
        // A session keeps it.
        store.reserve_session(WHITE).unwrap();
        assert_eq!(counts(&store), [Some((7, true)), Some((5, true))]);
        store.reset(WHITE).unwrap();
        store.forget(BLACK).unwrap();
        assert_eq!(counts(&store), [Some((0, false)), None]);
        store.update(BLACK, |_| Some(3)).unwrap();
        assert_eq!(counts(&store), [Some((0, false)), Some((3, false))]);
        assert_eq!(spares(&store), [Some(false); 2]);

        // So does a speaker that switches itself off in a reset.
        join(&store).unwrap();
        let mut speaker = FakeSpeaker::new(5, NOTHING);
        counter(&store, NOTHING).reset(&mut speaker, false).unwrap();
        assert_eq!(counts(&store)[0], Some((0, false)));
        assert_eq!(spares(&store)[0], Some(false));
    }

    /// The parser of the versions before the marks, up to 0.18.0.
    fn parse_as_before_the_marks(text: &str) -> Vec<(BdAddr, u32)> {
        let mut counts: Vec<(BdAddr, u32)> = Vec::new();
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
                counts.retain(|(a, _)| *a != address);
                counts.push((address, used));
            }
        }
        counts
    }

    #[test]
    fn an_older_version_keeps_the_count_of_a_marked_speaker() {
        let store = store_with("join-file", Some(2), Some(0));
        join(&store).unwrap();
        let text = std::fs::read_to_string(store.path()).unwrap();
        let lines: Vec<_> = text.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(
            lines,
            [
                "04:52:C7:BA:68:0D 7",
                "joined 04:52:C7:BA:68:0D",
                "spare 04:52:C7:BA:68:0D",
                "2C:41:A1:0B:7C:82 5",
                "joined 2C:41:A1:0B:7C:82",
                "spare 2C:41:A1:0B:7C:82",
            ]
        );
        let older = parse_as_before_the_marks(&text);
        assert_eq!(older, [(WHITE, 7), (BLACK, 5)]);

        // It writes the file again without the marks. The join still on
        // is then counted once more, spare place included: never too few.
        let rewritten = "04:52:C7:BA:68:0D 7\n2C:41:A1:0B:7C:82 5\n";
        std::fs::write(store.path(), rewritten).unwrap();
        assert_eq!(counts(&store), [Some((7, false)), Some((5, false))]);
        assert_eq!(spares(&store), [Some(false); 2]);
        read(&store, WHITE, PartyMode::Party);
        assert_eq!(counts(&store), [Some((12, true)), Some((5, false))]);
        read(&store, WHITE, PartyMode::Off);
        assert_eq!(counts(&store), [Some((10, false)), Some((5, false))]);
        assert_eq!(spares(&store), [Some(true), Some(false)]);
    }

    #[test]
    fn a_marked_speaker_without_the_spare_place_gets_it_with_the_next_join() {
        let store = store_with("spare-later", Some(4), Some(0));
        let text = "04:52:C7:BA:68:0D 4\njoined 04:52:C7:BA:68:0D\n2C:41:A1:0B:7C:82 0\n";
        std::fs::write(store.path(), text).unwrap();
        // Reading the mode of a join already counted adds nothing.
        read(&store, WHITE, PartyMode::Party);
        assert_eq!(counts(&store), [Some((4, true)), Some((0, false))]);
        assert_eq!(spares(&store), [Some(false); 2]);
        join(&store).unwrap();
        assert_eq!(counts(&store), [Some((7, true)), Some((5, true))]);
        assert_eq!(spares(&store), [Some(true); 2]);
    }

    #[test]
    fn a_mark_needs_a_count_and_can_come_before_it() {
        let counts = Counts::parse(
            "joined 04:52:C7:BA:68:0D\n\
             spare 04:52:C7:BA:68:0D\n\
             04:52:C7:BA:68:0D 6\n\
             joined 2C:41:A1:0B:7C:82\n\
             spare 2C:41:A1:0B:7C:82\n\
             joined not-an-address\n\
             spare not-an-address\n",
        );
        let marked = SpeakerCount {
            used: 6,
            joined: true,
            spare: true,
        };
        assert_eq!(counts.0, [(WHITE, marked)]);
        // Each one stands alone.
        let counts = Counts::parse("04:52:C7:BA:68:0D 6\nspare 04:52:C7:BA:68:0D\n");
        let spare = SpeakerCount {
            joined: false,
            ..marked
        };
        assert_eq!(counts.0, [(WHITE, spare)]);
        assert_eq!(Counts::parse(&counts.render()), counts);
    }

    #[test]
    fn of_two_programs_that_join_at_once_only_one_passes_without_room_for_both() {
        for free in [5, 8] {
            let store = store_with("join-at-once", Some(PLACES - free), Some(0));
            let start = std::sync::Arc::new(std::sync::Barrier::new(2));
            let programs: Vec<_> = (0..2)
                .map(|_| {
                    let (store, start) = (store.clone(), start.clone());
                    std::thread::spawn(move || {
                        start.wait();
                        join(&store).is_ok()
                    })
                })
                .collect();
            let passed: Vec<_> = programs.into_iter().map(|p| p.join().unwrap()).collect();
            assert_eq!(passed.iter().filter(|p| **p).count(), 1, "{free} free");
            let once = [Some((PLACES - free + 5, true)), Some((5, true))];
            assert_eq!(counts(&store), once, "{free} free");
        }
    }

    #[test]
    fn an_error_of_the_count_file_only_warns() {
        let store = store("join-unwritable");
        // A folder where the count file should be.
        std::fs::create_dir_all(store.path()).unwrap();
        let warnings = std::cell::Cell::new(0);
        let warn = |_: &io::Error| warnings.set(warnings.get() + 1);
        let join = join_counter(&store);
        join.join(true, sent(Ok(())), warn).unwrap();
        assert!(join.separate(|| Ok(true), warn).unwrap());
        assert!(join.separate_to_swap(|| Ok(true), warn).unwrap());
        let mode = counter(&store, NOTHING).read_mode(false, || Ok(PartyMode::Party), warn);
        assert_eq!(mode.unwrap(), PartyMode::Party);
        assert_eq!(warnings.get(), 5);
    }

    #[test]
    fn a_swap_that_cannot_finish_is_refused_before_the_separation() {
        let refused = |store: &SessionStore, white, black| {
            let text = std::fs::read_to_string(store.path()).unwrap();
            let result = join_counter_with(store, white, black)
                .separate_to_swap(|| panic!("separated"), no_warning);
            assert_eq!(std::fs::read_to_string(store.path()).unwrap(), text);
            lacking(result)
        };
        let passes = |store: &SessionStore, white, black| {
            join_counter_with(store, white, black)
                .separate_to_swap(|| Ok(true), no_warning)
                .unwrap()
        };

        // Marked: each one gets 2 back first. Then the old one, White,
        // needs 4, and the new one, Black, 4 and 2 for its session; one
        // more each without the spare place, which the separation keeps.
        for (spare, more) in [(true, 0), (false, 1)] {
            let store = store_with("swap", Some(PLACES - 2 - more), Some(PLACES - 4 - more));
            mark(&store, true, spare);
            assert!(passes(&store, NOTHING, NOTHING));
            assert_eq!(
                counts(&store),
                [
                    Some((PLACES - 4 - more, false)),
                    Some((PLACES - 6 - more, false))
                ]
            );
            assert_eq!(spares(&store), [Some(spare); 2]);
            // Without the marks they get nothing back.
            assert!(passes(&store, NOTHING, NOTHING));
            for (white, black, lacks) in [(3, 6, WHITE), (4, 5, BLACK)] {
                let (white, black) = (PLACES - white - more, PLACES - black - more);
                let store = store_with("swap-full", Some(white), Some(black));
                mark(&store, false, spare);
                assert_eq!(refused(&store, NOTHING, NOTHING), [lacks]);
                let store = store_with("swap-marked", Some(white + 2), Some(black + 2));
                mark(&store, true, spare);
                assert_eq!(refused(&store, NOTHING, NOTHING), [lacks]);
            }
        }

        // The channels open on the old one move to the new one, without
        // the music.
        let playing = OpenChannels {
            phonebook: true,
            remote_control: true,
            music: true,
        };
        let store = store_with("swap-channels", Some(0), Some(PLACES - 8));
        assert_eq!(refused(&store, playing, NOTHING), [BLACK]);
        store.update(BLACK, |_| Some(PLACES - 9)).unwrap();
        assert!(passes(&store, playing, NOTHING));
        // An unknown count refuses nothing.
        let store = store_with("swap-unknown", None, None);
        assert!(passes(&store, playing, playing));
    }

    // It makes the errors of `connect()` from Linux `errno` values.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_unanswered_opening_is_one_the_speaker_did_not_answer_or_its_link_was_changing() {
        let address = || "04:52:C7:BA:68:0D".to_string();
        let connect = |code| BoseError::Connect {
            address: address(),
            source: io::Error::from_raw_os_error(code),
        };
        assert!(is_unanswered(&BoseError::Unreachable {
            address: address()
        }));
        for code in [
            libc::ECONNREFUSED,
            libc::EBUSY,
            libc::EALREADY,
            libc::ECONNRESET,
            libc::ECONNABORTED,
        ] {
            assert!(is_unanswered(&connect(code)), "os error {code}");
        }
        // A Bluetooth adapter that is switched off, or any other error.
        for code in [libc::EHOSTUNREACH, libc::EACCES, libc::EBADE] {
            assert!(!is_unanswered(&connect(code)), "os error {code}");
        }
        assert!(!is_unanswered(&BoseError::Connect {
            address: address(),
            source: io::Error::other("no errno"),
        }));
        assert!(!is_unanswered(&BoseError::InitFailed));
    }
}
