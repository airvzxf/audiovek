//! The session count of a SoundLink Color II in the CLI.
//!
//! Every command opens and closes one connection, a session, and a
//! SoundLink Color II switches itself off after about 9 of them (see
//! [`audiovek::session_count`]). Before a command the CLI says how many
//! sessions are left, and it refuses the one that would switch the
//! speaker off unless `--force` is given. `--sessions` prints the count
//! without connecting, and `--reset-sessions` opens sessions until the
//! speaker switches itself off, so that its count starts from zero.

use std::io::{BufRead, IsTerminal, Write};
use std::time::Duration;

use anyhow::{bail, Result};
use audiovek::session_count::{
    sessions_left, OpenChannels, OpenError, ResetEvent, ResetHost, SessionCounter, SessionStore,
    PLACES, RESET_MAX_SESSIONS, RESET_RETRY,
};
use audiovek::{BdAddr, BoseDevice, BoseError, BoseResult};

use crate::bluez;

/// What the count means, printed with it.
pub const LEGEND: &str = "A SoundLink Color II switches itself off after about 9 sessions: one \
each time an audiovek command, the AudioVek app or the phone's Bose Connect app opens its \
controls. Switching it off with its button does not reset the count; only that switch-off \
does, and it then has to be put on charge to power on again.";

/// Why [`SessionStore::open_default`] found no folder for the count.
#[cfg(windows)]
const NO_STATE_FOLDER: &str = "LOCALAPPDATA is not set";
#[cfg(target_os = "macos")]
const NO_STATE_FOLDER: &str = "HOME is not set";
#[cfg(not(any(windows, target_os = "macos")))]
const NO_STATE_FOLDER: &str = "neither XDG_STATE_HOME nor HOME is set";

/// The session count of one SoundLink Color II.
pub struct Counter {
    counter: SessionCounter,
    /// The address as the user wrote it.
    text: String,
    /// `--force`: open the session that switches the speaker off.
    force: bool,
}

impl Counter {
    /// The counter of the device at `address`, or `None` when BlueZ
    /// does not list it as a SoundLink Color II. Reads BlueZ only.
    ///
    /// Without BlueZ nothing tells which device is a SoundLink Color II
    /// or which of its channels are open: the device has a counter only
    /// when `asked` (`--sessions`), and that counter leaves the open
    /// channels out.
    pub fn for_device(address: &str, asked: bool) -> Option<Self> {
        let parsed = BdAddr::from_canonical(address)?;
        let open = if !bluez::AVAILABLE {
            if !asked {
                return None;
            }
            eprintln!(
                "warning: without BlueZ, which runs only on Linux, AudioVek cannot tell whether \
                 {address} is a SoundLink Color II, so it does not count the sessions of the \
                 commands run here, nor the channels open on the speaker: a count shown here can \
                 say more sessions are left than there are"
            );
            OpenChannels::default()
        } else {
            match bluez::soundlink_color_ii_channels(address) {
                Ok(Some(open)) => open,
                Ok(None) => return None,
                Err(e) => {
                    eprintln!(
                        "warning: BlueZ cannot tell whether {address} is a SoundLink Color II, \
                         so its sessions are not counted: {e:#}"
                    );
                    return None;
                }
            }
        };
        let store = SessionStore::open_default();
        if store.is_none() {
            eprintln!("warning: {NO_STATE_FOLDER}: sessions are not counted");
        }
        Some(Self {
            counter: SessionCounter::new(store, parsed, open),
            text: address.to_string(),
            force: false,
        })
    }

    /// Path of the count file, for warnings.
    fn path(&self) -> String {
        self.counter
            .store()
            .map(|s| s.path().display().to_string())
            .unwrap_or_default()
    }

    /// Places used, or `None` when the count is unknown.
    fn used(&self) -> Option<u32> {
        self.counter.used().unwrap_or_else(|e| {
            eprintln!(
                "warning: cannot read the session count in {}: {e}",
                self.path()
            );
            None
        })
    }

