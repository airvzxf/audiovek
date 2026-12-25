//! The session count of a SoundLink Color II in the window.
//!
//! The speaker switches itself off after about 9 sessions (see
//! [`audiovek::session_count`]). The window keeps one connection open,
//! one session, and opens another only after a connection is lost. The
//! device page shows the sessions left, and a reset opens sessions
//! until the speaker switches itself off, so that its count starts from
//! zero; it runs in one call on the device thread, and the window reads
//! how it goes from [`state`].
//!
//! Joining two of them (party mode) takes places on both: the device
//! service counts it with [`join_counter`].

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, Once};
use std::time::Duration;

use audiovek::session_count::{
    sessions_left, JoinCounter, OpenChannels, ResetEnd, ResetError, ResetEvent, ResetHost,
    SessionCounter, SessionStore,
};
use audiovek::{BdAddr, BoseDevice, BoseResult};
use gtk::gio::{self, prelude::*};

/// What the device page shows about the session count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionCount {
    /// Places used, `None` when the count is unknown.
    pub used: Option<u32>,
    /// Places the open channels take.
    pub open_places: u32,
    /// Why the count is not kept, when it is not: it stays unknown, and
    /// a reset would leave it so.
    pub no_folder: Option<NoFolder>,
}

impl SessionCount {
    /// Sessions left after the open connection, `None` when unknown.
    pub fn left(&self) -> Option<u32> {
        let open = OpenChannels::default();
        self.used
            .map(|used| sessions_left(used.saturating_add(self.open_places), open))
    }
}

/// Why there is no folder to keep the count in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoFolder {
    /// The Flatpak sandbox does not share it.
    NotShared,
    /// The Flatpak sandbox can only read it: the window could not count
    /// its own session, so a count shown would say one too many.
    ReadOnly,
    /// The environment names none.
    Unnamed,
}

impl NoFolder {
    /// The reason, for the log.
    fn for_log(self) -> &'static str {
        match self {
            Self::NotShared => "the folder of the count is not shared with the sandbox",
            Self::ReadOnly => "the folder of the count is read-only in the sandbox",
            Self::Unnamed => "no state folder",
        }
    }
}

/// The counter of a speaker, and why it keeps no count, when it does
/// not.
pub struct Counter {
    pub sessions: SessionCounter,
    pub no_folder: Option<NoFolder>,
}

impl Counter {
    fn new(store: Result<SessionStore, NoFolder>, address: BdAddr, open: OpenChannels) -> Self {
        let no_folder = store.as_ref().err().copied();
        Self {
            sessions: SessionCounter::new(store.ok(), address, open),
            no_folder,
        }
    }

    /// What the device page shows. Reads the count file.
    fn count(&self) -> SessionCount {
        let used = self.sessions.used().unwrap_or_else(|e| {
            tracing::warn!(target: "sessions", "cannot read the session count: {e}");
            None
        });
        SessionCount {
            used,
            open_places: self.sessions.open_channels().places(),
            no_folder: self.no_folder,
        }
    }
}

/// The counter of the SoundLink Color II at `address`, or `None` when
/// BlueZ does not list it as one (or cannot be asked). Blocking.
///
/// Every connection calls it a few times: why the sessions are not
/// counted is logged once per run.
pub fn counter(address: &str) -> Option<Counter> {
    let parsed = BdAddr::from_canonical(address)?;
    let open = crate::services::bluetooth::soundlink_color_ii_channels(address)??;
    let store = store();
    if let Err(reason) = &store {
        static NOT_COUNTED: Once = Once::new();
        NOT_COUNTED.call_once(|| {
            tracing::warn!(target: "sessions", "{}: sessions are not counted", reason.for_log());
        });
    }
    Some(Counter::new(store, parsed, open))
}

