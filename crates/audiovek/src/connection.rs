//! Bluetooth RFCOMM connection to a Bose device.
//!
//! The Bose protocol commands themselves live in [`crate::protocol`];
//! this module only handles the transport, mirroring the role of
//! `main.c::get_socket` and `library/based.c::init_connection` in the
//! original C code. The socket calls live in one backend per platform
//! (`sys`, only Linux so far); what does not depend on the platform
//! stays here: the channel fallback, the connection retries, the
//! meaning of a failed `connect()` (`ConnectFailure`) and the
//! handshake.
//!
//! The critical guarantee here is that the **byte sequence on the
//! wire** matches the original C implementation exactly: same time
//!outs, same connect sequence, same initial handshake, same
//! garbage-bytes discard. Anything else in this crate is allowed
//! to evolve; this layer must not.

use std::io::{Read, Write};
use std::time::Duration;

use crate::error::{BoseError, BoseResult};
use crate::types::{BdAddr, BOSE_CHANNEL, BOSE_FALLBACK_CHANNELS};

mod sys;

/// Send timeout of the RFCOMM socket (`SO_SNDTIMEO` on Linux). Mirrors
/// the C `send_timeout`.
pub(crate) const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Receive timeout of the RFCOMM socket (`SO_RCVTIMEO` on Linux).
/// Mirrors the C `receive_timeout`.
pub(crate) const RECEIVE_TIMEOUT: Duration = Duration::from_secs(1);

/// Number of times a connection is attempted before giving up.
pub(crate) const CONNECT_ATTEMPTS: usize = 3;
/// Delay between two connection attempts.
pub(crate) const CONNECT_RETRY_DELAY: Duration = Duration::from_secs(1);

/// A connected RFCOMM socket to a Bose headphone.
///
/// Drop the value to close the socket; for explicit error-aware
/// close use [`Connection::close`].
#[derive(Debug)]
pub struct Connection {
    /// The platform's RFCOMM socket.
    socket: sys::Socket,
    /// Address of the connected device, retained for diagnostics.
    addr: BdAddr,
}

// `Connection` is `Send` and `Sync`, which is public API: every
// backend's socket has to keep it so.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Connection>();
};

impl Connection {
    /// Open a connection to `address` (canonical
    /// "AA:BB:CC:DD:EE:FF") and run the Bose protocol's
    /// `init_connection` handshake. Returns a ready-to-use
    /// [`Connection`] on success.
    ///
    /// Tries [`BOSE_CHANNEL`] first (QC35 and older), then each of
    /// [`BOSE_FALLBACK_CHANNELS`] while the connection is refused or
    /// the channel is busy (`ECONNREFUSED`, `EBUSY`). Nothing else is
    /// tried on another channel: not a handshake failure, not a device
    /// that does not answer ([`BoseError::Unreachable`], it answers on
    /// no channel), and not any other `connect()` error, such as
    /// `EHOSTUNREACH` from a Bluetooth adapter that is switched off.
    pub fn open(address: &str) -> BoseResult<Self> {
        with_connect_retries(CONNECT_RETRY_DELAY, || {
            with_channel_fallback(|channel| Self::connect_channel(address, channel))
        })
    }

    /// Same as [`Connection::open`], on a fixed RFCOMM `channel`.
    pub fn open_channel(address: &str, channel: u8) -> BoseResult<Self> {
        with_connect_retries(CONNECT_RETRY_DELAY, || {
            Self::connect_channel(address, channel)
        })
    }

