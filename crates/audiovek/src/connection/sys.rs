//! The operating system's side of [`super::Connection`]: one backend
//! per platform, each with the same items.
//!
//! * `Socket`: an RFCOMM socket, with `open`, `set_send_timeout`,
//!   `set_receive_timeout`, `connect`, `read`, `write` and
//!   `recv_nonblocking`. Dropping it closes it.
//! * `connect_failure`: what a failed `connect()` means, translated
//!   from the platform's own error code into a [`super::ConnectFailure`].
//! * `serial_port_channels`: the RFCOMM channels of the serial ports
//!   (SPP) that a device publishes, tried before the default ones.
//!   Only Windows asks the device; the others give none.
//!
//! Every backend behaves as the Linux one does, because the callers
//! were written against it:
//!
//! * `connect` gives up on a device that does not answer with an error
//!   that `connect_failure` translates to `ConnectFailure::Unreachable`:
//!   after the send timeout on Linux, when the page times out (5.12 s)
//!   on Windows. Windows waits longer for a device that answers, which
//!   can take 20 s there.
//! * `read` and `write` wait at most their timeout, then fail with
//!   [`std::io::ErrorKind::WouldBlock`].
//! * `recv_nonblocking` fails with `WouldBlock` at once when nothing is
//!   waiting.
//!
//! Linux (BlueZ) and Windows (Winsock) have a backend. On every other
//! platform `Socket::open` fails with
//! [`std::io::ErrorKind::Unsupported`], so the crate can still be built
//! there.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(super) use linux::{connect_failure, serial_port_channels, Socket};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use windows::{connect_failure, serial_port_channels, Socket};

#[cfg(not(any(target_os = "linux", windows)))]
mod unsupported;
#[cfg(not(any(target_os = "linux", windows)))]
pub(super) use unsupported::{connect_failure, serial_port_channels, Socket};
