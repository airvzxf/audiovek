//! The session count of a SoundLink Color II in the CLI.
//!
//! Every command opens and closes one connection, a session, and a
//! SoundLink Color II switches itself off after about 9 of them (see
//! [`audiovek::session_count`]). Before a command the CLI says how many
//! sessions are left, and it refuses the one that would switch the
//! speaker off unless `--force` is given. `--sessions` prints the count
//! without connecting, and `--reset-sessions` opens sessions until the
//! speaker switches itself off, so that its count starts from zero.
//!
//! `--party-join` takes places on both speakers: [`Join`] counts them
//! and refuses the join that would leave one without, also unless
//! `--force` is given.

use std::io::{BufRead, IsTerminal, Write};
use std::sync::Once;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use audiovek::session_count::{
    sessions_left, BeforeJoin, JoinCounter, JoinError, OpenChannels, OpenError, ResetEnd,
    ResetEvent, ResetHost, SessionCounter, SessionStore, SpeakerCount, PLACES, PLACES_KEPT_BY_JOIN,
    PLACES_PER_JOIN, RESET_MAX_SESSIONS, RESET_RETRY, SPARE_PLACES,
};
use audiovek::{BdAddr, BoseDevice, BoseError, BoseResult, PartyMode};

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
    /// The command joins another speaker, which takes places too.
    joins: bool,
}

