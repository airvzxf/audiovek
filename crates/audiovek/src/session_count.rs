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
//! opens. [`SessionCounter`] counts the sessions a program opens on one
//! speaker, refuses the one that would switch it off, and resets the
//! count by opening sessions until the speaker switches itself off
//! ([`SessionCounter::reset`]).

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::address::{parse_bdaddr, reverse_ba2str};
use crate::error::{BoseError, BoseResult};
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

    /// Open sessions until the speaker switches itself off, then start
    /// its count from zero.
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
    /// the one that did it: start its count from zero.
    fn finish(&self, host: &mut impl ResetHost, left: u32, predicted: Option<u32>) -> ResetEnd {
        if let Some(store) = &self.store {
            if let Err(e) = store.reset(self.address) {
                host.report(ResetEvent::Store(&e));
            }
        }
        ResetEnd { left, predicted }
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
            Ok(!self.off || self.stays_connected)
        }

        fn wait(&mut self, pause: Duration) -> bool {
            self.clock += pause;
            self.waits += 1;
            self.stop_after_waits.is_none_or(|n| self.waits < n)
        }

        fn report(&mut self, _event: ResetEvent<'_>) {}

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
            assert_eq!(store.used(WHITE).unwrap(), Some(0));
        }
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
                predicted: None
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
                predicted: Some(0)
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
                predicted: Some(2)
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