/// The counts of the speaker at `address` and of `peer`, which joins it
/// or is joined to it. Blocking.
pub fn join_counter(address: &str, peer: BdAddr) -> JoinCounter {
    let first = counter(address);
    let second = counter(&crate::i18n::format_address(peer));
    JoinCounter::new(
        first.as_ref().map(|c| &c.sessions),
        second.as_ref().map(|c| &c.sessions),
    )
}

/// Log an error of the count file: it never stops what is counted.
pub fn warn(e: &std::io::Error) {
    tracing::warn!(target: "sessions", "cannot update the session count: {e}");
}

/// What the device page shows for the speaker at `address`; `None`
/// unless it is a SoundLink Color II. Blocking.
pub fn count(address: &str) -> Option<SessionCount> {
    counter(address).map(|counter| counter.count())
}

/// The count file the command-line tool shares. Inside a Flatpak
/// sandbox `XDG_STATE_HOME` is the application's own folder, so the
/// host's is used (see [`host_state_dir`]).
///
/// Outside the folders it shares, the sandbox's home is a throwaway
/// one: a count written there would vanish with the window and differ
/// from the tool's, so nothing is counted there (see
/// [`shared_store`]). Outside a sandbox the folder is created when the
/// count is first written, whatever file system it is on.
fn store() -> Result<SessionStore, NoFolder> {
    if crate::services::sandbox::is_flatpak() {
        let state = host_state_dir(
            std::env::var_os("HOST_XDG_STATE_HOME"),
            std::env::var_os("HOME"),
        );
        shared_store(state, ask_gio)
    } else {
        SessionStore::open_default().ok_or(NoFolder::Unnamed)
    }
}

/// What GIO tells of a folder; `None` for a question without an answer.
#[derive(Debug)]
struct GioAnswers {
    /// The type of its file system, such as `ext3/ext4` or `tmpfs`.
    kind: Option<String>,
    can_write: Option<bool>,
}

impl GioAnswers {
    /// Why the folder, seen from a Flatpak sandbox, cannot keep the
    /// count; `None` when nothing tells that it cannot.
    ///
    /// Flatpak (1.18.6) leaves an empty folder on a tmpfs, which can be
    /// written, where the permission for the folder was taken away. A
    /// folder of the host that is on a tmpfs counts as not shared too.
    fn refusal(&self) -> Option<NoFolder> {
        if self.kind.as_deref() == Some("tmpfs") {
            Some(NoFolder::NotShared)
        } else if self.can_write == Some(false) {
            Some(NoFolder::ReadOnly)
        } else {
            None
        }
    }
}

/// Ask GIO about `folder`, each question on its own.
fn ask_gio(folder: &Path) -> GioAnswers {
    let folder = gio::File::for_path(folder);
    let kind = gio::FILE_ATTRIBUTE_FILESYSTEM_TYPE;
    let can_write = gio::FILE_ATTRIBUTE_ACCESS_CAN_WRITE;
    let file_system = folder.query_filesystem_info(kind, gio::Cancellable::NONE);
    let access = folder.query_info(
        can_write,
        gio::FileQueryInfoFlags::NONE,
        gio::Cancellable::NONE,
    );
    GioAnswers {
        kind: file_system
            .ok()
            .and_then(|info| info.attribute_string(kind))
            .map(Into::into),
        can_write: access
            .ok()
            .filter(|info| info.has_attribute(can_write))
            .map(|info| info.boolean(can_write)),
    }
}

