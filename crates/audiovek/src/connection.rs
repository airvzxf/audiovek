//! Bluetooth RFCOMM socket layer.
//!
//! Wraps the POSIX socket / `connect` / `read` / `write` calls needed
//! to talk to a Bose headphone over RFCOMM channel
//! [`crate::types::BOSE_CHANNEL`]. The Bose protocol commands
//! themselves live in [`crate::protocol`]; this module only handles
//! the transport, mirroring the role of `main.c::get_socket` and
//! `library/based.c::init_connection` in the original C code.
//!
//! The critical guarantee here is that the **byte sequence on the
//! wire** matches the original C implementation exactly: same time
//!outs, same connect sequence, same initial handshake, same
//! garbage-bytes discard. Anything else in this crate is allowed
//! to evolve; this layer must not.

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::Duration;

use crate::error::{BoseError, BoseResult};
use crate::types::{BdAddr, BOSE_CHANNEL, BOSE_FALLBACK_CHANNELS};

/// `BTPROTO_RFCOMM` is `3` on Linux/glibc. The `libc` crate does
/// not export it (it's only available with the `extra_traits`
/// feature on a Bluetooth-specific build, which stable Rust does
/// not support). We hard-code the value here and document the
/// source: `include/net/bluetooth/rfcomm.h` defines
/// `#define BTPROTO_RFCOMM 3`.
const BTPROTO_RFCOMM: libc::c_int = 3;

/// `SO_SNDTIMEO` for the RFCOMM socket. Mirrors the C `send_timeout`.
pub(crate) const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// `SO_RCVTIMEO` for the RFCOMM socket. Mirrors the C `receive_timeout`.
pub(crate) const RECEIVE_TIMEOUT: Duration = Duration::from_secs(1);

/// Number of times a connection is attempted before giving up.
pub(crate) const CONNECT_ATTEMPTS: usize = 3;
/// Delay between two connection attempts.
pub(crate) const CONNECT_RETRY_DELAY: Duration = Duration::from_secs(1);

/// `AF_BLUETOOTH` (Linux = 31). We define this here because the
/// `libc` crate does not export AF_BLUETOOTH on every target — only
/// Linux glibc targets get it under feature `extra_traits`, and the
/// `nix` crate does not expose it either.
pub(crate) const AF_BLUETOOTH: libc::sa_family_t = 31;

/// `struct sockaddr_rc` layout from `<bluetooth/rfcomm.h>`. The
/// field order on Linux/BlueZ is **NOT** what the Bose protocol
/// uses internally — BlueZ defines it as:
///
/// ```c
/// struct sockaddr_rc {
///     sa_family_t    rc_family;   // u16 on Linux
///     bdaddr_t       rc_bdaddr;   // { uint8_t b[6]; }
///     uint8_t        rc_channel;
/// };
/// ```
///
/// Total: 10 bytes on x86_64 glibc (family 2 + bdaddr 6 + channel 1,
/// padded by 1 byte for alignment). Note that `rc_bdaddr` comes
/// **before** `rc_channel` — getting this wrong produces an
/// `EINVAL` from `connect()` because the kernel reads `rc_channel`
/// from the byte at offset 8, not offset 2 as one might guess
/// from the Bose protocol's internal packet layouts.
///
/// We define the struct manually because `libc` does not expose
/// `sockaddr_rc` on stable Rust. `#[repr(C)]` keeps the field
/// order stable so the layout matches what `connect()` expects.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct SockaddrRc {
    pub rc_family: libc::sa_family_t,
    pub rc_bdaddr: BdAddr,
    pub rc_channel: u8,
}

