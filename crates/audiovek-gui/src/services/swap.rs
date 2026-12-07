//! Swap the left and right speaker of two SoundLink Color II in
//! stereo mode. The speaker this computer controls plays the left
//! channel, so the swap separates them, moves the music source and
//! this computer's control connection to the other speaker, waits a
//! minute without audio and joins them again from there, in stereo.
//!
//! The steps run in one call on the device thread; the window reads
//! the step in progress from [`stage`] to show it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// The step the swap is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwapStage {
    /// Separating the two speakers.
    Leaving,
    /// Moving the music source and the control connection to the
    /// other speaker.
    Moving,
    /// Waiting for a minute without audio; seconds left.
    Quiet(u32),
    /// Joining the first speaker to the other one.
    Joining,
    /// Waiting before stereo mode; seconds left.
    Settling(u32),
    /// Switching to stereo mode.
    Stereo,
}

static STAGE: Mutex<Option<SwapStage>> = Mutex::new(None);

/// The step of the swap in progress; `None` when no swap runs.
pub fn stage() -> Option<SwapStage> {
    STAGE.lock().ok().and_then(|s| *s)
}

/// Record the step the swap is in; `None` when it ends.
pub fn set_stage(stage: Option<SwapStage>) {
    if let Ok(mut s) = STAGE.lock() {
        *s = stage;
    }
}

static FINISHED: AtomicU64 = AtomicU64::new(0);

/// Mark the swap in progress as ended, whatever its result.
pub fn finish() {
    set_stage(None);
    FINISHED.fetch_add(1, Ordering::Relaxed);
}

/// How many swaps have ended since the start: a change tells the
/// window that the one it shows is over.
pub fn finished() -> u64 {
    FINISHED.load(Ordering::Relaxed)
}

/// Wait between the join and stereo mode. Every stereo switch that
/// worked came 21 to 33 s after the join; the recipe asks for at
/// least 20 s.
pub const SETTLE_BEFORE_STEREO: Duration = Duration::from_secs(30);

/// How long the swap waits, at most, for a minute of quiet on this
/// computer's audio link to the other speaker.
pub const QUIET_TIMEOUT: Duration = Duration::from_secs(240);

/// Tries, and the wait between them, at opening the control
/// connection to the other speaker (or its audio link from this
/// computer): right after the separation it is still busy calling its
/// last source.
pub const CONNECT_ATTEMPTS: u32 = 6;
pub const CONNECT_RETRY: Duration = Duration::from_secs(10);

/// Wait between this computer's audio link to the other speaker and
/// the control connection to it. The one control connection opened
/// 1 s after that link got no reply, and the speaker dropped every
/// link 19 s later; the ones opened 29 s and 62 s after it worked.
pub const AUDIO_BEFORE_CONTROL: Duration = Duration::from_secs(30);

/// Wait after a link change before the next step.
pub const LINK_SETTLE: Duration = Duration::from_secs(3);

/// Wait after the separation before the source or this computer
/// leaves the old speaker. This computer's one disconnect 5 s after a
/// separation was followed by that speaker switching itself off; every
/// move 22 s or more after it worked.
pub const AFTER_LEAVE: Duration = Duration::from_secs(25);

/// The address the service controls after a swap that failed once it
/// had moved to the other speaker; attached to the error as context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedTo(pub String);

impl std::fmt::Display for MovedTo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "stopped after moving to {}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_moved_to_context_is_found_in_the_error() {
        let e = anyhow::anyhow!("join: no reply").context(MovedTo("AA:BB:CC:DD:EE:FF".into()));
        assert_eq!(
            e.downcast_ref::<MovedTo>(),
            Some(&MovedTo("AA:BB:CC:DD:EE:FF".into()))
        );
        assert_eq!(
            format!("{e:#}"),
            "stopped after moving to AA:BB:CC:DD:EE:FF: join: no reply"
        );
    }
}
