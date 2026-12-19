//! Transport-agnostic IO trait used by the protocol module.
//!
//! The protocol commands in [`crate::protocol`] are generic over
//! any type that implements [`BoseIo`]. Production code uses
//! `Connection` (an RFCOMM socket over Bluetooth); tests use the
//! in-memory `test_util::MemoryStream` pair (feature `test-util`) to
//! simulate the device. Keeping the protocol
//! layer transport-agnostic makes it possible to write
//! deterministic, headless unit tests that exercise every packet
//! path without a physical headset.
//!
//! See [`crate::protocol`] for the trait-bound protocol functions
//! and `tests/protocol_roundtrip.rs` for the integration tests.

use std::io::{Read, Write};

use crate::error::{BoseError, BoseResult};

/// Minimum IO surface required by the protocol layer.
///
/// Implemented by [`crate::connection::Connection`] in production,
/// by `test_util::MemoryStream` (feature `test-util`) in tests, and by
/// `UnixStream` on Unix. The trait is sealed
/// (`Sealed` super-trait) so external crates cannot add new
/// implementations — that keeps the wire-byte guarantees
/// (`bose_read_exact` blocking until the buffer is full, etc.)
/// in this crate's hands.
pub trait BoseIo: Read + Write + private::Sealed {
    /// Read exactly `buf.len()` bytes, blocking until the buffer
    /// is full or EOF is hit (in which case a [`BoseError::ShortRead`]
    /// is returned).
    ///
    /// Named `bose_read_exact` instead of `read_exact` to avoid the
    /// method-name collision with [`std::io::Read::read_exact`]
    /// (which has a different return type: `std::io::Result`
    /// instead of `BoseResult`).
    fn bose_read_exact(&mut self, buf: &mut [u8]) -> BoseResult<()>;

    /// Write all `buf` bytes, retrying on partial writes.
    fn bose_write_all(&mut self, buf: &[u8]) -> BoseResult<()>;

    /// Read and drop every byte that is already waiting, without
    /// blocking. Devices send packets nobody asked for (a second
    /// volume reply, active-source changes, track metadata, late
    /// results of a connect); none of them can be the reply to a
    /// request that has not been sent yet.
    fn bose_discard_pending(&mut self) -> BoseResult<()>;

    /// Read one byte if one is already waiting, without blocking.
    /// `None` when nothing is waiting or the connection is closed.
    fn bose_read_pending_byte(&mut self) -> BoseResult<Option<u8>>;

    /// Send one request: drop whatever is still waiting from earlier
    /// traffic ([`BoseIo::bose_discard_pending`]), then write `packet`.
    /// Every protocol request goes through here, so its reply is the
    /// first thing read after it.
    fn bose_send(&mut self, packet: &[u8]) -> BoseResult<()> {
        self.bose_discard_pending()?;
        self.bose_write_all(packet)
    }

    /// Write `send`, then read `ack.len()` bytes and compare to
    /// `ack` byte-for-byte.
    fn bose_write_check(&mut self, send: &[u8], ack: &[u8]) -> BoseResult<()> {
        self.bose_write_all(send)?;
        let mut got = vec![0u8; ack.len()];
        self.bose_read_exact(&mut got)?;
        if got != ack {
            return Err(BoseError::AckMismatch);
        }
        Ok(())
    }
}