impl Counter {
    /// The counter of the device at `address`, or `None` when BlueZ
    /// does not list it as a SoundLink Color II. Reads BlueZ only.
    ///
    /// Without BlueZ nothing tells which device is a SoundLink Color II
    /// or which of its channels are open: the device has a counter only
    /// when `asked` (`--sessions`), and that counter leaves the open
    /// channels out.
    ///
    /// A join or a separation calls it for each speaker: that there is
    /// no folder for the count is said once per command.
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
            static NOT_COUNTED: Once = Once::new();
            NOT_COUNTED.call_once(|| {
                eprintln!("warning: {NO_STATE_FOLDER}: sessions are not counted");
            });
        }
        Some(Self {
            counter: SessionCounter::new(store, parsed, open),
            text: address.to_string(),
            force: false,
            joins: false,
        })
    }

    /// Path of the count file, for warnings.
    fn path(&self) -> String {
        self.counter
            .store()
            .map(|s| s.path().display().to_string())
            .unwrap_or_default()
    }

    /// Places used, with what is known of the joins, or `None` when the
    /// count is unknown.
    fn count(&self) -> Option<SpeakerCount> {
        self.counter.count().unwrap_or_else(|e| {
            eprintln!(
                "warning: cannot read the session count in {}: {e}",
                self.path()
            );
            None
        })
    }

    /// Say that the count could not be updated.
    fn warn(&self, error: &std::io::Error) {
        eprintln!(
            "warning: cannot update the session count in {}: {error}",
            self.path()
        );
    }

    /// Before a command's session: refuse it when the count says it
    /// switches the speaker off, unless `force`, and otherwise say what
    /// is left after it.
    pub fn check(&mut self, force: bool) -> Result<()> {
        self.force = force;
        eprintln!("{}", self.notice()?);
        Ok(())
    }

    /// The command joins another speaker: what [`Counter::check`] says is
    /// left leaves the places of the join out.
    pub fn will_join(&mut self) {
        self.joins = true;
    }

    /// What [`Counter::check`] prints, or the error that refuses the
    /// command.
    fn notice(&self) -> Result<String> {
        let open = self.counter.open_channels();
        let count = self.count();
        Ok(match count.map(|count| sessions_left(count.used, open)) {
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
            Some(left) => {
                let left = match count.filter(|_| self.joins) {
                    Some(count) => sessions_left(count.used + count.places_of_a_join(), open),
                    None => left,
                };
                format!(
                    "note: after this command, this SoundLink Color II has at most {} sessions \
                     left before it switches itself off.",
                    left.saturating_sub(1)
                )
            }
        })
    }

    /// Run `open` and count its session (see [`SessionCounter::open`]).
    /// Refuses, without `--force`, when the count says the session
    /// switches the speaker off.
    pub fn open<T>(&self, open: impl FnOnce() -> BoseResult<T>) -> BoseResult<T> {
        self.counter
            .open(!self.force, open, |e| self.warn(e))
            .map_err(|e| match e {
                OpenError::Device(e) => e,
                OpenError::NoSessionsLeft => BoseError::InvalidArgument(
                    "this SoundLink Color II has no sessions left: the next one switches it off \
                     (see --sessions; --force opens it anyway)"
                        .to_string(),
                ),
            })
    }

    /// Read the party mode with `read`, and correct the count with the
    /// answer (see [`SessionCounter::read_mode`]).
    pub fn read_mode(&self, read: impl FnOnce() -> BoseResult<PartyMode>) -> BoseResult<PartyMode> {
        self.counter.read_mode(false, read, |e| self.warn(e))
    }

    /// `--sessions`: print the count.
    pub fn print(&self) {
        match self.count() {
            Some(count) => println!("{}", self.known_count(count)),
            None => println!("{}", self.unknown_count(bluez::AVAILABLE)),
        }
        println!("{LEGEND}");
    }

    /// What `--sessions` prints when the count is known.
    fn known_count(&self, count: SpeakerCount) -> String {
        let open = self.counter.open_channels();
        let used = count.used;
        let mut text = format!(
            "Sessions left: at most {} before it switches itself off ({used} of {PLACES} \
             places used, {} taken by open channels)",
            sessions_left(used, open),
            open.places()
        );
        if count.joined {
            text.push_str(&format!(
                "\nA join with another speaker (party mode) takes {PLACES_PER_JOIN} of the places \
                 used: {} of them come back once the speakers are separated or `--party-mode \
                 status` reads \"off\".",
                PLACES_PER_JOIN - PLACES_KEPT_BY_JOIN
            ));
            if count.spare {
                text.push_str(&format!(
                    " {SPARE_PLACES} more is a spare place, counted once with the first join."
                ));
            }
        }
        text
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
    /// written): the speaker would switch off for nothing. It also fails
    /// when only the last save does, once the speaker is off.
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
        let (switched_off, next) = self.after_reset(end);
        println!("{switched_off}");
        println!("{}", next?);
        Ok(())
    }

    /// What `--reset-sessions` says once the speaker has switched itself
    /// off: that it did, and what to do next. The second one is an error
    /// when the count was not saved as zero; [`CliHost`] has already
    /// printed why.
    fn after_reset(&self, end: ResetEnd) -> (String, Result<String>) {
        let predicted = match end.predicted {
            Some(p) => format!(" (the count here said at most {p})"),
            None => String::new(),
        };
        let switched_off = format!(
            "The speaker switched itself off: it had {} sessions left{predicted}.",
            end.left
        );
        let next = if end.saved {
            Ok(format!(
                "Put it on charge and switch it on with its button: its count starts from zero, \
                 at most {} sessions.",
                sessions_left(0, OpenChannels::default())
            ))
        } else {
            // The speaker stays off until the file is right: a window that
            // connects to it before would count a session, and the zero
            // written later would forget it. The address is as the file
            // writes it, whatever the user wrote.
            let speaker = crate::format_address(&self.counter.address());
            Err(anyhow!(
                "the speaker's count could not be saved, so it does not start from zero here. To \
                 correct it without spending sessions, leave the speaker off and edit {} once it \
                 can be written: set the line of this speaker to `{speaker} 0`, or add it, and \
                 delete its lines `joined {speaker}` and `spare {speaker}`, if any, because with \
                 them the count would come out too low. Leave the lines of other speakers as \
                 they are. Then put the speaker on charge and switch it on with its button.",
                self.path()
            ))
        };
        (switched_off, next)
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

/// The counts of the two speakers of a `--party-join` or `--party-leave`.
/// A speaker without a counter is not a SoundLink Color II to BlueZ and
/// is not counted.
pub struct Join<'a> {
    speakers: [Option<&'a Counter>; 2],
    counter: JoinCounter,
    /// `--force`: join also without the places for it.
    force: bool,
}

impl<'a> Join<'a> {
    /// The `speaker` the command talks to and its `peer`.
    pub fn new(speaker: Option<&'a Counter>, peer: Option<&'a Counter>, force: bool) -> Self {
        let counter = |c: &'a Counter| &c.counter;
        Self {
            speakers: [speaker, peer],
            counter: JoinCounter::new(speaker.map(counter), peer.map(counter)),
            force,
        }
    }

    fn warn(&self, error: &std::io::Error) {
        if let Some(counter) = self.speakers.into_iter().flatten().next() {
            counter.warn(error);
        }
    }

    /// Before the command's session: refuse the join, unless `--force`,
    /// when the count says that a speaker will lack the places for it. The
    /// join itself checks again.
    pub fn check(&self) -> Result<()> {
        let lacking = self
            .counter
            .lacking(BeforeJoin::Session)
            .unwrap_or_else(|e| {
                self.warn(&e);
                Vec::new()
            });
        if lacking.is_empty() {
            return Ok(());
        }
        let refused = self.no_places(&lacking);
        if !self.force {
            bail!("{refused} Give --force to join them anyway. See `--sessions`.");
        }
        eprintln!("warning: --force: {refused}");
        Ok(())
    }

    /// Ask for the join with `request` and count it (see
    /// [`JoinCounter::join`]).
    pub fn join(&self, request: impl FnOnce(&mut bool) -> BoseResult<()>) -> Result<()> {
        self.counter
            .join(!self.force, request, |e| self.warn(e))
            .map_err(|e| match e {
                JoinError::Device(e) => e.into(),
                JoinError::NoPlaces(lacking) => anyhow!(
                    "{} Give --force to join them anyway. See `--sessions`.",
                    self.no_places(&lacking)
                ),
            })
    }

    /// Separate the speakers with `request`, which returns whether the
    /// speaker confirmed it, and return that. Only a confirmed separation
    /// counts the end of their join (see [`JoinCounter::separate`]).
    pub fn separate(&self, request: impl FnOnce() -> BoseResult<bool>) -> BoseResult<bool> {
        self.counter.separate(request, |e| self.warn(e))
    }

    /// Which speakers lack the places for a join, and the way out.
    fn no_places(&self, lacking: &[BdAddr]) -> String {
        let of = |c: &&Counter| lacking.contains(&c.counter.address());
        let speakers = self.speakers.into_iter().flatten().filter(of);
        let speakers: Vec<&str> = speakers.map(|c| c.text.as_str()).collect();
        let resets: Vec<String> = speakers
            .iter()
            .map(|speaker| format!("`audiovek {speaker} --reset-sessions`"))
            .collect();
        format!(
            "by the session count, there are not enough free places on {} for the join besides \
             those of the control connection: the join could switch the speaker off. To start the \
             count from zero, run {}.",
            speakers.join(" and "),
            resets.join(" and ")
        )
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
            joins: false,
        }
    }

    /// The same, with nothing open on the speaker and `used` places
    /// used in a store in `folder`.
    fn counter_with(folder: &TempFolder, used: u32) -> Counter {
        let counter = counter(Some(folder.store()), OpenChannels::default());
        set_used(&counter, used);
        counter
    }

    impl Counter {
        /// Places used, or `None` when the count is unknown.
        fn used(&self) -> Option<u32> {
            self.count().map(|count| count.used)
        }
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
    fn after_a_reset_the_command_tells_a_saved_count_from_one_that_was_not() {
        let folder = TempFolder::new("after-reset");
        let mut counter = counter_with(&folder, ONE_LEFT);
        // The file writes the address in capitals.
        counter.text = ADDRESS.to_lowercase();
        let end = |saved| ResetEnd {
            left: 3,
            predicted: Some(4),
            saved,
        };

        let (switched_off, next) = counter.after_reset(end(true));
        assert!(switched_off.contains("it had 3 sessions left"));
        assert!(switched_off.contains("said at most 4"), "{switched_off}");
        let next = next.unwrap();
        assert!(next.contains("its count starts from zero"), "{next}");

        let (same, next) = counter.after_reset(end(false));
        assert_eq!(same, switched_off);
        let error = next.unwrap_err().to_string();
        assert!(error.contains("could not be saved"), "{error}");
        assert!(error.contains("does not start from zero here"), "{error}");
        assert!(!error.contains("its count starts from zero"), "{error}");
        assert!(error.contains(&counter.path()), "{error}");
        // The speaker is switched on only once the file is right.
        let position = |text| error.find(text).expect(text);
        assert!(position("leave the speaker off") < position(" 0`"));
        assert!(position("`spare") < position("on charge"), "{error}");
        for line in ["AA:BB:CC:DD:EE:FF 0", "joined AA:BB:CC:DD:EE:FF"] {
            assert!(error.contains(&format!("`{line}`")), "{error}");
        }
        assert!(error.contains("`spare AA:BB:CC:DD:EE:FF`"), "{error}");
    }

    #[test]
    fn the_edit_that_corrects_a_count_that_was_not_saved_leaves_what_a_reset_does() {
        const OTHER: &str = "11:22:33:44:55:66";
        let text = format!(
            "# a comment\n\
             {OTHER} 9\njoined {OTHER}\nspare {OTHER}\n\
             {ADDRESS} {ONE_LEFT}\njoined {ADDRESS}\nspare {ADDRESS}\n"
        );
        let folders = ["edited", "reset"].map(TempFolder::new);
        let [edited, reset] = folders.each_ref().map(|folder| {
            let store = folder.store();
            std::fs::write(store.path(), &text).unwrap();
            store
        });
        let [address, other] = [ADDRESS, OTHER].map(|a| BdAddr::from_canonical(a).unwrap());
        for speaker in [address, other] {
            let count = edited.count(speaker).unwrap().unwrap();
            assert!(count.used > 0 && count.joined && count.spare);
        }

        // The lines to set and to delete, as the error names them.
        let counter = counter(Some(edited.clone()), OpenChannels::default());
        let (_, next) = counter.after_reset(ResetEnd {
            left: 0,
            predicted: None,
            saved: false,
        });
        let error = next.unwrap_err().to_string();
        let named: Vec<&str> = error.split('`').skip(1).step_by(2).collect();
        let (set, deleted) = named.split_first().unwrap();
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| !deleted.contains(line))
            .map(|line| if line.starts_with(ADDRESS) { set } else { line })
            .collect();
        std::fs::write(edited.path(), lines.join("\n")).unwrap();

        reset.reset(address).unwrap();
        for speaker in [address, other] {
            let count = edited.count(speaker).unwrap();
            assert!(count.is_some());
            assert_eq!(count, reset.count(speaker).unwrap());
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

    const PEER: &str = "11:22:33:44:55:66";

    /// The counter of the other speaker, in the same store.
    fn peer_with(folder: &TempFolder, used: u32) -> Counter {
        let address = BdAddr::from_canonical(PEER).unwrap();
        let store = folder.store();
        store.update(address, |_| Some(used)).unwrap();
        Counter {
            counter: SessionCounter::new(Some(store), address, OpenChannels::default()),
            text: PEER.to_string(),
            force: false,
            joins: false,
        }
    }

    fn sent(sent: &mut bool) -> BoseResult<()> {
        *sent = true;
        Ok(())
    }

    #[test]
    fn a_join_without_places_is_refused_before_its_session_unless_forced() {
        let folder = TempFolder::new("join-refused");
        // The first join needs 5 places on each one, the spare place
        // included, and the speaker two more for the command's session.
        for (used, peer_used, lacks) in [
            (PLACES - 6, 0, vec![ADDRESS]),
            (0, PLACES - 4, vec![PEER]),
            (PLACES - 6, PLACES - 4, vec![ADDRESS, PEER]),
        ] {
            let speaker = counter_with(&folder, used);
            let peer = peer_with(&folder, peer_used);
            let join = Join::new(Some(&speaker), Some(&peer), false);
            let error = join.check().unwrap_err().to_string();
            for address in [ADDRESS, PEER] {
                let reset = format!("`audiovek {address} --reset-sessions`");
                assert_eq!(error.contains(&reset), lacks.contains(&address), "{error}");
            }
            assert!(error.contains("--force"), "{error}");
            assert!(error.contains("control connection"), "{error}");
            assert_eq!((speaker.used(), peer.used()), (Some(used), Some(peer_used)));

            let forced = Join::new(Some(&speaker), Some(&peer), true);
            forced.check().unwrap();
            forced.join(sent).unwrap();
            assert_eq!(speaker.used(), Some(used + 5));
            assert_eq!(peer.used(), Some(peer_used + 5));
            for counter in [speaker, peer] {
                folder.store().forget(counter.counter.address()).unwrap();
            }
        }
        // One place more on each one is enough.
        let speaker = counter_with(&folder, PLACES - 7);
        let peer = peer_with(&folder, PLACES - 5);
        let join = Join::new(Some(&speaker), Some(&peer), false);
        join.check().unwrap();
        speaker.open(|| Ok(())).unwrap();
        join.join(sent).unwrap();
        assert_eq!((speaker.used(), peer.used()), (Some(PLACES), Some(PLACES)));
    }

    #[test]
    fn a_join_whose_places_were_taken_after_the_check_is_refused() {
        let folder = TempFolder::new("join-taken");
        let speaker = counter_with(&folder, 0);
        let peer = peer_with(&folder, 0);
        let join = Join::new(Some(&speaker), Some(&peer), false);
        join.check().unwrap();
        set_used(&peer, PLACES - 4);
        let error = join.join(|_| panic!("sent")).unwrap_err().to_string();
        assert!(error.contains(PEER) && !error.contains(ADDRESS), "{error}");
        assert_eq!((speaker.used(), peer.used()), (Some(0), Some(PLACES - 4)));
    }

    #[test]
    fn a_join_keeps_its_places_until_the_separation() {
        let folder = TempFolder::new("join-leave");
        let mut speaker = counter_with(&folder, 0);
        speaker.will_join();
        // The session, then the join with its spare place.
        let notice = speaker.notice().unwrap();
        assert!(notice.contains("at most 6 sessions left"), "{notice}");
        let peer = peer_with(&folder, 0);
        assert!(!speaker
            .known_count(speaker.count().unwrap())
            .contains("join"));

        let join = Join::new(Some(&speaker), Some(&peer), false);
        join.join(sent).unwrap();
        for counter in [&speaker, &peer] {
            let text = counter.known_count(counter.count().unwrap());
            assert!(text.contains("at most 7 before"), "{text}");
            assert!(text.contains("takes 4 of the places used: 2 of"), "{text}");
            assert!(text.contains("1 more is a spare place"), "{text}");
        }
        // On a marked speaker another join adds only 2.
        let notice = speaker.notice().unwrap();
        assert!(notice.contains("at most 5 sessions left"), "{notice}");

        // Not confirmed: they may still be joined.
        assert!(!join.separate(|| Ok(false)).unwrap());
        assert_eq!((speaker.used(), peer.used()), (Some(5), Some(5)));
        assert!(join.separate(|| Ok(true)).unwrap());
        for counter in [&speaker, &peer] {
            // The spare place stays.
            assert_eq!(counter.used(), Some(3));
            let text = counter.known_count(counter.count().unwrap());
            assert!(!text.contains("join"), "{text}");
        }
    }

    #[test]
    fn a_command_that_reads_the_mode_corrects_the_count() {
        let folder = TempFolder::new("mode");
        let counter = counter_with(&folder, 0);
        counter.read_mode(|| Ok(PartyMode::Stereo)).unwrap();
        assert_eq!(counter.used(), Some(5));
        counter.read_mode(|| Ok(PartyMode::Off)).unwrap();
        assert_eq!(counter.used(), Some(3));
        // Without a counter nothing is counted or refused.
        let join = Join::new(None, None, false);
        join.check().unwrap();
        join.join(sent).unwrap();
        assert!(join.separate(|| Ok(true)).unwrap());
    }
}