/// The store in the host's state folder `state`, seen from a Flatpak
/// sandbox, with `ask` telling what GIO knows of a folder.
///
/// The manifest creates the default folder, so a missing one is not
/// shared; [`GioAnswers::refusal`] tells the others that cannot keep the
/// count. Every read of the count comes here: each line is logged once.
fn shared_store(
    state: Option<PathBuf>,
    ask: impl FnOnce(&Path) -> GioAnswers,
) -> Result<SessionStore, NoFolder> {
    let folder = state.ok_or(NoFolder::Unnamed)?.join("audiovek");
    let shown = folder.display();
    let refusal = if folder.is_dir() {
        let answers = ask(&folder);
        let refusal = answers.refusal();
        if refusal.is_none() && (answers.kind.is_none() || answers.can_write.is_none()) {
            static NO_ANSWER: Once = Once::new();
            NO_ANSWER.call_once(|| {
                tracing::warn!(target: "sessions", "GIO does not tell everything about {shown} ({answers:?}); taking it as shared with the sandbox");
            });
        }
        refusal
    } else {
        Some(NoFolder::NotShared)
    };
    let Some(reason) = refusal else {
        return Ok(SessionStore::new(folder.join("session-count")));
    };
    static HINT: Once = Once::new();
    HINT.call_once(|| {
        let app =
            std::env::var("FLATPAK_ID").unwrap_or_else(|_| crate::services::APP_ID.to_owned());
        tracing::warn!(
            target: "sessions",
            "{}; share it with: flatpak override --user --filesystem='{shown}:create' {app}",
            reason.for_log()
        );
    });
    Err(reason)
}

/// The host's state folder seen from a Flatpak sandbox, from its
/// `HOST_XDG_STATE_HOME` and `HOME`: `HOST_XDG_STATE_HOME`, which
/// Flatpak sets only when the host sets `XDG_STATE_HOME`, or else
/// `~/.local/state`, the folder the manifest lets the sandbox reach.
/// A relative path is ignored, as the XDG base directory
/// specification asks; with no absolute one there is none.
fn host_state_dir(
    host_state: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    host_state
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            home.map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|home| home.join(".local/state"))
        })
}

/// How a reset goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResetState {
    /// Running: the sessions that reached the speaker so far, and
    /// whether the last opening did not reach it.
    Running { sessions: u32, waiting: bool },
    /// It ended.
    Done(Result<ResetEnd, ResetFailure>),
}

/// Why a reset stopped before the speaker switched itself off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResetFailure {
    NotAnswering,
    StillConnected,
    DidNotSwitchOff,
    Stopped,
    /// It never started: there is no folder to keep the count in.
    NoFolder(NoFolder),
    /// It never started: the count cannot be saved, with the error.
    NotWritable(String),
    Other(String),
}

impl From<ResetError> for ResetFailure {
    fn from(e: ResetError) -> Self {
        match e {
            ResetError::NotAnswering(_) => Self::NotAnswering,
            ResetError::StillConnected => Self::StillConnected,
            ResetError::DidNotSwitchOff => Self::DidNotSwitchOff,
            ResetError::Cancelled => Self::Stopped,
            other => Self::Other(other.to_string()),
        }
    }
}

static STATE: Mutex<Option<ResetState>> = Mutex::new(None);
static STOP: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicU64 = AtomicU64::new(0);

/// How many resets [`begin`] has started: a change tells the window
/// that [`state`] is about the reset it asked for.
pub fn started() -> u64 {
    STARTED.load(Ordering::Relaxed)
}

/// How the last reset goes or went; `None` before the first one.
pub fn state() -> Option<ResetState> {
    STATE.lock().ok().and_then(|s| s.clone())
}

/// Record how the reset goes.
pub fn set_state(state: ResetState) {
    if let Ok(mut s) = STATE.lock() {
        *s = Some(state);
    }
}

/// Ask the reset in progress to stop at its next pause.
pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
}

/// Start a reset: clear the request to stop. The window calls it when
/// it asks for the reset, before the device thread runs it, so that a
/// stop asked in between is heard and an earlier reset's end is not
/// shown.
pub fn begin() {
    STOP.store(false, Ordering::Relaxed);
    set_state(ResetState::Running {
        sessions: 0,
        waiting: false,
    });
    STARTED.fetch_add(1, Ordering::Relaxed);
}

