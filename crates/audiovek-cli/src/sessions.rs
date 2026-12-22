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
        match self.left() {
            None => eprintln!(
                "note: {LEGEND} Its count is unknown here: `audiovek {} --reset-sessions` \
                 starts it from zero.",
                self.text
            ),
            Some(0) if !force => bail!(
                "this SoundLink Color II has no sessions left: the next one switches it off, and \
                 it then has to be put on charge to power on again. Give --force to run the \
                 command anyway. See `--sessions`."
            ),
            Some(0) => eprintln!(
                "warning: --force: this session will probably switch the speaker off; the count \
                 shows no sessions left until `--reset-sessions`"
            ),
            Some(left) => eprintln!(
                "note: after this command, this SoundLink Color II has at most {} sessions left \
                 before it switches itself off.",
                left - 1
            ),
        }
        Ok(())
    }

    /// Run `open` and count its session (see [`SessionCounter::open`]).
    /// Refuses, without `--force`, when the count says the session
    /// switches the speaker off.
    pub fn open<F>(&self, open: F) -> BoseResult<BoseDevice>
    where
        F: FnOnce() -> BoseResult<BoseDevice>,
    {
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
            None => println!("{}", unknown_count(&self.text, bluez::AVAILABLE)),
        }
        println!("{LEGEND}");
    }

    /// `--reset-sessions`: open sessions until the speaker switches
    /// itself off, then start its count from zero (see
    /// [`SessionCounter::reset`]).
    pub fn reset<F>(&self, yes: bool, open: F) -> Result<()>
    where
        F: Fn() -> BoseResult<BoseDevice>,
    {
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

/// What `--sessions` prints when the count of `address` is unknown. It
/// names `--reset-sessions` only where that works: `with_bluez`.
fn unknown_count(address: &str, with_bluez: bool) -> String {
    if with_bluez {
        format!(
            "Sessions left: unknown; `audiovek {address} --reset-sessions` starts the count from \
             zero"
        )
    } else {
        "Sessions left: unknown; this command counts them only on Linux".to_string()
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
    use super::unknown_count;

    #[test]
    fn an_unknown_count_names_the_reset_only_where_it_works() {
        let address = "AA:BB:CC:DD:EE:FF";
        assert!(
            unknown_count(address, true).contains("`audiovek AA:BB:CC:DD:EE:FF --reset-sessions`")
        );
        assert!(!unknown_count(address, false).contains("--reset-sessions"));
    }
}
