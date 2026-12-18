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
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use audiovek::session_count::{
    sessions_left, OpenChannels, SessionStore, PLACES, PLACES_PER_SESSION,
};
use audiovek::{BdAddr, BoseDevice, BoseError, BoseResult};

use crate::bluez;

/// What the count means, printed with it.
pub const LEGEND: &str = "A SoundLink Color II switches itself off after about 9 sessions: one \
each time an audiovek command, the AudioVek app or the phone's Bose Connect app opens its \
controls. Switching it off with its button does not reset the count; only that switch-off \
does, and it then has to be put on charge to power on again.";

/// Sessions after which `--reset-sessions` gives up: more than the 10th,
/// the latest one seen to switch a speaker off. It opens one more to
/// tell whether the last of them did.
const RESET_MAX_SESSIONS: u32 = 12;
/// Pause between two sessions of `--reset-sessions`.
const RESET_PAUSE: Duration = Duration::from_secs(2);
/// Pause before trying again an opening that did not reach the speaker.
/// Without audio profiles about half of the openings fail that way.
const RESET_RETRY: Duration = Duration::from_secs(3);
/// How long the speaker stays unreachable after its last session before
/// `--reset-sessions` takes it as switched off. One that is on answers a
/// new connection within 30 s of a disconnect.
const RESET_GONE_AFTER: Duration = Duration::from_secs(90);
/// How long `--reset-sessions` keeps trying while BlueZ still reports
/// the speaker connected but no opening reaches it, as when another
/// program holds its controls.
const RESET_GIVE_UP_AFTER: Duration = Duration::from_secs(270);

/// The session count of one SoundLink Color II.
pub struct Counter {
    address: BdAddr,
    /// The address as the user wrote it.
    text: String,
    store: Option<SessionStore>,
    open: OpenChannels,
    /// `--force`: open the session that switches the speaker off.
    force: bool,
}

impl Counter {
    /// The counter of the device at `address`, or `None` when BlueZ
    /// does not list it as a SoundLink Color II. Reads BlueZ only.
    pub fn for_device(address: &str) -> Option<Self> {
        let parsed = BdAddr::from_canonical(address)?;
        let open = match bluez::soundlink_color_ii_channels(address) {
            Ok(Some(open)) => open,
            Ok(None) => return None,
            Err(e) => {
                eprintln!(
                    "warning: BlueZ cannot tell whether {address} is a SoundLink Color II, so \
                     its sessions are not counted: {e:#}"
                );
                return None;
            }
        };
        let store = SessionStore::open_default();
        if store.is_none() {
            eprintln!("warning: neither XDG_STATE_HOME nor HOME is set: sessions are not counted");
        }
        Some(Self {
            address: parsed,
            text: address.to_string(),
            store,
            open,
            force: false,
        })
    }

    /// Places used, or `None` when the count is unknown.
    fn used(&self) -> Option<u32> {
        let store = self.store.as_ref()?;
        store.used(self.address).unwrap_or_else(|e| {
            eprintln!(
                "warning: cannot read the session count in {}: {e}",
                store.path().display()
            );
            None
        })
    }

    /// Sessions left, or `None` when the count is unknown.
    fn left(&self) -> Option<u32> {
        self.used().map(|used| sessions_left(used, self.open))
    }