    /// Sessions left, or `None` when the count is unknown.
    fn left(&self) -> Option<u32> {
        self.used()
            .map(|used| sessions_left(used, self.counter.open_channels()))
    }

    /// Before a command's session: refuse it when the count says it
    /// switches the speaker off, unless `force`, and otherwise say what
    /// is left after it.
    pub fn check(&mut self, force: bool) -> Result<()> {
        self.force = force;
        eprintln!("{}", self.notice()?);
        Ok(())
    }

    /// What [`Counter::check`] prints, or the error that refuses the
    /// command.
    fn notice(&self) -> Result<String> {
        Ok(match self.left() {
            None if self.counter.store().is_none() => format!(
                "note: {LEGEND} Its count stays unknown here: there is no folder to keep it in."
            ),
            None => format!(
                "note: {LEGEND} Its count is unknown here: `audiovek {} --reset-sessions` \
                 starts it from zero.",
                self.text
            ),
            Some(0) if !self.force => bail!(
                "this SoundLink Color II has no sessions left: the next one switches it off, and \
                 it then has to be put on charge to power on again. Give --force to run the \
                 command anyway. See `--sessions`."
            ),
            Some(0) => "warning: --force: this session will probably switch the speaker off; the \
                        count shows no sessions left until `--reset-sessions`"
                .to_string(),
            Some(left) => format!(
                "note: after this command, this SoundLink Color II has at most {} sessions left \
                 before it switches itself off.",
                left - 1
            ),
        })
    }

    /// Run `open` and count its session (see [`SessionCounter::open`]).
    /// Refuses, without `--force`, when the count says the session
    /// switches the speaker off.
    pub fn open<T>(&self, open: impl FnOnce() -> BoseResult<T>) -> BoseResult<T> {
        let path = self.path();
        self.counter
            .open(!self.force, open, |e| {
                eprintln!("warning: cannot update the session count in {path}: {e}")
            })
            .map_err(|e| match e {
                OpenError::Device(e) => e,
                OpenError::NoSessionsLeft => BoseError::InvalidArgument(
                    "this SoundLink Color II has no sessions left: the next one switches it off \
                     (see --sessions; --force opens it anyway)"
                        .to_string(),
                ),
            })
    }

    /// `--sessions`: print the count.
    pub fn print(&self) {
        let open = self.counter.open_channels();
        match self.used() {
            Some(used) => println!(
                "Sessions left: at most {} before it switches itself off ({used} of {PLACES} \
                 places used, {} taken by open channels)",
                sessions_left(used, open),
                open.places()
            ),
            None => println!("{}", self.unknown_count(bluez::AVAILABLE)),
        }
        println!("{LEGEND}");
    }

    /// What `--sessions` prints when the count is unknown. It names
    /// `--reset-sessions` only where that works: `with_bluez` and with a
    /// folder to keep the count in.
    fn unknown_count(&self, with_bluez: bool) -> String {
        if !with_bluez {
            "Sessions left: unknown; this command counts them only on Linux".to_string()
        } else if self.counter.store().is_none() {
            "Sessions left: unknown; there is no folder to keep the count in".to_string()
        } else {
            format!(
                "Sessions left: unknown; `audiovek {} --reset-sessions` starts the count from zero",
                self.text
            )
        }
    }