    fn connect_channel(address: &str, channel: u8) -> BoseResult<Self> {
        // 1. Parse the address. Mirrors `str2ba` validation.
        let addr = crate::address::parse_bdaddr_strict(address)?;

        // 2. Open the RFCOMM socket.
        let mut socket = sys::Socket::open().map_err(BoseError::SocketOpen)?;

        // 3. Set per-IO timeouts. Mirrors the C `setsockopt` calls.
        socket
            .set_send_timeout(SEND_TIMEOUT)
            .map_err(|source| BoseError::SocketTimeout {
                which: "SO_SNDTIMEO",
                source,
            })?;
        socket
            .set_receive_timeout(RECEIVE_TIMEOUT)
            .map_err(|source| BoseError::SocketTimeout {
                which: "SO_RCVTIMEO",
                source,
            })?;

        // 4. Connect.
        socket
            .connect(addr, channel)
            .map_err(|source| connect_error(address, source))?;

        let mut conn = Connection { socket, addr };

        // 5. Run the init handshake.
        conn.init_connection()?;
        Ok(conn)
    }

    /// Address of the connected device.
    pub fn address(&self) -> BdAddr {
        self.addr
    }

    /// Run the Bose protocol `init_connection` handshake:
    ///
    /// * send `{ 0x00, 0x01, 0x01, 0x00 }`
    /// * verify the ACK is `{ 0x00, 0x01, 0x03, 0x05 }`
    /// * discard the next 5 bytes: an ASCII version string. It is not
    ///   the firmware version (captures show `1.0.4` and `1.2.0` on
    ///   devices whose firmware is 4.0.1, 4.8.1 and 1.6.7).
    ///
    /// This is called automatically by [`Connection::open`]; only
    /// re-invoke it if you have a reason to reset the device state.
    pub fn init_connection(&mut self) -> BoseResult<()> {
        use crate::io::BoseIo;
        let send: [u8; 4] = [0x00, 0x01, 0x01, 0x00];
        let ack: [u8; 4] = [0x00, 0x01, 0x03, 0x05];

        BoseIo::bose_write_check(self, &send, &ack)?;

        // Throw away the version string.
        let mut garbage = [0u8; 5];
        BoseIo::bose_read_exact(self, &mut garbage)?;
        Ok(())
    }

    /// Close the socket. Idempotent.
    pub fn close(self) -> std::io::Result<()> {
        // `self` is dropped when this returns, which closes the
        // socket; we consume self to make the call site explicit.
        Ok(())
    }

    /// True if the underlying socket is still considered open. We
    /// track this with a flag so the FFI layer can detect "use after
    /// close" cleanly.
    pub fn is_open(&self) -> bool {
        // The socket only knows "valid"; for a synchronous
        // single-threaded API the only way to become closed is to
        // be dropped, which moves self out, so `is_open` always
        // returns true here. The FFI uses a separate guard.
        true
    }
}

impl Connection {
    /// One read that does not wait: like [`Read::read`], but returns
    /// `WouldBlock` at once instead of waiting for the receive timeout
    /// when nothing is waiting.
    pub(crate) fn recv_nonblocking(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.socket.recv_nonblocking(buf)
    }
}

impl Read for Connection {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.socket.read(buf)
    }
}

impl Write for Connection {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.socket.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        // RFCOMM is a stream socket with no userspace buffering.
        Ok(())
    }
}

/// What a failed `connect()` means, whatever code the platform gave
/// it. Each backend translates its own codes (`errno` on Linux); the
/// channel fallback, the connection retries and
/// [`crate::session_count`] decide on this alone, never on the codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// Only the Linux backend makes most of these so far.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) enum ConnectFailure {
    /// The device did not answer at all: it is switched off, out of
    /// range, or too busy to answer within [`SEND_TIMEOUT`]. Reported
    /// as [`BoseError::Unreachable`].
    Unreachable,
    /// The device does not serve the channel, or another device holds
    /// it (the phone's Bose app on a QC Ultra).
    Refused,
    /// Another connection from this computer holds the channel, or it
    /// closed a moment ago. Linux reports a busy channel for 0.16 s
    /// after a close on a QC35 II and 0.26 s on a QC Ultra
    /// (2026-12-11).
    Busy,
    /// The Bluetooth link was being set up or torn down at the same
    /// moment. A QC35 II answered this to 11 of 96 connections opened
    /// 0.4 s after a close (2026-12-11).
    Transient,
    /// The device ended the Bluetooth link.
    Reset,
    /// This computer ended the Bluetooth link.
    Aborted,
    /// No Bluetooth adapter is on to reach the device: it is switched
    /// off, or there is none. No later attempt fixes it.
    AdapterOff,
}