/// A connected RFCOMM socket to a Bose headphone.
///
/// Drop the value to close the socket; for explicit error-aware
/// close use [`Connection::close`].
#[derive(Debug)]
pub struct Connection {
    /// Owned file descriptor wrapping the RFCOMM socket. We
    /// intentionally use `OwnedFd` (not a `std::net::TcpStream` or
    /// `File`) because the BlueZ socket type is not exposed as a
    /// standard Rust `Read`/`Write`-implementing type.
    fd: OwnedFd,
    /// Address of the connected device, retained for diagnostics.
    addr: BdAddr,
}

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

        // 2. Open the RFCOMM socket. We call `libc::socket`
        //    directly because nix's `socket()` with `protocol =
        //    None` can pass a value the kernel doesn't expect for
        //    AF_BLUETOOTH, leading to a confusing `EINVAL` from
        //    `connect()` even though the socket itself opens
        //    fine. Hard-coding BTPROTO_RFCOMM (3) is the safe
        //    path; AF_BLUETOOTH (31) is also passed directly so
        //    future glibc renumbering is picked up automatically.
        let raw_fd: RawFd =
            unsafe { libc::socket(libc::AF_BLUETOOTH, libc::SOCK_STREAM, BTPROTO_RFCOMM) };
        if raw_fd < 0 {
            return Err(BoseError::SocketOpen(std::io::Error::last_os_error()));
        }
        let fd: OwnedFd = unsafe { OwnedFd::from_raw_fd(raw_fd) };

        // 3. Set per-IO timeouts. Mirrors the C `setsockopt` calls.
        set_timeout(&fd, SEND_TIMEOUT, "SO_SNDTIMEO")?;
        set_timeout(&fd, RECEIVE_TIMEOUT, "SO_RCVTIMEO")?;

        // 4. Build the sockaddr_rc and connect. We construct it by
        //    hand and call `libc::connect` directly because the
        //    `nix` crate's high-level `connect` expects a trait
        //    object implementing `SockaddrLike`, and that trait's
        //    AF_BLUETOOTH implementation is gated behind unstable
        //    features on stable Rust. Byte-level control is also
        //    what the kernel expects (matters: the exact byte
        //    order of `sockaddr_rc`).
        let sockaddr = build_sockaddr_rc(addr, channel);
        let res = unsafe {
            libc::connect(
                fd.as_raw_fd(),
                &sockaddr as *const SockaddrRc as *const libc::sockaddr,
                std::mem::size_of::<SockaddrRc>() as libc::socklen_t,
            )
        };
        if res < 0 {
            return Err(connect_error(address, std::io::Error::last_os_error()));
        }

        let mut conn = Connection { fd, addr };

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

    /// Read `buf.len()` bytes from the socket. Returns
    /// [`BoseError::ShortRead`] if EOF or a partial read happens.
    /// Mirrors the C `if (status != receive_n) return ...` pattern.
    #[allow(dead_code)]
    pub(crate) fn as_raw_fd_for_test(&self) -> std::os::fd::RawFd {
        self.fd.as_raw_fd()
    }

    /// Close the socket. Idempotent.
    pub fn close(self) -> std::io::Result<()> {
        // OwnedFd's drop calls close(2) for us; we consume self to
        // make the call site explicit.
        drop(self);
        Ok(())
    }

    /// True if the underlying socket is still considered open. We
    /// track this with a flag so the FFI layer can detect "use after
    /// close" cleanly.
    pub fn is_open(&self) -> bool {
        // OwnedFd only knows "valid"; for a synchronous
        // single-threaded API the only way to become closed is to
        // be dropped, which moves self out, so `is_open` always
        // returns true here. The FFI uses a separate guard.
        true
    }
}

impl Connection {
    /// One `recv(MSG_DONTWAIT)`: like [`Read::read`], but returns
    /// `WouldBlock` at once instead of waiting for the receive timeout
    /// when nothing is waiting.
    pub(crate) fn recv_nonblocking(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let fd = self.fd.as_raw_fd();
        let n = unsafe {
            libc::recv(
                fd,
                buf.as_mut_ptr() as *mut _,
                buf.len(),
                libc::MSG_DONTWAIT,
            )
        };
        if n < 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(n as usize)
        }
    }
}

impl Read for Connection {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let fd = self.fd.as_raw_fd();
        let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut _, buf.len()) };
        if n < 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(n as usize)
        }
    }
}

impl Write for Connection {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let fd = self.fd.as_raw_fd();
        let n = unsafe { libc::write(fd, buf.as_ptr() as *const _, buf.len()) };
        if n < 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(n as usize)
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        // RFCOMM is a stream socket with no userspace buffering.
        Ok(())
    }
}

/// The error for a failed `connect()`: [`BoseError::Unreachable`]
/// when the device did not answer at all, [`BoseError::Connect`]
/// otherwise.
fn connect_error(address: &str, source: std::io::Error) -> BoseError {
    match source.raw_os_error() {
        // EHOSTDOWN: the page timed out. ETIMEDOUT: the link timed
        // out. EINPROGRESS: no answer within SEND_TIMEOUT, which
        // SO_SNDTIMEO applies to a blocking connect too.
        Some(libc::EHOSTDOWN | libc::ETIMEDOUT | libc::EINPROGRESS) => BoseError::Unreachable {
            address: address.to_string(),
        },
        _ => BoseError::Connect {
            address: address.to_string(),
            source,
        },
    }
}

/// The `errno` of a failed `connect()`, if `error` is one.
fn connect_errno(error: &BoseError) -> Option<i32> {
    match error {
        BoseError::Connect { source, .. } => source.raw_os_error(),
        _ => None,
    }
}