    /// `--reset-sessions`: open sessions until the speaker switches
    /// itself off, then start its count from zero (see
    /// [`SessionCounter::reset`]). Refused, before it asks, when the
    /// count cannot be saved (no folder for it, or one that cannot be
    /// written): the speaker would switch off for nothing.
    pub fn reset<F>(&self, yes: bool, open: F) -> Result<()>
    where
        F: Fn() -> BoseResult<BoseDevice>,
    {
        let Some(store) = self.counter.store() else {
            bail!(
                "--reset-sessions has no folder to keep the count in, because {NO_STATE_FOLDER}: \
                 the speaker would switch itself off and its count would stay unknown here"
            );
        };
        if let Err(e) = store.check_writable() {
            bail!(
                "--reset-sessions cannot save the session count in {} ({e}): the speaker would \
                 switch itself off and its count would not start from zero here",
                self.path()
            );
        }
        self.confirm(yes)?;
        let mut host = CliHost {
            open,
            address: &self.text,
            path: self.path(),
        };
        let end = self.counter.reset(&mut host, false)?;
        let predicted = match end.predicted {
            Some(p) => format!(" (the count here said at most {p})"),
            None => String::new(),
        };
        println!(
            "The speaker switched itself off: it had {} sessions left{predicted}.",
            end.left
        );
        println!(
            "Put it on charge and switch it on with its button: its count starts from zero, at \
             most {} sessions.",
            sessions_left(0, OpenChannels::default())
        );
        Ok(())
    }

    /// Ask before `--reset-sessions` switches the speaker off, unless
    /// `yes`.
    fn confirm(&self, yes: bool) -> Result<()> {
        if yes {
            return Ok(());
        }
        let stdin = std::io::stdin();
        if !stdin.is_terminal() {
            bail!("--reset-sessions switches the speaker off: confirm it with --yes");
        }
        eprint!(
            "This opens sessions on the SoundLink Color II at {} until it switches itself off \
             (it gives up after {RESET_MAX_SESSIONS}), so that its count starts from zero. It then has to \
             be put on charge and switched on with its button. Continue? [y/N] ",
            self.text
        );
        std::io::stderr().flush()?;
        let mut answer = String::new();
        stdin.lock().read_line(&mut answer)?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            bail!("cancelled; nothing was sent");
        }
        Ok(())
    }
}

/// `--reset-sessions` on a terminal.
struct CliHost<'a, F> {
    open: F,
    address: &'a str,
    path: String,
}