/// [`BoseIo::bose_read_exact`] over any reader: read until `buf` is
/// full, retrying interrupted reads; the end of the stream first is a
/// [`BoseError::ShortRead`].
pub(crate) fn read_full(reader: &mut impl Read, buf: &mut [u8]) -> BoseResult<()> {
    let expected = buf.len();
    let mut got = 0usize;
    while got < expected {
        match reader.read(&mut buf[got..]) {
            Ok(0) => {
                return Err(BoseError::ShortRead {
                    expected,
                    actual: got as isize,
                });
            }
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// [`BoseIo::bose_write_all`] over any writer: write until all of `buf`
/// is written, retrying interrupted writes; a write of 0 bytes is a
/// [`BoseError::ShortWrite`].
pub(crate) fn write_full(writer: &mut impl Write, buf: &[u8]) -> BoseResult<()> {
    let expected = buf.len();
    let mut written = 0usize;
    while written < expected {
        match writer.write(&buf[written..]) {
            Ok(0) => {
                return Err(BoseError::ShortWrite {
                    expected,
                    actual: written as isize,
                });
            }
            Ok(n) => written += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// [`BoseIo::bose_discard_pending`] with `recv`, a read that does not
/// block: read until it gives `WouldBlock` or the end of the stream.
pub(crate) fn discard_pending_with(
    mut recv: impl FnMut(&mut [u8]) -> std::io::Result<usize>,
) -> BoseResult<()> {
    let mut buf = [0u8; 256];
    loop {
        match recv(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
}

/// The byte of a one-byte read that does not block: `None` when nothing
/// was waiting or the connection is closed.
pub(crate) fn pending_byte(read: std::io::Result<usize>, byte: u8) -> BoseResult<Option<u8>> {
    match read {
        Ok(n) => Ok((n > 0).then_some(byte)),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

mod private {
    pub trait Sealed {}
    impl Sealed for crate::connection::Connection {}
    #[cfg(unix)]
    impl Sealed for std::os::unix::net::UnixStream {}
    #[cfg(any(test, feature = "test-util"))]
    impl Sealed for crate::test_util::MemoryStream {}
}

impl BoseIo for crate::connection::Connection {
    fn bose_read_exact(&mut self, buf: &mut [u8]) -> BoseResult<()> {
        read_full(self, buf)
    }

    fn bose_write_all(&mut self, buf: &[u8]) -> BoseResult<()> {
        write_full(self, buf)
    }

    fn bose_read_pending_byte(&mut self) -> BoseResult<Option<u8>> {
        let mut byte = [0u8; 1];
        let read = self.recv_nonblocking(&mut byte);
        pending_byte(read, byte[0])
    }

    fn bose_discard_pending(&mut self) -> BoseResult<()> {
        discard_pending_with(|buf| self.recv_nonblocking(buf))
    }
}

/// [`BoseIo`] over a `UnixStream`, on Unix only.
///
/// Driving a Bose device over a Unix socket is *meaningless* (the
/// device speaks RFCOMM, not Unix-domain), so this impl is only good
/// for tests and harnesses. It stays public for code that already
/// drives the protocol functions over a `UnixStream` pair. The crate's
/// own tests use `test_util::MemoryStream` (feature `test-util`)
/// instead, which works on every platform.
#[cfg(unix)]
impl BoseIo for std::os::unix::net::UnixStream {
    fn bose_read_exact(&mut self, buf: &mut [u8]) -> BoseResult<()> {
        read_full(self, buf)
    }

    fn bose_write_all(&mut self, buf: &[u8]) -> BoseResult<()> {
        write_full(self, buf)
    }

    fn bose_read_pending_byte(&mut self) -> BoseResult<Option<u8>> {
        let mut byte = [0u8; 1];
        self.set_nonblocking(true)?;
        let read = Read::read(self, &mut byte);
        self.set_nonblocking(false)?;
        pending_byte(read, byte[0])
    }

    fn bose_discard_pending(&mut self) -> BoseResult<()> {
        self.set_nonblocking(true)?;
        let result = discard_pending_with(|buf| Read::read(self, buf));
        self.set_nonblocking(false)?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::io;

    /// A reader that gives the results of its script one by one;
    /// `Ok(bytes)` is a read of those bytes.
    struct ScriptedReader(VecDeque<io::Result<Vec<u8>>>);

    impl Read for ScriptedReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let bytes = self.0.pop_front().expect("a read past the script")?;
            buf[..bytes.len()].copy_from_slice(&bytes);
            Ok(bytes.len())
        }
    }

    /// A writer that gives the results of its script one by one.
    struct ScriptedWriter(VecDeque<io::Result<usize>>);

    impl Write for ScriptedWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            self.0.pop_front().expect("a write past the script")
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn error(kind: io::ErrorKind) -> io::Error {
        io::Error::from(kind)
    }

    fn is_io(result: &BoseError, kind: io::ErrorKind) -> bool {
        matches!(result, BoseError::Io(e) if e.kind() == kind)
    }

    #[test]
    fn read_full_retries_interrupted_reads_and_joins_partial_ones() {
        let mut reader = ScriptedReader(VecDeque::from([
            Ok(vec![1]),
            Err(error(io::ErrorKind::Interrupted)),
            Ok(vec![2, 3]),
        ]));
        let mut buf = [0u8; 3];
        read_full(&mut reader, &mut buf).unwrap();
        assert_eq!(buf, [1, 2, 3]);
    }

    #[test]
    fn read_full_reports_the_end_of_the_stream_and_other_errors() {
        let mut reader = ScriptedReader(VecDeque::from([Ok(vec![1]), Ok(vec![])]));
        let result = read_full(&mut reader, &mut [0u8; 2]);
        assert!(
            matches!(
                result,
                Err(BoseError::ShortRead {
                    expected: 2,
                    actual: 1
                })
            ),
            "got {result:?}"
        );
        let mut reader =
            ScriptedReader(VecDeque::from([Err(error(io::ErrorKind::ConnectionReset))]));
        let result = read_full(&mut reader, &mut [0u8; 1]).unwrap_err();
        assert!(is_io(&result, io::ErrorKind::ConnectionReset), "{result:?}");
    }

    #[test]
    fn write_full_retries_interrupted_writes_and_finishes_partial_ones() {
        let mut writer = ScriptedWriter(VecDeque::from([
            Ok(1),
            Err(error(io::ErrorKind::Interrupted)),
            Ok(2),
        ]));
        write_full(&mut writer, &[1, 2, 3]).unwrap();
        assert!(writer.0.is_empty());
    }

    #[test]
    fn write_full_reports_a_zero_write_and_other_errors() {
        let mut writer = ScriptedWriter(VecDeque::from([Ok(2), Ok(0)]));
        let result = write_full(&mut writer, &[1, 2, 3]);
        assert!(
            matches!(
                result,
                Err(BoseError::ShortWrite {
                    expected: 3,
                    actual: 2
                })
            ),
            "got {result:?}"
        );
        let mut writer = ScriptedWriter(VecDeque::from([Err(error(io::ErrorKind::BrokenPipe))]));
        let result = write_full(&mut writer, &[1]).unwrap_err();
        assert!(is_io(&result, io::ErrorKind::BrokenPipe), "{result:?}");
    }

    #[test]
    fn discard_pending_with_reads_until_nothing_waits_or_the_stream_ends() {
        let mut steps = VecDeque::from([
            Ok(3),
            Err(error(io::ErrorKind::Interrupted)),
            Ok(1),
            Err(error(io::ErrorKind::WouldBlock)),
        ]);
        discard_pending_with(|_| steps.pop_front().unwrap()).unwrap();
        assert!(steps.is_empty());

        let mut steps = VecDeque::from([Ok(2), Ok(0), Ok(9)]);
        discard_pending_with(|_| steps.pop_front().unwrap()).unwrap();
        assert_eq!(steps.len(), 1, "it stops at the end of the stream");

        let result =
            discard_pending_with(|_| Err(error(io::ErrorKind::ConnectionReset))).unwrap_err();
        assert!(is_io(&result, io::ErrorKind::ConnectionReset), "{result:?}");
    }

    #[test]
    fn pending_byte_is_none_when_nothing_waits_or_the_stream_ended() {
        assert_eq!(pending_byte(Ok(1), 0x42).unwrap(), Some(0x42));
        assert_eq!(pending_byte(Ok(0), 0x42).unwrap(), None);
        assert_eq!(
            pending_byte(Err(error(io::ErrorKind::WouldBlock)), 0).unwrap(),
            None
        );
        assert_eq!(
            pending_byte(Err(error(io::ErrorKind::Interrupted)), 0).unwrap(),
            None
        );
        let result = pending_byte(Err(error(io::ErrorKind::ConnectionReset)), 0).unwrap_err();
        assert!(is_io(&result, io::ErrorKind::ConnectionReset), "{result:?}");
    }

    #[cfg(unix)]
    mod unix_stream {
        use super::*;
        use std::os::unix::net::UnixStream;
        use std::thread;
        use std::time::Duration;

        #[test]
        fn a_unix_stream_pair_carries_requests_and_replies() {
            let (mut client, mut device) = UnixStream::pair().unwrap();
            client.bose_write_all(&[0x02, 0x02, 0x01, 0x00]).unwrap();
            let mut request = [0u8; 4];
            device.bose_read_exact(&mut request).unwrap();
            assert_eq!(request, [0x02, 0x02, 0x01, 0x00]);

            assert_eq!(client.bose_read_pending_byte().unwrap(), None);
            device.write_all(&[0xaa, 0xbb, 0xcc]).unwrap();
            assert_eq!(client.bose_read_pending_byte().unwrap(), Some(0xaa));
            client.bose_discard_pending().unwrap();
            assert_eq!(client.bose_read_pending_byte().unwrap(), None);

            device.write_all(&[0x01]).unwrap();
            drop(device);
            let result = client.bose_read_exact(&mut [0u8; 2]);
            assert!(
                matches!(
                    result,
                    Err(BoseError::ShortRead {
                        expected: 2,
                        actual: 1
                    })
                ),
                "got {result:?}"
            );
        }

        #[test]
        fn a_unix_stream_blocks_again_after_the_reads_that_do_not() {
            let (mut client, mut device) = UnixStream::pair().unwrap();
            client.bose_discard_pending().unwrap();
            assert_eq!(client.bose_read_pending_byte().unwrap(), None);
            let writer = thread::spawn(move || {
                thread::sleep(Duration::from_millis(50));
                device.write_all(&[0x07]).unwrap();
                device
            });
            // A stream left non-blocking would fail at once with
            // `WouldBlock` instead of waiting for the byte.
            let mut byte = [0u8; 1];
            client.bose_read_exact(&mut byte).unwrap();
            assert_eq!(byte, [0x07]);
            drop(writer.join().unwrap());
        }
    }
}