/// True when `connect()` was refused or found the channel busy: the
/// two failures that another channel can fix.
///
/// * `ECONNREFUSED`: the device does not serve the channel, or
///   another device holds it (the phone's Bose app on a QC Ultra).
/// * `EBUSY`: another connection from this computer holds the channel,
///   or it closed a moment ago. The kernel reports `EBUSY` for 0.16 s
///   after a close on a QC35 II and 0.26 s on a QC Ultra (2026-12-11).
fn is_refused_or_busy(error: &BoseError) -> bool {
    matches!(connect_errno(error), Some(libc::ECONNREFUSED | libc::EBUSY))
}

/// True when a later attempt can fix `error`: a refused or busy
/// channel, a device that did not answer, or a Bluetooth link that was
/// being set up or torn down at the same moment. The kernel reports
/// that last case as `EALREADY` (the link already exists), `ECONNRESET`
/// (the device ended the link) or `ECONNABORTED` (this computer ended
/// it); a QC35 II answered `EALREADY` to 11 of 96 connections opened
/// 0.4 s after a close (2026-12-11).
fn is_worth_retrying(error: &BoseError) -> bool {
    is_refused_or_busy(error)
        || matches!(error, BoseError::Unreachable { .. })
        || matches!(
            connect_errno(error),
            Some(libc::EALREADY | libc::ECONNRESET | libc::ECONNABORTED)
        )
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
                if busy.is_none() && connect_errno(&error) == Some(libc::EBUSY) {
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

fn set_timeout(fd: &OwnedFd, dur: Duration, which: &'static str) -> BoseResult<()> {
    let secs = dur.as_secs() as libc::time_t;
    let usecs = dur.subsec_micros() as libc::suseconds_t;
    let tv = libc::timeval {
        tv_sec: secs,
        tv_usec: usecs,
    };
    // Use libc's named constants rather than hard-coded numbers.
    // Earlier versions of this code hard-coded 0x21 / 0x20 thinking
    // those were SO_SNDTIMEO / SO_RCVTIMEO — they are actually
    // SO_RCVBUFFORCE / SO_SNDBUFFORCE on Linux/glibc, which
    // require CAP_NET_ADMIN. The kernel responds with EPERM to
    // a normal user, which manifests as "Operation not permitted"
    // and makes the whole connection fail. The libc constants
    // (SO_SNDTIMEO = 21 = 0x15, SO_RCVTIMEO = 20 = 0x14) are
    // general socket options and need no privileges.
    let optname = match which {
        "SO_SNDTIMEO" => libc::SO_SNDTIMEO,
        "SO_RCVTIMEO" => libc::SO_RCVTIMEO,
        _ => unreachable!("which must be SO_SNDTIMEO or SO_RCVTIMEO"),
    };
    let res = unsafe {
        libc::setsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            optname,
            &tv as *const _ as *const _,
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        )
    };
    if res < 0 {
        Err(BoseError::SocketTimeout {
            which,
            source: std::io::Error::last_os_error(),
        })
    } else {
        Ok(())
    }
}

/// Build a `sockaddr_rc` for the given Bluetooth address.
///
/// **Byte order quirk.** Our internal [`BdAddr`] stores the
/// address in **MSB-first** (canonical) order — that matches the
/// Bose protocol, which emits and accepts addresses in MSB-first
/// form on the wire. The Linux kernel's `sockaddr_rc.rc_bdaddr`,
/// however, expects the bytes in **LSB-first** order, because
/// libbluetooth's `str2ba()` reverses them on the way in (so
/// `ba->b[0]` is the LSB on x86). The original C code calls
/// `str2ba()` before `connect()`, which produces the LSB-first
/// byte order the kernel wants.
///
/// We mirror that behaviour by reversing the bytes here so the
/// kernel sees the same wire representation the original C
/// produced. The Bose protocol is unaffected: it operates on
/// the MSB-first `BdAddr` directly, never touching this struct.
fn build_sockaddr_rc(addr: BdAddr, channel: u8) -> SockaddrRc {
    let mut reversed = BdAddr::ANY;
    for i in 0..6 {
        // addr.b[0] is the MSB of the canonical address; we want
        // it to land in sockaddr_rc.rc_bdaddr.b[5] so the kernel
        // sees LSB-first.
        reversed.b[i] = addr.b[5 - i];
    }
    SockaddrRc {
        rc_family: AF_BLUETOOTH,
        rc_bdaddr: reversed,
        rc_channel: channel,
    }
}

#[cfg(test)]
mod tests {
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
            fd: OwnedFd::from(socket),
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