/// Wait `time` in short steps, so that a request to stop is heard
/// soon; false when one came.
pub fn pause(time: Duration) -> bool {
    let step = Duration::from_millis(200);
    let mut waited = Duration::ZERO;
    while waited < time {
        if STOP.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(step.min(time - waited));
        waited += step;
    }
    !STOP.load(Ordering::Relaxed)
}

/// Run a reset on `counter`, recording how it goes; [`begin`] first.
/// `close` closes the window's own connection to the speaker, and says
/// whether it was open.
///
/// Refused before `close` without a folder for the count, or when the
/// count cannot be saved in it: the speaker would switch itself off and
/// its count would not start from zero. That it can be saved is checked
/// only here, once the user has asked for the reset, because it writes
/// to the disk (see [`SessionStore::check_writable`]).
///
/// The end counts the sessions left after the window's own one, as the
/// device page shows them: the reset counts that session as its first.
pub fn run(
    counter: &Counter,
    address: &str,
    close: impl FnOnce() -> bool,
) -> Result<ResetEnd, ResetFailure> {
    let result = reset(counter, address, close);
    set_state(ResetState::Done(result.clone()));
    result
}

/// [`run`] without recording how it ends.
fn reset(
    counter: &Counter,
    address: &str,
    close: impl FnOnce() -> bool,
) -> Result<ResetEnd, ResetFailure> {
    if let Some(reason) = counter.no_folder {
        return Err(ResetFailure::NoFolder(reason));
    }
    if let Some(store) = counter.sessions.store() {
        store
            .check_writable()
            .map_err(|e| ResetFailure::NotWritable(e.to_string()))?;
    }
    let just_closed = close();
    let mut host = WindowHost {
        address,
        sessions: 0,
    };
    counter
        .sessions
        .reset(&mut host, just_closed)
        .map(|end| after_own_session(end, just_closed))
        .map_err(ResetFailure::from)
}

/// `end` without the window's own session, when the reset counted it.
fn after_own_session(end: ResetEnd, just_closed: bool) -> ResetEnd {
    if !just_closed {
        return end;
    }
    ResetEnd {
        left: end.left.saturating_sub(1),
        predicted: end.predicted.map(|p| p.saturating_sub(1)),
        ..end
    }
}

/// A reset run from the window.
struct WindowHost<'a> {
    address: &'a str,
    sessions: u32,
}

impl ResetHost for WindowHost<'_> {
    fn session(&mut self) -> BoseResult<()> {
        BoseDevice::open(self.address).map(drop)
    }

    fn is_connected(&mut self) -> std::io::Result<bool> {
        crate::services::bluetooth::is_connected(self.address)
            .ok_or_else(|| std::io::Error::other("BlueZ is not reachable over the system bus"))
    }

    fn wait(&mut self, time: Duration) -> bool {
        pause(time)
    }

    fn report(&mut self, event: ResetEvent<'_>) {
        match event {
            ResetEvent::Session { number, no_reply } => {
                self.sessions = number;
                match no_reply {
                    Some(e) => {
                        tracing::info!(target: "sessions", "session {number}: no reply ({e})")
                    }
                    None => {
                        tracing::info!(target: "sessions", "session {number}: opened and closed")
                    }
                }
                set_state(ResetState::Running {
                    sessions: number,
                    waiting: false,
                });
            }
            ResetEvent::Unanswered { error, .. } => {
                tracing::info!(target: "sessions", "the speaker does not answer yet: {error}");
                set_state(ResetState::Running {
                    sessions: self.sessions,
                    waiting: true,
                });
            }
            ResetEvent::Store(e) => warn(e),
            _ => {}
        }
    }
}

