//! The operating system's side of [`super::Connection`]: one backend
//! per platform, each with the same items.
//!
//! * `Socket`: an RFCOMM socket, with `open`, `set_send_timeout`,
//!   `set_receive_timeout`, `connect`, `read`, `write` and
//!   `recv_nonblocking`. Dropping it closes it.
//! * `connect_failure`: what a failed `connect()` means, translated
//!   from the platform's own error code into a [`super::ConnectFailure`].
//!
//! Every backend behaves as the Linux one does, because the callers
//! were written against it:
//!
//! * `connect` gives up after the send timeout, with an error that
//!   `connect_failure` translates to `ConnectFailure::Unreachable`.
//! * `read` and `write` wait at most their timeout, then fail with
//!   [`std::io::ErrorKind::WouldBlock`].
//! * `recv_nonblocking` fails with `WouldBlock` at once when nothing is
//!   waiting.
//!
//! Only Linux (BlueZ) has a backend so far. On every other platform
//! `Socket::open` fails with [`std::io::ErrorKind::Unsupported`], so
//! the crate can still be built there.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(super) use linux::{connect_failure, Socket};

#[cfg(not(target_os = "linux"))]
mod unsupported;
#[cfg(not(target_os = "linux"))]
pub(super) use unsupported::{connect_failure, Socket};
