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

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use audiovek::session_count::{
    sessions_left, JoinCounter, OpenChannels, ResetEnd, ResetError, ResetEvent, ResetHost,
    SessionCounter, SessionStore,
};
use audiovek::{BdAddr, BoseDevice, BoseResult};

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
    /// The environment names none.
    Unnamed,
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
pub fn counter(address: &str) -> Option<Counter> {
    let parsed = BdAddr::from_canonical(address)?;
    let open = crate::services::bluetooth::soundlink_color_ii_channels(address)??;
    let store = store();
    if store.is_err() {
        tracing::warn!(target: "sessions", "no state folder: sessions are not counted");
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
/// from the tool's. The manifest creates the default folder, so a
/// missing folder is one the sandbox does not share, and then nothing
/// is counted. Outside a sandbox the folder is created when the count
/// is first written.
fn store() -> Result<SessionStore, NoFolder> {
    if crate::services::sandbox::is_flatpak() {
        shared_store(host_state_dir(
            std::env::var_os("HOST_XDG_STATE_HOME"),
            std::env::var_os("HOME"),
        ))
    } else {
        SessionStore::open_default().ok_or(NoFolder::Unnamed)
    }
}

/// The store in the host's state folder `state`, seen from a Flatpak
/// sandbox.
fn shared_store(state: Option<std::path::PathBuf>) -> Result<SessionStore, NoFolder> {
    let folder = state.ok_or(NoFolder::Unnamed)?.join("audiovek");
    if !folder.is_dir() {
        static HINT: std::sync::Once = std::sync::Once::new();
        HINT.call_once(|| {
            let app = std::env::var("FLATPAK_ID")
                .unwrap_or_else(|_| crate::services::APP_ID.to_owned());
            tracing::warn!(
                target: "sessions",
                "{0} is not shared with the sandbox; share it with: flatpak override --user --filesystem='{0}:create' {app}",
                folder.display()
            );
        });
        return Err(NoFolder::NotShared);
    }
    Ok(SessionStore::new(folder.join("session-count")))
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
) -> Option<std::path::PathBuf> {
    host_state
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            home.map(std::path::PathBuf::from)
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
/// Refused without a folder for the count, before `close`: the speaker
/// would switch itself off and its count would stay unknown.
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

    fn counter_in(store: Result<SessionStore, NoFolder>) -> Counter {
        let address = BdAddr::from_canonical(SPEAKER).unwrap();
        Counter::new(store, address, OpenChannels::default())
    }

    #[test]
    fn a_reset_without_a_folder_is_refused_before_it_closes_the_connection() {
        let _alone = RESET_TEST.lock().unwrap_or_else(|e| e.into_inner());
        for reason in [NoFolder::NotShared, NoFolder::Unnamed] {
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
    fn the_page_tells_an_unknown_count_from_no_folder() {
        let folder = tempfile::tempdir().unwrap();
        // The folder of the file is created when it is first written.
        let store = SessionStore::new(folder.path().join("new/session-count"));
        let unknown = counter_in(Ok(store)).count();
        assert_eq!((unknown.used, unknown.no_folder), (None, None));
        for reason in [NoFolder::NotShared, NoFolder::Unnamed] {
            let count = counter_in(Err(reason)).count();
            assert_eq!((count.used, count.no_folder), (None, Some(reason)));
        }
    }

    #[test]
    fn a_flatpak_counts_only_in_a_folder_it_shares() {
        let state = tempfile::tempdir().unwrap();
        let store = || shared_store(Some(state.path().to_owned()));
        assert_eq!(store().unwrap_err(), NoFolder::NotShared);
        std::fs::create_dir(state.path().join("audiovek")).unwrap();
        assert_eq!(
            store().unwrap().path(),
            state.path().join("audiovek/session-count")
        );
        assert_eq!(shared_store(None).unwrap_err(), NoFolder::Unnamed);
    }

    #[test]
    fn the_flatpak_state_folder_needs_an_absolute_path() {
        use std::path::PathBuf;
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
        };
        // The window's session was the reset's first: the page said 2.
        assert_eq!(
            after_own_session(end, true),
            ResetEnd {
                left: 2,
                predicted: Some(2)
            }
        );
        assert_eq!(after_own_session(end, false), end);
        // Its own closing switched the speaker off.
        let first = ResetEnd {
            left: 0,
            predicted: None,
        };
        assert_eq!(after_own_session(first, true), first);
    }
}