impl<F> ResetHost for CliHost<'_, F>
where
    F: Fn() -> BoseResult<BoseDevice>,
{
    fn session(&mut self) -> BoseResult<()> {
        (self.open)().map(drop)
    }

    fn is_connected(&mut self) -> std::io::Result<bool> {
        bluez::is_connected(self.address).map_err(|e| std::io::Error::other(format!("{e:#}")))
    }

    fn wait(&mut self, pause: Duration) -> bool {
        std::thread::sleep(pause);
        true
    }

    fn report(&mut self, event: ResetEvent<'_>) {
        match event {
            ResetEvent::Session {
                number,
                no_reply: None,
            } => eprintln!("session {number}: opened and closed"),
            ResetEvent::Session {
                number,
                no_reply: Some(e),
            } => eprintln!("session {number}: no reply ({e})"),
            ResetEvent::Unanswered {
                error,
                still_connected,
            } => {
                let still = if still_connected {
                    ", although BlueZ still reports it connected"
                } else {
                    ""
                };
                eprintln!(
                    "the speaker does not answer yet ({error}){still}; trying again in {} s",
                    RESET_RETRY.as_secs()
                );
            }
            ResetEvent::Store(e) => eprintln!(
                "warning: cannot update the session count in {}: {e}",
                self.path
            ),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    use audiovek::session_count::ResetError;

    use super::*;

    const ADDRESS: &str = "AA:BB:CC:DD:EE:FF";

    /// Places used with one session left, and with none.
    const ONE_LEFT: u32 = PLACES - 2;
    const NONE_LEFT: u32 = PLACES - 1;

    /// A new folder in the system's temporary folder, deleted at the
    /// end of the test. Creating it fails when it already exists, so a
    /// test never deletes a folder it did not make.
    struct TempFolder(PathBuf);

    impl TempFolder {
        fn new(name: &str) -> Self {
            // The time tells it from one a killed test left behind with the
            // same process id.
            let now = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_nanos();
            let folder = std::env::temp_dir().join(format!(
                "audiovek-cli-sessions-{}-{now}-{name}",
                std::process::id()
            ));
            std::fs::create_dir(&folder).unwrap();
            Self(folder)
        }

        /// A store in this folder, never the user's own.
        fn store(&self) -> SessionStore {
            SessionStore::new(self.0.join("session-count"))
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The counter of the speaker at [`ADDRESS`], as
    /// [`Counter::for_device`] builds it but without BlueZ.
    fn counter(store: Option<SessionStore>, open: OpenChannels) -> Counter {
        let address = BdAddr::from_canonical(ADDRESS).unwrap();
        Counter {
            counter: SessionCounter::new(store, address, open),
            text: ADDRESS.to_string(),
            force: false,
        }
    }

    /// The same, with nothing open on the speaker and `used` places
    /// used in a store in `folder`.
    fn counter_with(folder: &TempFolder, used: u32) -> Counter {
        let counter = counter(Some(folder.store()), OpenChannels::default());
        set_used(&counter, used);
        counter
    }

    fn set_used(counter: &Counter, used: u32) {
        let store = counter.counter.store().unwrap();
        store
            .update(counter.counter.address(), |_| Some(used))
            .unwrap();
    }

    /// An error of an opening that never reached the speaker.
    fn unreachable_speaker() -> BoseError {
        BoseError::Unreachable {
            address: ADDRESS.to_string(),
        }
    }

    #[test]
    fn a_command_passes_while_sessions_are_left() {
        let folder = TempFolder::new("left");
        let mut counter = counter_with(&folder, 0);
        counter.check(false).unwrap();
        assert!(counter
            .notice()
            .unwrap()
            .contains("at most 8 sessions left"));

        set_used(&counter, ONE_LEFT);
        counter.check(false).unwrap();
        assert!(counter
            .notice()
            .unwrap()
            .contains("at most 0 sessions left"));
        // Checking counts nothing: only the opening does.
        assert_eq!(counter.used(), Some(ONE_LEFT));
    }

    #[test]
    fn a_command_with_no_sessions_left_is_refused() {
        let folder = TempFolder::new("refused");
        let mut counter = counter_with(&folder, NONE_LEFT);
        let error = counter.check(false).unwrap_err().to_string();
        assert!(error.contains("no sessions left"), "{error}");
        assert!(error.contains("--force"), "{error}");

        // Nor does it open a session if it gets that far.
        let result = counter.open(|| -> BoseResult<()> { panic!("opened a session") });
        assert!(matches!(result, Err(BoseError::InvalidArgument(_))));
        assert_eq!(counter.used(), Some(NONE_LEFT));
    }

    #[test]
    fn channels_open_on_the_speaker_can_take_its_last_session() {
        let folder = TempFolder::new("channels");
        let mut nothing_open = counter_with(&folder, ONE_LEFT);
        nothing_open.check(false).unwrap();

        let remote_control = OpenChannels {
            remote_control: true,
            ..OpenChannels::default()
        };
        let mut counter = counter(Some(folder.store()), remote_control);
        counter.check(false).unwrap_err();
        let result = counter.open(|| -> BoseResult<()> { panic!("opened a session") });
        assert!(matches!(result, Err(BoseError::InvalidArgument(_))));
        counter.check(true).unwrap();
        counter.open(|| Ok(())).unwrap();
    }

    #[test]
    fn force_runs_the_command_that_switches_the_speaker_off() {
        let folder = TempFolder::new("force");
        let mut counter = counter_with(&folder, NONE_LEFT);
        counter.check(true).unwrap();
        let notice = counter.notice().unwrap();
        assert!(notice.starts_with("warning: --force"), "{notice}");

        assert_eq!(counter.open(|| Ok("opened")).unwrap(), "opened");
        assert_eq!(counter.used(), Some(NONE_LEFT + 2));

        // The next command, with a counter of its own, needs it again.
        let mut next = self::counter(Some(folder.store()), OpenChannels::default());
        next.check(false).unwrap_err();
    }

    #[test]
    fn force_changes_nothing_while_sessions_are_left() {
        let folder = TempFolder::new("force-left");
        let mut counter = counter_with(&folder, 0);
        counter.check(false).unwrap();
        let notice = counter.notice().unwrap();
        counter.check(true).unwrap();
        assert_eq!(counter.notice().unwrap(), notice);
    }

    #[test]
    fn a_command_passes_when_the_count_is_unknown() {
        let folder = TempFolder::new("unknown");
        // The file lists another speaker, already at its limit.
        let other = BdAddr::from_canonical("11:22:33:44:55:66").unwrap();
        let store = folder.store();
        store.update(other, |_| Some(NONE_LEFT)).unwrap();

        let mut counter = counter(Some(store), OpenChannels::default());
        for force in [false, true] {
            counter.check(force).unwrap();
            let notice = counter.notice().unwrap();
            assert!(notice.contains("Its count is unknown"), "{notice}");
            assert!(
                notice.contains("`audiovek AA:BB:CC:DD:EE:FF --reset-sessions`"),
                "{notice}"
            );
            counter.open(|| Ok(())).unwrap();
            // A session does not make it known: the ones before it still
            // are not.
            assert_eq!(counter.used(), None);
        }
        assert_eq!(folder.store().used(other).unwrap(), Some(NONE_LEFT));
    }

    #[test]
    fn a_command_passes_without_a_folder_for_the_count() {
        let mut counter = counter(None, OpenChannels::default());
        for force in [false, true] {
            counter.check(force).unwrap();
            let notice = counter.notice().unwrap();
            assert!(notice.contains(LEGEND), "{notice}");
            assert!(notice.contains("unknown here"), "{notice}");
            assert!(notice.contains("no folder"), "{notice}");
            // A reset would leave the count unknown.
            assert!(!notice.contains("--reset-sessions"), "{notice}");
            counter.open(|| Ok(())).unwrap();
            assert_eq!(counter.used(), None);
        }
    }

    #[test]
    fn a_reset_without_a_folder_for_the_count_is_refused() {
        let counter = counter(None, OpenChannels::default());
        // Without --yes too: it is refused before asking.
        for yes in [false, true] {
            let error = counter
                .reset(yes, || panic!("opened a session"))
                .unwrap_err()
                .to_string();
            assert!(error.contains("no folder"), "{error}");
            assert!(error.contains(NO_STATE_FOLDER), "{error}");
        }
    }

    /// Check that `counter` refuses a reset before asking and before
    /// opening a session, and that the error names the count file, the
    /// `blocked` path and the `cause`.
    fn assert_reset_refused(counter: &Counter, blocked: &Path, cause: &std::io::Error) {
        // Without --yes too: it is refused before asking.
        for yes in [false, true] {
            let error = counter
                .reset(yes, || panic!("opened a session"))
                .unwrap_err()
                .to_string();
            assert!(error.contains(&counter.path()), "{error}");
            let reason = format!("{}: {cause}", blocked.display());
            assert!(error.contains(&reason), "{error}");
        }
    }

    // What these two tests put in the way stops root too, and on every
    // system, unlike the permissions of a folder.

    #[test]
    fn a_reset_that_cannot_create_the_folder_of_the_count_is_refused() {
        let folder = TempFolder::new("no-folder");
        // A file where the folder should be: a write fails at its start.
        let blocked = folder.0.join("audiovek");
        std::fs::write(&blocked, "").unwrap();
        let cause = std::fs::create_dir(&blocked).unwrap_err();
        let store = SessionStore::new(blocked.join("session-count"));
        assert_reset_refused(
            &counter(Some(store), OpenChannels::default()),
            &blocked,
            &cause,
        );
    }

    #[test]
    fn a_reset_that_cannot_write_the_count_is_refused() {
        let folder = TempFolder::new("no-temporary");
        let counter = counter_with(&folder, ONE_LEFT);
        // A folder where the temporary file should be: a write fails
        // once it has the lock and has read the count.
        let blocked = folder.0.join("session-count.tmp");
        std::fs::create_dir(&blocked).unwrap();
        let cause = std::fs::File::create(&blocked).unwrap_err();
        assert_reset_refused(&counter, &blocked, &cause);
        assert_eq!(counter.used(), Some(ONE_LEFT));
    }

    #[test]
    fn a_reset_that_can_write_the_count_opens_sessions() {
        let folder = TempFolder::new("can-write");
        let existing = counter_with(&folder, ONE_LEFT);
        // The first write creates the folders that are missing.
        let store = SessionStore::new(folder.0.join("state/audiovek/session-count"));
        let missing = counter(Some(store), OpenChannels::default());

        for (counter, used) in [(existing, Some(ONE_LEFT)), (missing, None)] {
            let opened = Cell::new(0);
            // An error that ends the reset at its first session.
            let error = counter
                .reset(true, || {
                    opened.set(opened.get() + 1);
                    Err(BoseError::SocketOpen(std::io::ErrorKind::Other.into()))
                })
                .unwrap_err();
            assert!(
                matches!(error.downcast_ref(), Some(ResetError::Open(_))),
                "{error}"
            );
            assert_eq!(opened.get(), 1);
            assert_eq!(counter.used(), used);
            assert!(counter.counter.store().unwrap().path().is_file());
        }
    }

    #[test]
    fn a_count_that_cannot_be_read_is_unknown() {
        let folder = TempFolder::new("unreadable");
        let store = folder.store();
        // A folder where the file should be.
        std::fs::create_dir(store.path()).unwrap();
        let mut counter = counter(Some(store), OpenChannels::default());
        counter.counter.used().unwrap_err();
        assert_eq!(counter.used(), None);
        counter.check(false).unwrap();
        let notice = counter.notice().unwrap();
        assert!(notice.contains("Its count is unknown"), "{notice}");
        assert!(notice.contains("--reset-sessions"), "{notice}");
        counter.open(|| Ok(())).unwrap();
    }

    #[test]
    fn the_last_session_taken_after_the_check_is_refused() {
        let folder = TempFolder::new("taken");
        let mut counter = counter_with(&folder, ONE_LEFT);
        counter.check(false).unwrap();
        // Another program opens it in between.
        set_used(&counter, ONE_LEFT + 2);

        let opened = Cell::new(false);
        let result = counter.open(|| {
            opened.set(true);
            Ok(())
        });
        assert!(matches!(result, Err(BoseError::InvalidArgument(_))));
        assert!(!opened.get());
        assert_eq!(counter.used(), Some(ONE_LEFT + 2));
    }

    #[test]
    fn a_session_counts_unless_it_never_reached_the_speaker() {
        let folder = TempFolder::new("counts");
        let mut counter = counter_with(&folder, 0);
        counter.check(false).unwrap();

        // Counted before the connection exists.
        counter
            .open(|| {
                assert_eq!(counter.used(), Some(2));
                Ok(())
            })
            .unwrap();
        assert_eq!(counter.used(), Some(2));

        let result = counter.open(|| -> BoseResult<()> { Err(unreachable_speaker()) });
        assert!(matches!(result, Err(BoseError::Unreachable { .. })));
        assert_eq!(counter.used(), Some(2));

        let result = counter.open(|| -> BoseResult<()> { Err(BoseError::InitFailed) });
        assert!(matches!(result, Err(BoseError::InitFailed)));
        assert_eq!(counter.used(), Some(4));
    }

    #[test]
    fn an_unknown_count_names_the_reset_only_where_it_works() {
        let folder = TempFolder::new("names-reset");
        let with_folder = counter(Some(folder.store()), OpenChannels::default());
        assert!(with_folder
            .unknown_count(true)
            .contains("`audiovek AA:BB:CC:DD:EE:FF --reset-sessions`"));
        assert!(!with_folder
            .unknown_count(false)
            .contains("--reset-sessions"));

        let without_folder = counter(None, OpenChannels::default());
        for (with_bluez, reason) in [(false, "only on Linux"), (true, "no folder")] {
            let text = without_folder.unknown_count(with_bluez);
            assert!(text.contains(reason), "{text}");
            assert!(!text.contains("--reset-sessions"), "{text}");
        }
    }
}
