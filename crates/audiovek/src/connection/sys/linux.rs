//! Linux backend: a BlueZ RFCOMM socket, driven with `libc`.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::Duration;

use crate::connection::ConnectFailure;
use crate::types::BdAddr;

/// `BTPROTO_RFCOMM` is `3` on Linux/glibc. The `libc` crate does
/// not export it (it's only available with the `extra_traits`
/// feature on a Bluetooth-specific build, which stable Rust does
/// not support). We hard-code the value here and document the
/// source: `include/net/bluetooth/rfcomm.h` defines
/// `#define BTPROTO_RFCOMM 3`.
const BTPROTO_RFCOMM: libc::c_int = 3;

/// `AF_BLUETOOTH` (Linux = 31). We define this here because the
/// `libc` crate does not export AF_BLUETOOTH on every target — only
/// Linux glibc targets get it under feature `extra_traits`, and the
/// `nix` crate does not expose it either.
const AF_BLUETOOTH: libc::sa_family_t = 31;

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
struct SockaddrRc {
    rc_family: libc::sa_family_t,
    rc_bdaddr: BdAddr,
    rc_channel: u8,
}

/// An RFCOMM socket. Dropping it closes it.
#[derive(Debug)]
pub(crate) struct Socket {
    /// Owned file descriptor wrapping the RFCOMM socket. We
    /// intentionally use `OwnedFd` (not a `std::net::TcpStream` or
    /// `File`) because the BlueZ socket type is not exposed as a
    /// standard Rust `Read`/`Write`-implementing type.
    fd: OwnedFd,
}

impl Socket {
    /// Open an RFCOMM socket. We call `libc::socket` directly
    /// because nix's `socket()` with `protocol = None` can pass a
    /// value the kernel doesn't expect for AF_BLUETOOTH, leading to
    /// a confusing `EINVAL` from `connect()` even though the socket
    /// itself opens fine. Hard-coding BTPROTO_RFCOMM (3) is the safe
    /// path; AF_BLUETOOTH (31) is also passed directly so future
    /// glibc renumbering is picked up automatically.
    pub(crate) fn open() -> io::Result<Self> {
        let raw_fd: RawFd =
            unsafe { libc::socket(libc::AF_BLUETOOTH, libc::SOCK_STREAM, BTPROTO_RFCOMM) };
        if raw_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd: OwnedFd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        Ok(Socket { fd })
    }

    /// `SO_SNDTIMEO`. It also limits a blocking `connect()`, which
    /// then fails with `EINPROGRESS`.
    pub(crate) fn set_send_timeout(&mut self, timeout: Duration) -> io::Result<()> {
        self.set_timeout(libc::SO_SNDTIMEO, timeout)
    }

    /// `SO_RCVTIMEO`.
    pub(crate) fn set_receive_timeout(&mut self, timeout: Duration) -> io::Result<()> {
        self.set_timeout(libc::SO_RCVTIMEO, timeout)
    }

    /// Use libc's named constants for `optname` rather than
    /// hard-coded numbers. Earlier versions of this code hard-coded
    /// 0x21 / 0x20 thinking those were SO_SNDTIMEO / SO_RCVTIMEO —
    /// they are actually SO_RCVBUFFORCE / SO_SNDBUFFORCE on
    /// Linux/glibc, which require CAP_NET_ADMIN. The kernel responds
    /// with EPERM to a normal user, which manifests as "Operation not
    /// permitted" and makes the whole connection fail. The libc
    /// constants (SO_SNDTIMEO = 21 = 0x15, SO_RCVTIMEO = 20 = 0x14)
    /// are general socket options and need no privileges.
    fn set_timeout(&self, optname: libc::c_int, timeout: Duration) -> io::Result<()> {
        let tv = libc::timeval {
            tv_sec: timeout.as_secs() as libc::time_t,
            tv_usec: timeout.subsec_micros() as libc::suseconds_t,
        };
        let res = unsafe {
            libc::setsockopt(
                self.fd.as_raw_fd(),
                libc::SOL_SOCKET,
                optname,
                &tv as *const _ as *const _,
                std::mem::size_of::<libc::timeval>() as libc::socklen_t,
            )
        };
        if res < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// Connect to `addr` on RFCOMM `channel`. We build the
    /// `sockaddr_rc` by hand and call `libc::connect` directly
    /// because the `nix` crate's high-level `connect` expects a trait
    /// object implementing `SockaddrLike`, and that trait's
    /// AF_BLUETOOTH implementation is gated behind unstable features
    /// on stable Rust. Byte-level control is also what the kernel
    /// expects (matters: the exact byte order of `sockaddr_rc`).
    pub(crate) fn connect(&mut self, addr: BdAddr, channel: u8) -> io::Result<()> {
        let sockaddr = build_sockaddr_rc(addr, channel);
        let res = unsafe {
            libc::connect(
                self.fd.as_raw_fd(),
                &sockaddr as *const SockaddrRc as *const libc::sockaddr,
                std::mem::size_of::<SockaddrRc>() as libc::socklen_t,
            )
        };
        if res < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// One `read(2)`; waits at most the receive timeout.
    pub(crate) fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr() as *mut _, buf.len()) };
        if n < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(n as usize)
        }
    }

    /// One `write(2)`; waits at most the send timeout.
    pub(crate) fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = unsafe { libc::write(self.fd.as_raw_fd(), buf.as_ptr() as *const _, buf.len()) };
        if n < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(n as usize)
        }
    }

    /// One `recv(MSG_DONTWAIT)`: returns `WouldBlock` at once when
    /// nothing is waiting.
    pub(crate) fn recv_nonblocking(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = unsafe {
            libc::recv(
                self.fd.as_raw_fd(),
                buf.as_mut_ptr() as *mut _,
                buf.len(),
                libc::MSG_DONTWAIT,
            )
        };
        if n < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(n as usize)
        }
    }
}