/// Held by each test that runs a reset: they share its state.
#[cfg(test)]
pub(crate) static RESET_TEST: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sessions_left_count_the_open_channels() {
        let count = SessionCount {
            used: Some(2),
            open_places: 2,
            no_folder: None,
        };
        assert_eq!(count.left(), Some(7));
        let unknown = SessionCount {
            used: None,
            open_places: 0,
            no_folder: None,
        };
        assert_eq!(unknown.left(), None);
    }

    const SPEAKER: &str = "02:00:00:00:00:01";

    const EVERY_REASON: [NoFolder; 3] =
        [NoFolder::NotShared, NoFolder::ReadOnly, NoFolder::Unnamed];

    fn counter_in(store: Result<SessionStore, NoFolder>) -> Counter {
        let address = BdAddr::from_canonical(SPEAKER).unwrap();
        Counter::new(store, address, OpenChannels::default())
    }

    #[test]
    fn a_reset_without_a_folder_is_refused_before_it_closes_the_connection() {
        let _alone = RESET_TEST.lock().unwrap_or_else(|e| e.into_inner());
        for reason in EVERY_REASON {
            begin();
            // The sessions open after the window's connection closes.
            let refused = run(&counter_in(Err(reason)), SPEAKER, || {
                panic!("closed the connection")
            });
            assert_eq!(refused, Err(ResetFailure::NoFolder(reason)));
            // The window shows this reason, not the error's own text.
            assert_eq!(state(), Some(ResetState::Done(refused)));
        }
    }

    #[test]
    fn a_reset_that_cannot_save_is_refused_before_it_closes_the_connection() {
        let _alone = RESET_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let state = tempfile::tempdir().unwrap();
        // A file where the folder should be stops root too.
        let blocked = state.path().join("audiovek");
        std::fs::write(&blocked, "").unwrap();
        let store = SessionStore::new(blocked.join("session-count"));
        let cause = store.check_writable().unwrap_err().to_string();
        assert!(cause.contains(&blocked.display().to_string()), "{cause}");
        begin();
        let refused = run(&counter_in(Ok(store)), SPEAKER, || {
            panic!("closed the connection")
        });
        assert_eq!(refused, Err(ResetFailure::NotWritable(cause)));
        assert_eq!(super::state(), Some(ResetState::Done(refused)));
    }

    #[test]
    fn the_page_tells_an_unknown_count_from_no_folder() {
        let folder = tempfile::tempdir().unwrap();
        // The folder of the file is created when it is first written.
        let store = SessionStore::new(folder.path().join("new/session-count"));
        let unknown = counter_in(Ok(store)).count();
        assert_eq!((unknown.used, unknown.no_folder), (None, None));
        for reason in EVERY_REASON {
            let count = counter_in(Err(reason)).count();
            assert_eq!((count.used, count.no_folder), (None, Some(reason)));
        }
    }

    #[test]
    fn a_flatpak_counts_only_in_a_folder_it_shares() {
        let state = tempfile::tempdir().unwrap();
        let folder = state.path().join("audiovek");
        let missing = shared_store(Some(state.path().to_owned()), |_| {
            panic!("asked about a missing folder")
        });
        assert_eq!(missing.unwrap_err(), NoFolder::NotShared);
        let unnamed = shared_store(None, |_| panic!("asked about no folder"));
        assert_eq!(unnamed.unwrap_err(), NoFolder::Unnamed);

        std::fs::create_dir(&folder).unwrap();
        let (ext4, tmpfs) = (Some("ext3/ext4"), Some("tmpfs"));
        let (yes, no) = (Some(true), Some(false));
        let shared = Ok(folder.join("session-count"));
        let not_shared = Err(NoFolder::NotShared);
        let read_only = Err(NoFolder::ReadOnly);
        for (case, kind, can_write, expected) in [
            // Measured in the sandbox of Flatpak 1.18.6 with GIO 2.90.2;
            // "home" is the whole home folder, on the same disk.
            ("shared", ext4, yes, &shared),
            ("taken away, home shared or not", tmpfs, yes, &not_shared),
            ("read-only", ext4, no, &read_only),
            ("read-only, home shared", ext4, no, &read_only),
            ("read-only, home read-only", ext4, no, &read_only),
            ("shared, home read-only", ext4, yes, &shared),
            // Not measured.
            ("a read-only tmpfs", tmpfs, no, &not_shared),
            ("a tmpfs, access unknown", tmpfs, None, &not_shared),
            ("type unknown", None, yes, &shared),
            ("type unknown, read-only", None, no, &read_only),
            ("access unknown", ext4, None, &shared),
            ("both unknown", None, None, &shared),
        ] {
            let store = shared_store(Some(state.path().to_owned()), |asked| {
                assert_eq!(asked, folder, "{case}");
                GioAnswers {
                    kind: kind.map(Into::into),
                    can_write,
                }
            });
            assert_eq!(&store.map(|s| s.path().to_owned()), expected, "{case}");
        }
    }

    #[test]
    fn gio_tells_the_file_system_of_a_folder() {
        assert_eq!(ask_gio(Path::new("/proc")).kind.as_deref(), Some("proc"));
        let folder = tempfile::tempdir().unwrap();
        let missing = ask_gio(&folder.path().join("missing"));
        assert_eq!((missing.kind, missing.can_write), (None, None));
    }

    #[test]
    fn gio_tells_whether_a_folder_can_be_written() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let set_mode = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(folder.path(), mode).unwrap();
        };
        let told_and_true = [0o755, 0o555].map(|mode| {
            set_mode(mode);
            let told = ask_gio(folder.path()).can_write;
            // Root can write in both.
            let file = folder.path().join(format!("{mode:o}"));
            (told, Some(std::fs::write(file, "").is_ok()))
        });
        // Before any check fails, so that the folder can be removed.
        set_mode(0o755);
        let [writable, read_only] = told_and_true;
        assert_eq!(writable, (Some(true), Some(true)));
        assert_eq!(read_only.0, read_only.1);
    }

    #[test]
    fn the_log_names_each_reason() {
        let [not_shared, read_only, unnamed] = EVERY_REASON.map(NoFolder::for_log);
        assert!(not_shared.contains("not shared"));
        assert!(read_only.contains("read-only"));
        // Only true when the environment names no folder.
        assert_eq!(unnamed, "no state folder");
    }

    #[test]
    fn the_flatpak_state_folder_needs_an_absolute_path() {
        let dir = |host: Option<&str>, home: Option<&str>| {
            host_state_dir(host.map(Into::into), home.map(Into::into))
        };
        assert_eq!(
            dir(Some("/srv/state"), Some("/home/u")),
            Some(PathBuf::from("/srv/state"))
        );
        assert_eq!(
            dir(Some("state"), Some("/home/u")),
            Some(PathBuf::from("/home/u/.local/state"))
        );
        assert_eq!(
            dir(None, Some("/home/u")),
            Some(PathBuf::from("/home/u/.local/state"))
        );
        assert_eq!(dir(Some("state"), Some("home/u")), None);
        assert_eq!(dir(None, None), None);
    }

    #[test]
    fn a_stopped_reset_says_so() {
        assert_eq!(
            ResetFailure::from(ResetError::Cancelled),
            ResetFailure::Stopped
        );
    }

    #[test]
    fn the_end_leaves_out_the_window_s_own_session() {
        let end = ResetEnd {
            left: 3,
            predicted: Some(3),
            saved: true,
        };
        // The window's session was the reset's first: the page said 2.
        assert_eq!(
            after_own_session(end, true),
            ResetEnd {
                left: 2,
                predicted: Some(2),
                saved: true
            }
        );
        assert_eq!(after_own_session(end, false), end);
        // Whether the count was saved stays as it was.
        let not_saved = ResetEnd {
            saved: false,
            ..end
        };
        assert!(!after_own_session(not_saved, true).saved);
        // Its own closing switched the speaker off.
        let first = ResetEnd {
            left: 0,
            predicted: None,
            saved: true,
        };
        assert_eq!(after_own_session(first, true), first);
    }
}