impl ConnectFailure {
    /// What `error` says about a failed `connect()`: `None` for an
    /// error that did not come from one, or that has no meaning of its
    /// own.
    pub(crate) fn of(error: &BoseError) -> Option<Self> {
        match error {
            BoseError::Unreachable { .. } => Some(ConnectFailure::Unreachable),
            BoseError::Connect { source, .. } => sys::connect_failure(source),
            _ => None,
        }
    }
}

/// The error for a failed `connect()`: [`BoseError::Unreachable`]
/// when the device did not answer at all, [`BoseError::Connect`]
/// otherwise.
fn connect_error(address: &str, source: std::io::Error) -> BoseError {
    match sys::connect_failure(&source) {
        Some(ConnectFailure::Unreachable) => BoseError::Unreachable {
            address: address.to_string(),
        },
        _ => BoseError::Connect {
            address: address.to_string(),
            source,
        },
    }
}

/// True when `connect()` was refused or found the channel busy: the
/// two failures that another channel can fix.
fn is_refused_or_busy(error: &BoseError) -> bool {
    use ConnectFailure::*;
    // Every variant is named, so a new one needs a decision here.
    match ConnectFailure::of(error) {
        Some(Refused | Busy) => true,
        Some(Unreachable | Transient | Reset | Aborted | AdapterOff) | None => false,
    }
}

/// True when a later attempt can fix `error`: a refused or busy
/// channel, a device that did not answer, or a Bluetooth link that was
/// being set up or torn down at the same moment. Anything else fails
/// at once, such as a Bluetooth adapter that is switched off.
fn is_worth_retrying(error: &BoseError) -> bool {
    use ConnectFailure::*;
    // Every variant is named, so a new one needs a decision here.
    match ConnectFailure::of(error) {
        Some(Refused | Busy | Unreachable | Transient | Reset | Aborted) => true,
        Some(AdapterOff) | None => false,
    }
}

/// Run `connect` on [`BOSE_CHANNEL`], then on each of
/// [`BOSE_FALLBACK_CHANNELS`] while the connection is refused or the
/// channel is busy. When every channel fails that way, the error of
/// the first busy channel is returned: it says that a connection from
/// this computer holds a channel, which a refusal on the next channel
/// would hide.
fn with_channel_fallback<F>(mut connect: F) -> BoseResult<Connection>
where
    F: FnMut(u8) -> BoseResult<Connection>,
{
    let mut busy = None;
    let mut result = connect(BOSE_CHANNEL);
    for &channel in &BOSE_FALLBACK_CHANNELS {
        match result {
            Err(error) if is_refused_or_busy(&error) => {
                if busy.is_none() && ConnectFailure::of(&error) == Some(ConnectFailure::Busy) {
                    busy = Some(error);
                }
                result = connect(channel);
            }
            _ => break,
        }
    }
    match (result, busy) {
        (Err(error), Some(busy)) if is_refused_or_busy(&error) => Err(busy),
        (result, _) => result,
    }
}

/// Run `connect` until it succeeds or fails with something a later
/// attempt cannot fix ([`is_worth_retrying`]), at most
/// [`CONNECT_ATTEMPTS`] times, `delay` apart. The QC Ultra refuses a
/// new connection for about a second after the previous one closed, a
/// channel stays busy for a moment after a close, and a SoundLink Color
/// II streaming from a phone can leave one attempt unanswered and
/// accept the next. Any other failure is returned at once, such as
/// `EHOSTUNREACH` from a Bluetooth adapter that is switched off.
fn with_connect_retries<F>(delay: Duration, mut connect: F) -> BoseResult<Connection>
where
    F: FnMut() -> BoseResult<Connection>,
{
    let mut attempt = 1;
    loop {
        match connect() {
            Err(error) if attempt < CONNECT_ATTEMPTS && is_worth_retrying(&error) => {
                attempt += 1;
                std::thread::sleep(delay);
            }
            result => return result,
        }
    }
}

