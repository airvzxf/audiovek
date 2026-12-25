//! Error types for the `audiovek` library.
//!
//! Every fallible function returns [`Result<T, BoseError>`]. The C FFI
//! layer converts these to integer error codes (see
//! `BoseError::rc_code`) so C consumers can inspect failure modes
//! without a full Rust unwinder.

use std::fmt;

use crate::connection::ConnectFailure;

/// All errors that can be returned by this crate.
///
/// New variants may come in a release that is not a breaking one, so
/// a `match` on it outside this crate needs a wildcard arm (`_ =>`).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BoseError {
    /// The Bluetooth address string was malformed (failed `bachk`).
    #[error("invalid bluetooth address: {0}")]
    InvalidAddress(String),

    /// Failed to open the RFCOMM socket (`socket(AF_BLUETOOTH, ...)`).
    #[error("failed to open bluetooth socket: {0}")]
    SocketOpen(#[source] std::io::Error),

    /// `setsockopt(SO_SNDTIMEO / SO_RCVTIMEO)` failed.
    #[error("failed to set socket timeout ({which}): {source}")]
    SocketTimeout {
        /// Which socket option failed (`SO_SNDTIMEO` or `SO_RCVTIMEO`).
        which: &'static str,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// `connect()` to the device failed. The text gives the OS error,
    /// except for a busy channel (see [`BoseError::is_channel_busy`]):
    /// it then says that this computer already has a connection to the
    /// device.
    #[error("failed to connect to {address}: {}", connect_text(.source))]
    Connect {
        /// The address we tried to connect to.
        address: String,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// The device did not answer the connection: it is switched off,
    /// out of range, or too busy to answer in time. `connect()` failed
    /// with `EHOSTDOWN` or `ETIMEDOUT`, or got no answer within the
    /// send timeout (`EINPROGRESS`).
    #[error("the device did not answer: it is switched off or out of range")]
    Unreachable {
        /// The address we tried to connect to.
        address: String,
    },

    /// `init_connection` handshake did not match the expected ACK.
    #[error("init_connection failed: device did not acknowledge the handshake")]
    InitFailed,

    /// Short read: the device returned fewer bytes than the
    /// requested fixed-size payload. Mirrors the C code's
    /// `status != receive_n` short-read path.
    #[error("short read: expected {expected} bytes, got {actual}")]
    ShortRead {
        /// How many bytes we asked for.
        expected: usize,
        /// How many the device actually returned.
        actual: isize,
    },

    /// Short write: the kernel accepted fewer bytes than the
    /// request. Mirrors the C code's `status != send_n` short-write
    /// path.
    #[error("short write: expected {expected} bytes, sent {actual}")]
    ShortWrite {
        /// How many bytes we asked for.
        expected: usize,
        /// How many the kernel actually accepted.
        actual: isize,
    },

    /// Masked ACK comparison failed: the device's response did not
    /// match the expected pattern under the protocol mask.
    #[error("device response did not match expected ACK")]
    AckMismatch,

    /// The value echoed by the device after a `set_*` command did
    /// not match what was sent. Mirrors the C `abs(sent - got)`
    /// status paths.
    #[error("device did not confirm setting: sent {sent:?}, got {got:?}")]
    UnconfirmedValue {
        /// What we sent.
        sent: String,
        /// What the device echoed.
        got: String,
    },

    /// The caller passed an out-of-range argument (e.g. an unknown
    /// language string, an auto-off value not in the device's enum).
    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    /// The operation was attempted on a closed connection.
    #[error("connection is closed")]
    Closed,

    /// Catch-all for `std::io::Error`s from `read`/`write`: a device
    /// that did not answer in time (see
    /// [`BoseError::is_no_answer`]), whose text says so instead of
    /// the OS error, or an unexpected error.
    #[error("{}", io_text(.0))]
    Io(#[from] std::io::Error),

    /// The device answered a request with an ERROR packet (for
    /// example a function it does not implement).
    #[error("device returned error 0x{code:02x} for function {block:02x}.{function:02x}")]
    DeviceError {
        /// Function block of the request.
        block: u8,
        /// Function of the request.
        function: u8,
        /// Error code sent by the device.
        code: u8,
    },
}

impl BoseError {
    /// False when the error came before a connection to the device
    /// was open: a malformed address, a socket that could not be set
    /// up, or a `connect()` that failed or got no answer. True for
    /// every other error, such as a handshake that got no reply: the
    /// connection was open, so it was also closed. On a SoundLink
    /// Color II such a connection uses two places (see
    /// [`crate::session_count`]); one that never opened uses none.
    pub fn reached_device(&self) -> bool {
        !matches!(
            self,
            BoseError::InvalidAddress(_)
                | BoseError::SocketOpen(_)
                | BoseError::SocketTimeout { .. }
                | BoseError::Connect { .. }
                | BoseError::Unreachable { .. }
        )
    }

    /// True when the connection is open and the device did not answer,
    /// or did not take the data sent to it, before the socket's timeout
    /// expired: a [`BoseError::Io`] of kind
    /// [`WouldBlock`](std::io::ErrorKind::WouldBlock), which is `EAGAIN`
    /// on Linux and `WSAEWOULDBLOCK` on Windows. It does not say why the
    /// device is silent.
    ///
    /// A command whose final RESULT does not arrive within its own time
    /// limit is of kind [`TimedOut`](std::io::ErrorKind::TimedOut), and
    /// does not count.
    pub fn is_no_answer(&self) -> bool {
        matches!(self, BoseError::Io(e) if is_would_block(e))
    }

    /// True when `connect()` found the channel busy: a
    /// [`BoseError::Connect`] whose OS error is `EBUSY` on Linux or
    /// `WSAEADDRINUSE` on Windows. This computer still has a connection
    /// to the device, open or still closing: another program holds it,
    /// it closed a moment ago, or the device switched itself off and
    /// this computer still keeps the Bluetooth link. It does not say
    /// which of them it is.
    pub fn is_channel_busy(&self) -> bool {
        ConnectFailure::of(self) == Some(ConnectFailure::Busy)
    }

    /// Integer error code for the C FFI. Stable across versions;
    /// new variants append.
    #[doc(hidden)]
    pub fn rc_code(&self) -> i32 {
        match self {
            BoseError::InvalidAddress(_) => -1,
            BoseError::SocketOpen(_) => -2,
            BoseError::SocketTimeout { .. } => -3,
            BoseError::Connect { .. } => -4,
            BoseError::InitFailed => -5,
            BoseError::ShortRead { .. } => -6,
            BoseError::ShortWrite { .. } => -7,
            BoseError::AckMismatch => -8,
            BoseError::UnconfirmedValue { .. } => -9,
            BoseError::InvalidArgument(_) => -10,
            BoseError::Closed => -11,
            BoseError::Io(_) => -12,
            BoseError::DeviceError { .. } => -13,
            BoseError::Unreachable { .. } => -14,
        }
    }
}

/// The text of [`BoseError::Connect`] after the address.
fn connect_text(source: &std::io::Error) -> String {
    if ConnectFailure::of_os_error(source) == Some(ConnectFailure::Busy) {
        "this computer already has a connection to the device, open or still closing".to_string()
    } else {
        source.to_string()
    }
}

/// See [`BoseError::is_no_answer`].
fn is_would_block(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::WouldBlock
}

/// The text of [`BoseError::Io`].
fn io_text(error: &std::io::Error) -> String {
    if is_would_block(error) {
        "the device did not answer in time".to_string()
    } else {
        format!("i/o error: {error}")
    }
}

/// Public convenience: a `Result` alias used throughout the crate.
pub type BoseResult<T> = Result<T, BoseError>;

/// Helper used by the FFI to wrap a formatted `Display` chain into a
/// stable `BoseError::UnconfirmedValue` without leaking the inner
/// types. Used by the `set_*` echo-check paths.
pub(crate) fn unconfirmed(sent: impl fmt::Display, got: impl fmt::Display) -> BoseError {
    BoseError::UnconfirmedValue {
        sent: sent.to_string(),
        got: got.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_errors_after_the_connection_opened_reached_the_device() {
        let address = || "AA:BB:CC:DD:EE:FF".to_string();
        let os = || std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        for error in [
            BoseError::InvalidAddress(address()),
            BoseError::SocketOpen(os()),
            BoseError::SocketTimeout {
                which: "SO_SNDTIMEO",
                source: os(),
            },
            BoseError::Connect {
                address: address(),
                source: os(),
            },
            BoseError::Unreachable { address: address() },
        ] {
            assert!(!error.reached_device(), "{error:?}");
        }
        for error in [
            BoseError::InitFailed,
            BoseError::ShortRead {
                expected: 4,
                actual: 0,
            },
            BoseError::Io(std::io::Error::from(std::io::ErrorKind::WouldBlock)),
            BoseError::AckMismatch,
        ] {
            assert!(error.reached_device(), "{error:?}");
        }
    }

    /// `error` as a [`BoseError::Io`] reads as a device that did not
    /// answer, and is otherwise the same error as before that text.
    fn assert_no_answer(error: std::io::Error) {
        use std::error::Error;
        let (os_code, os_text) = (error.raw_os_error(), error.to_string());
        let error = BoseError::from(error);
        assert_eq!(error.to_string(), "the device did not answer in time");
        assert!(error.is_no_answer());
        assert!(error.reached_device());
        assert_eq!(error.rc_code(), -12);
        assert_eq!(error.source().unwrap().to_string(), os_text);
        let BoseError::Io(io) = error else {
            panic!("not an i/o error: {error:?}");
        };
        assert_eq!(io.kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(io.raw_os_error(), os_code);
    }

    #[test]
    fn an_expired_receive_timeout_reads_as_no_answer() {
        assert_no_answer(std::io::ErrorKind::WouldBlock.into());
        // EAGAIN.
        #[cfg(target_os = "linux")]
        assert_no_answer(std::io::Error::from_raw_os_error(11));
        // WSAEWOULDBLOCK.
        #[cfg(windows)]
        assert_no_answer(std::io::Error::from_raw_os_error(10035));
    }

    #[test]
    fn other_io_errors_show_the_os_error() {
        use std::io::{Error, ErrorKind};
        for (error, text) in [
            (
                Error::new(ErrorKind::TimedOut, "the device sent no final result"),
                "i/o error: the device sent no final result",
            ),
            (ErrorKind::TimedOut.into(), "i/o error: timed out"),
            (
                ErrorKind::ConnectionReset.into(),
                "i/o error: connection reset",
            ),
        ] {
            let error = BoseError::Io(error);
            assert_eq!(error.to_string(), text);
            assert!(!error.is_no_answer(), "{error:?}");
        }
        assert!(!BoseError::InitFailed.is_no_answer());
    }

    fn connect(source: std::io::Error) -> BoseError {
        BoseError::Connect {
            address: "AA:BB:CC:DD:EE:FF".to_string(),
            source,
        }
    }

    #[test]
    fn a_busy_channel_reads_as_a_connection_this_computer_already_has() {
        use std::error::Error;
        let codes: &[i32] = &[
            // EBUSY.
            #[cfg(target_os = "linux")]
            16,
            // WSAEADDRINUSE.
            #[cfg(windows)]
            10048,
        ];
        for &code in codes {
            let os_error = || std::io::Error::from_raw_os_error(code);
            let error = connect(os_error());
            assert_eq!(
                error.to_string(),
                "failed to connect to AA:BB:CC:DD:EE:FF: this computer already has a connection \
                 to the device, open or still closing"
            );
            assert!(error.is_channel_busy());
            // It is otherwise the same error as before that text.
            assert!(!error.is_no_answer());
            assert!(!error.reached_device());
            assert_eq!(error.rc_code(), -4);
            let source = error.source().unwrap();
            let source = source.downcast_ref::<std::io::Error>().unwrap();
            assert_eq!(source.raw_os_error(), Some(code));

            // The same code from a read or a write is not a busy channel.
            let error = BoseError::Io(os_error());
            assert_eq!(error.to_string(), format!("i/o error: {}", os_error()));
            assert!(!error.is_channel_busy());
        }
    }

    #[test]
    fn other_connect_errors_show_the_os_error() {
        use std::io::{Error, ErrorKind};
        let errors: &[fn() -> Error] = &[
            || ErrorKind::ConnectionRefused.into(),
            || Error::other("no code"),
            // ECONNREFUSED.
            #[cfg(target_os = "linux")]
            || Error::from_raw_os_error(111),
            // WSAEHOSTDOWN, a refused channel there.
            #[cfg(windows)]
            || Error::from_raw_os_error(10064),
        ];
        for os_error in errors {
            let error = connect(os_error());
            assert_eq!(
                error.to_string(),
                format!("failed to connect to AA:BB:CC:DD:EE:FF: {}", os_error())
            );
            assert!(!error.is_channel_busy(), "{error:?}");
        }
        assert!(!BoseError::InitFailed.is_channel_busy());
    }

    #[test]
    fn a_device_that_takes_a_request_and_does_not_answer_gives_that_text() {
        use std::io::Read;
        let (mut client, mut device) = crate::test_util::MemoryStream::pair();
        client
            .set_read_timeout(Some(std::time::Duration::from_millis(50)))
            .unwrap();
        let error = crate::protocol::get_battery_level(&mut client).unwrap_err();
        assert_eq!(error.to_string(), "the device did not answer in time");
        assert!(error.is_no_answer());
        // The request did reach the device.
        let mut request = [0u8; 4];
        device.read_exact(&mut request).unwrap();
        assert_eq!(request, [0x02, 0x02, 0x01, 0x00]);
    }
}