    /// Apply `change` to the stored count, warning when that fails.
    fn change<T>(&self, change: impl FnOnce(&SessionStore, BdAddr) -> std::io::Result<T>) {
        if let Some(store) = &self.store {
            if let Err(e) = change(store, self.address) {
                eprintln!(
                    "warning: cannot update the session count in {}: {e}",
                    store.path().display()
                );
            }
        }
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

    /// Run `open` and count its session: both places are counted before
    /// the connection exists, and given back when it never opened.
    /// Refuses, without `--force`, when the count says the session
    /// switches the speaker off; the check and the count are one change
    /// of the file, so two programs cannot both take the last session.
    pub fn open<F>(&self, open: F) -> BoseResult<BoseDevice>
    where
        F: FnOnce() -> BoseResult<BoseDevice>,
    {
        self.count_open(open, !self.force)
    }

    fn count_open<F>(&self, open: F, refuse_last: bool) -> BoseResult<BoseDevice>
    where
        F: FnOnce() -> BoseResult<BoseDevice>,
    {
        let mut refused = false;
        self.change(|store, address| {
            store.update(address, |used| match used {
                Some(n) if refuse_last && sessions_left(n, self.open) == 0 => {
                    refused = true;
                    Some(n)
                }
                used => used.map(|n| n.saturating_add(PLACES_PER_SESSION)),
            })
        });
        if refused {
            return Err(BoseError::InvalidArgument(
                "this SoundLink Color II has no sessions left: the next one switches it off \
                 (see --sessions; --force opens it anyway)"
                    .to_string(),
            ));
        }
        let result = open();
        if let Err(e) = &result {
            if !e.reached_device() {
                self.change(SessionStore::release_session);
            }
        }
        result
    }

    /// `--sessions`: print the count.
    pub fn print(&self) {
        match self.used() {
            Some(used) => println!(
                "Sessions left: at most {} before it switches itself off ({used} of {PLACES} \
                 places used, {} taken by open channels)",
                sessions_left(used, self.open),
                self.open.places()
            ),
            None => println!(
                "Sessions left: unknown; `audiovek {} --reset-sessions` starts the count from \
                 zero",
                self.text
            ),
        }
        println!("{LEGEND}");
    }

    /// `--reset-sessions`: open sessions until the speaker switches
    /// itself off, then start its count from zero.
    ///
    /// The speaker has switched itself off when no opening reaches it
    /// for [`RESET_GONE_AFTER`] after its last session and BlueZ no
    /// longer reports it connected; that last session was the one that
    /// did it, at its opening or at its closing. A session whose
    /// handshake got no reply still counts, and is only the last one if
    /// nothing reaches the speaker after it. Every session is counted
    /// as it runs, so a reset cut short leaves the count right.
    pub fn reset<F>(&self, yes: bool, open: F) -> Result<()>
    where
        F: Fn() -> BoseResult<BoseDevice>,
    {
        self.confirm(yes)?;
        let predicted = self.left();
        let mut reached = 0;
        let mut last_seen = Instant::now();
        loop {
            match self.count_open(&open, false) {
                Ok(device) => {
                    drop(device);
                    reached += 1;
                    eprintln!("session {reached}: opened and closed");
                }
                Err(e) if e.reached_device() => {
                    reached += 1;
                    eprintln!("session {reached}: no reply ({e})");
                }
                Err(e) if is_unanswered(&e) => {
                    let unanswered = last_seen.elapsed();
                    let mut still = "";
                    if unanswered >= RESET_GONE_AFTER {
                        let connected = bluez::is_connected(&self.text)
                            .context("cannot ask BlueZ whether the speaker is still connected")?;
                        if !connected {
                            if reached == 0 {
                                bail!("the speaker does not answer ({e}): is it on and in range?");
                            }
                            return self.finish(reached - 1, predicted);
                        }
                        if unanswered >= RESET_GIVE_UP_AFTER {
                            bail!(
                                "no session has reached the speaker for {} s, yet BlueZ still \
                                 reports it connected: is another program using its controls? \
                                 Its count was not reset.",
                                RESET_GIVE_UP_AFTER.as_secs()
                            );
                        }
                        still = ", although BlueZ still reports it connected";
                    }
                    eprintln!(
                        "the speaker does not answer yet ({e}){still}; trying again in {} s",
                        RESET_RETRY.as_secs()
                    );
                    std::thread::sleep(RESET_RETRY);
                    continue;
                }
                Err(e) => bail!("cannot open a session: {e}"),
            }
            if reached > RESET_MAX_SESSIONS {
                bail!("the speaker did not switch itself off after {RESET_MAX_SESSIONS} sessions");
            }
            last_seen = Instant::now();
            std::thread::sleep(RESET_PAUSE);
        }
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

    /// The speaker switched itself off with `left` sessions left before
    /// the one that did it: start its count from zero.
    fn finish(&self, left: u32, predicted: Option<u32>) -> Result<()> {
        self.change(SessionStore::reset);
        let predicted = match predicted {
            Some(p) => format!(" (the count here said at most {p})"),
            None => String::new(),
        };
        println!("The speaker switched itself off: it had {left} sessions left{predicted}.");
        println!(
            "Put it on charge and switch it on with its button: its count starts from zero, at \
             most {} sessions.",
            sessions_left(0, OpenChannels::default())
        );
        Ok(())
    }
}

/// True when an opening failed because the speaker did not answer, or
/// because its link was being set up or torn down: what a speaker that
/// is off, or not answering for a moment, makes `connect()` return.
/// Anything else, such as a Bluetooth adapter that is switched off,
/// stops `--reset-sessions`.
fn is_unanswered(error: &BoseError) -> bool {
    match error {
        BoseError::Unreachable { .. } => true,
        BoseError::Connect { source, .. } => matches!(
            source.raw_os_error(),
            Some(
                libc::ECONNREFUSED
                    | libc::EBUSY
                    | libc::EALREADY
                    | libc::ECONNRESET
                    | libc::ECONNABORTED
            )
        ),
        _ => false,
    }
}