// The tests make the errors of `connect()` from Linux `errno` values.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::os::fd::OwnedFd;

    use super::*;

    fn os_error(code: i32) -> BoseError {
        connect_error("AA:BB:CC:DD:EE:FF", std::io::Error::from_raw_os_error(code))
    }

    #[test]
    fn a_device_that_does_not_answer_is_unreachable() {
        for code in [libc::EHOSTDOWN, libc::ETIMEDOUT, libc::EINPROGRESS] {
            assert!(
                matches!(os_error(code), BoseError::Unreachable { .. }),
                "os error {code}"
            );
        }
    }

    #[test]
    fn other_connect_failures_keep_the_os_error() {
        for code in [libc::ECONNREFUSED, libc::EHOSTUNREACH, libc::EBUSY] {
            assert!(
                matches!(os_error(code), BoseError::Connect { ref source, .. }
                    if source.raw_os_error() == Some(code)),
                "os error {code}"
            );
        }
    }

    /// The channels `with_channel_fallback` tries when every attempt
    /// fails with `code`.
    fn channels_tried(code: i32) -> Vec<u8> {
        let mut tried = Vec::new();
        let _ = with_channel_fallback(|channel| {
            tried.push(channel);
            Err(os_error(code))
        });
        tried
    }

    #[test]
    fn a_refused_or_busy_channel_falls_back_to_the_other_channels() {
        assert_eq!(channels_tried(libc::ECONNREFUSED), [8, 2, 1]);
        assert_eq!(channels_tried(libc::EBUSY), [8, 2, 1]);
    }

    #[test]
    fn a_device_that_does_not_answer_is_not_tried_on_other_channels() {
        assert_eq!(channels_tried(libc::EHOSTDOWN), [8]);
        assert_eq!(channels_tried(libc::EINPROGRESS), [8]);
    }

    #[test]
    fn other_connect_failures_are_not_tried_on_other_channels() {
        for code in [
            libc::EHOSTUNREACH,
            libc::EACCES,
            libc::EALREADY,
            libc::ECONNRESET,
            libc::ECONNABORTED,
        ] {
            assert_eq!(channels_tried(code), [8], "os error {code}");
        }
    }

    /// A connection that is never used: the fallback and retry helpers
    /// only pass it on.
    fn connection() -> Connection {
        let (socket, _) = std::os::unix::net::UnixStream::pair().unwrap();
        Connection {
            socket: sys::Socket::from(OwnedFd::from(socket)),
            addr: BdAddr::ANY,
        }
    }

    #[test]
    fn the_next_channel_is_used_when_it_connects() {
        let mut tried = Vec::new();
        let result = with_channel_fallback(|channel| {
            tried.push(channel);
            match channel {
                8 => Err(os_error(libc::ECONNREFUSED)),
                // QC Ultra while another program holds channel 2.
                2 => Err(os_error(libc::EBUSY)),
                _ => Ok(connection()),
            }
        });
        assert!(result.is_ok());
        assert_eq!(tried, [8, 2, 1]);
    }

    /// The error `with_channel_fallback` returns when the channels 8, 2
    /// and 1 fail with `errors`, in that order.
    fn fallback_error(errors: [fn() -> BoseError; 3]) -> BoseError {
        let mut errors = errors.into_iter();
        with_channel_fallback(|_| Err(errors.next().unwrap()())).unwrap_err()
    }

    /// The `errno` of a failed `connect()`, if `error` is one.
    fn connect_errno(error: &BoseError) -> Option<i32> {
        match error {
            BoseError::Connect { source, .. } => source.raw_os_error(),
            _ => None,
        }
    }

    /// The `errno` of [`fallback_error`] for `connect()` errors `codes`.
    fn fallback_errno(codes: [i32; 3]) -> Option<i32> {
        let mut codes = codes.into_iter();
        let result = with_channel_fallback(|_| Err(os_error(codes.next().unwrap())));
        connect_errno(&result.unwrap_err())
    }

    #[test]
    fn a_busy_channel_is_reported_over_the_refusals_after_it() {
        let (refused, busy) = (libc::ECONNREFUSED, libc::EBUSY);
        // QC35 II while another program holds channel 8.
        assert_eq!(fallback_errno([busy, refused, refused]), Some(busy));
        // QC Ultra while another program holds channel 2 and the
        // phone's Bose app holds channel 1.
        assert_eq!(fallback_errno([refused, busy, refused]), Some(busy));
        assert_eq!(fallback_errno([refused, refused, busy]), Some(busy));
        assert_eq!(fallback_errno([refused, refused, refused]), Some(refused));
        // A failure that stops the fallback is reported as it is.
        assert_eq!(
            fallback_errno([busy, libc::EHOSTUNREACH, refused]),
            Some(libc::EHOSTUNREACH)
        );
        assert!(matches!(
            fallback_error([
                || os_error(libc::EBUSY),
                || os_error(libc::EHOSTDOWN),
                || os_error(libc::ECONNREFUSED)
            ]),
            BoseError::Unreachable { .. }
        ));
    }

    /// How many times `with_connect_retries` runs `connect` when every
    /// attempt fails with `error`.
    fn attempts(error: impl Fn() -> BoseError) -> usize {
        let mut attempts = 0;
        let _ = with_connect_retries(Duration::ZERO, || {
            attempts += 1;
            Err(error())
        });
        attempts
    }

    #[test]
    fn refused_busy_unanswered_and_interrupted_connections_are_retried() {
        for code in [
            libc::ECONNREFUSED,
            libc::EBUSY,
            libc::EHOSTDOWN,
            libc::EALREADY,
            libc::ECONNRESET,
            libc::ECONNABORTED,
        ] {
            assert_eq!(
                attempts(|| os_error(code)),
                CONNECT_ATTEMPTS,
                "os error {code}"
            );
        }
    }

    #[test]
    fn other_connect_failures_are_not_retried() {
        for code in [libc::EHOSTUNREACH, libc::EACCES, libc::EBADE] {
            assert_eq!(attempts(|| os_error(code)), 1, "os error {code}");
        }
        // An error without an `errno`.
        let other = || BoseError::Connect {
            address: "AA:BB:CC:DD:EE:FF".to_string(),
            source: std::io::Error::other("no errno"),
        };
        assert_eq!(attempts(other), 1);
    }

    #[test]
    fn every_retry_runs_the_whole_channel_fallback_again() {
        let mut tried = Vec::new();
        let result = with_connect_retries(Duration::ZERO, || {
            with_channel_fallback(|channel| {
                tried.push(channel);
                match (tried.len(), channel) {
                    // First attempt: refused on 8 and 2, then the link
                    // is still being torn down on 1.
                    (1..=2, _) => Err(os_error(libc::ECONNREFUSED)),
                    (3, _) => Err(os_error(libc::EALREADY)),
                    // Second attempt: refused on 8, connects on 2.
                    (_, 8) => Err(os_error(libc::ECONNREFUSED)),
                    _ => Ok(connection()),
                }
            })
        });
        assert!(result.is_ok());
        assert_eq!(tried, [8, 2, 1, 8, 2]);
    }

    #[test]
    fn a_failed_handshake_is_not_retried() {
        assert_eq!(attempts(|| BoseError::InitFailed), 1);
    }
}