/// Any socket, so tests can build a [`crate::Connection`] that
/// is never used.
#[cfg(test)]
impl From<OwnedFd> for Socket {
    fn from(fd: OwnedFd) -> Self {
        Socket { fd }
    }
}

/// None: Linux connects to the default channels without asking the
/// device for its serial ports. The fallback from a refused channel 8
/// works here (QC Ultra Headphones, firmware 1.6.7); the 20 s that the
/// next connection takes after it is a Windows matter.
pub(crate) fn serial_port_channels(_addr: BdAddr) -> Vec<u8> {
    Vec::new()
}

/// What the `errno` of a failed `connect()` means; `None` for one
/// that has no meaning of its own, such as `EACCES`.
pub(crate) fn connect_failure(error: &io::Error) -> Option<ConnectFailure> {
    Some(match error.raw_os_error()? {
        // EHOSTDOWN: the page timed out. ETIMEDOUT: the link timed
        // out. EINPROGRESS: no answer within the send timeout, which
        // SO_SNDTIMEO applies to a blocking connect too.
        libc::EHOSTDOWN | libc::ETIMEDOUT | libc::EINPROGRESS => ConnectFailure::Unreachable,
        libc::ECONNREFUSED => ConnectFailure::Refused,
        libc::EBUSY => ConnectFailure::Busy,
        // The Bluetooth link already exists: it is being set up or
        // torn down at the same moment.
        libc::EALREADY => ConnectFailure::Transient,
        libc::ECONNRESET => ConnectFailure::Reset,
        libc::ECONNABORTED => ConnectFailure::Aborted,
        libc::EHOSTUNREACH => ConnectFailure::AdapterOff,
        _ => return None,
    })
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

    #[test]
    fn every_errno_of_a_failed_connect_has_its_meaning() {
        use ConnectFailure::*;
        for (code, failure) in [
            (libc::EHOSTDOWN, Some(Unreachable)),
            (libc::ETIMEDOUT, Some(Unreachable)),
            (libc::EINPROGRESS, Some(Unreachable)),
            (libc::ECONNREFUSED, Some(Refused)),
            (libc::EBUSY, Some(Busy)),
            (libc::EALREADY, Some(Transient)),
            (libc::ECONNRESET, Some(Reset)),
            (libc::ECONNABORTED, Some(Aborted)),
            (libc::EHOSTUNREACH, Some(AdapterOff)),
            (libc::EACCES, None),
            (libc::EBADE, None),
        ] {
            let error = io::Error::from_raw_os_error(code);
            assert_eq!(connect_failure(&error), failure, "os error {code}");
        }
        assert_eq!(connect_failure(&io::Error::other("no errno")), None);
    }

    #[test]
    fn the_sockaddr_holds_the_address_least_significant_byte_first() {
        let addr = BdAddr {
            b: [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff],
        };
        let sockaddr = build_sockaddr_rc(addr, 8);
        assert_eq!(sockaddr.rc_family, 31);
        assert_eq!(sockaddr.rc_bdaddr.b, [0xff, 0xee, 0xdd, 0xcc, 0xbb, 0xaa]);
        assert_eq!(sockaddr.rc_channel, 8);
        assert_eq!(std::mem::size_of::<SockaddrRc>(), 10);
    }
}
