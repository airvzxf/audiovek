//! In-memory transport for tests (feature `test-util`).
//!
//! [`MemoryStream::pair`] returns two connected ends, as
//! `UnixStream::pair` does: what one end writes, the other reads. Each
//! end implements [`BoseIo`], so a test runs the protocol functions on
//! one end while a thread plays the device on the other. It needs no
//! socket and no headset, and it behaves the same on every platform.
//!
//! An end behaves like a connected stream socket in the ways the
//! protocol layer relies on:
//!
//! * a read waits until bytes arrive, the other end closes (the read
//!   then returns 0), or the timeout set with
//!   [`MemoryStream::set_read_timeout`] expires (the read then fails with
//!   [`io::ErrorKind::WouldBlock`], as an expired `SO_RCVTIMEO` does on
//!   Linux);
//! * a read returns every byte waiting, up to the length of its buffer,
//!   so the bytes of several writes can come back in one read;
//! * a write never waits, and fails with [`io::ErrorKind::BrokenPipe`]
//!   once either end is closed for it;
//! * dropping an end closes it, and [`MemoryStream::shutdown`] closes
//!   one direction or both.
//!
//! It is a test tool: its API follows what tests need, and it may change
//! in a minor release without a deprecation first.
//!
//! ```
//! use std::io::{Read, Write};
//!
//! use audiovek::protocol::get_battery_level;
//! use audiovek::test_util::MemoryStream;
//!
//! let (mut client, mut device) = MemoryStream::pair();
//! let fake = std::thread::spawn(move || {
//!     let mut request = [0u8; 4];
//!     device.read_exact(&mut request).unwrap();
//!     assert_eq!(request, [0x02, 0x02, 0x01, 0x00]);
//!     device.write_all(&[0x02, 0x02, 0x03, 0x01, 0x50]).unwrap();
//! });
//! assert_eq!(get_battery_level(&mut client).unwrap(), 0x50);
//! fake.join().unwrap();
//! ```

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::error::BoseResult;
use crate::io::{discard_pending_with, pending_byte, read_full, write_full, BoseIo};

/// The bytes going one way, from the end that writes them to the end
/// that reads them.
#[derive(Debug, Default)]
struct Pipe {
    state: Mutex<PipeState>,
    /// Signalled whenever bytes arrive or an end closes.
    changed: Condvar,
}

#[derive(Debug, Default)]
struct PipeState {
    bytes: VecDeque<u8>,
    /// The writing end is closed: reads return 0 once `bytes` is empty.
    writer_closed: bool,
    /// The reading end is closed: its reads return 0 and writes fail.
    reader_closed: bool,
}

impl PipeState {
    /// Whether a read can return now: bytes are waiting or the stream
    /// has ended.
    fn readable(&self) -> bool {
        !self.bytes.is_empty() || self.writer_closed || self.reader_closed
    }

    /// Move up to `buf.len()` waiting bytes into `buf`; 0 at the end of
    /// the stream.
    fn take(&mut self, buf: &mut [u8]) -> usize {
        if self.reader_closed {
            return 0;
        }
        let n = buf.len().min(self.bytes.len());
        for (slot, byte) in buf.iter_mut().zip(self.bytes.drain(..n)) {
            *slot = byte;
        }
        n
    }
}

impl Pipe {
    /// Lock the state. A test thread that panicked while holding the
    /// lock left the bytes as they were, so the other end goes on.
    fn lock(&self) -> MutexGuard<'_, PipeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn close_writer(&self) {
        self.lock().writer_closed = true;
        self.changed.notify_all();
    }

    fn close_reader(&self) {
        self.lock().reader_closed = true;
        self.changed.notify_all();
    }
}

/// One end of an in-memory connection; see the
/// [module documentation](self).
#[derive(Debug)]
pub struct MemoryStream {
    incoming: Arc<Pipe>,
    outgoing: Arc<Pipe>,
    read_timeout: Option<Duration>,
}

impl MemoryStream {
    /// Two connected ends: what one writes, the other reads.
    pub fn pair() -> (MemoryStream, MemoryStream) {
        let first_to_second = Arc::new(Pipe::default());
        let second_to_first = Arc::new(Pipe::default());
        let first = MemoryStream {
            incoming: Arc::clone(&second_to_first),
            outgoing: Arc::clone(&first_to_second),
            read_timeout: None,
        };
        let second = MemoryStream {
            incoming: first_to_second,
            outgoing: second_to_first,
            read_timeout: None,
        };
        (first, second)
    }

    /// How long a read waits for a byte before it fails with
    /// [`io::ErrorKind::WouldBlock`]. `None`, the default, waits as long
    /// as it takes.
    ///
    /// # Errors
    ///
    /// [`io::ErrorKind::InvalidInput`] for a zero duration, as
    /// [`std::net::TcpStream::set_read_timeout`] gives.
    pub fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        if timeout == Some(Duration::ZERO) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot set a zero read timeout",
            ));
        }
        self.read_timeout = timeout;
        Ok(())
    }

    /// Close this end for reading ([`Shutdown::Read`]: its reads return
    /// 0 and the other end's writes fail), for writing
    /// ([`Shutdown::Write`]: its writes fail and the other end reads 0
    /// once it has read every byte already written), or both.
    ///
    /// # Errors
    ///
    /// None: it returns [`io::Result`] only to match
    /// [`std::net::TcpStream::shutdown`].
    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        if matches!(how, Shutdown::Read | Shutdown::Both) {
            self.incoming.close_reader();
        }
        if matches!(how, Shutdown::Write | Shutdown::Both) {
            self.outgoing.close_writer();
        }
        Ok(())
    }

    /// Read the bytes already waiting without waiting for more:
    /// [`io::ErrorKind::WouldBlock`] when none are and the stream has
    /// not ended.
    fn read_now(&self, buf: &mut [u8]) -> io::Result<usize> {
        let mut state = self.incoming.lock();
        if !state.readable() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(state.take(buf))
    }
}

impl Read for MemoryStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let pipe = &*self.incoming;
        let state = pipe.lock();
        let mut state = match self.read_timeout {
            None => pipe
                .changed
                .wait_while(state, |s| !s.readable())
                .unwrap_or_else(PoisonError::into_inner),
            Some(timeout) => {
                let (state, wait) = pipe
                    .changed
                    .wait_timeout_while(state, timeout, |s| !s.readable())
                    .unwrap_or_else(PoisonError::into_inner);
                if wait.timed_out() {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "the read timeout expired",
                    ));
                }
                state
            }
        };
        Ok(state.take(buf))
    }
}

impl Write for MemoryStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut state = self.outgoing.lock();
        if state.writer_closed || state.reader_closed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the connection is closed",
            ));
        }
        state.bytes.extend(buf);
        drop(state);
        self.outgoing.changed.notify_all();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for MemoryStream {
    fn drop(&mut self) {
        self.incoming.close_reader();
        self.outgoing.close_writer();
    }
}

impl BoseIo for MemoryStream {
    fn bose_read_exact(&mut self, buf: &mut [u8]) -> BoseResult<()> {
        read_full(self, buf)
    }

    fn bose_write_all(&mut self, buf: &[u8]) -> BoseResult<()> {
        write_full(self, buf)
    }

    fn bose_discard_pending(&mut self) -> BoseResult<()> {
        discard_pending_with(|buf| self.read_now(buf))
    }

    fn bose_read_pending_byte(&mut self) -> BoseResult<Option<u8>> {
        let mut byte = [0u8; 1];
        let read = self.read_now(&mut byte);
        pending_byte(read, byte[0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::BoseError;
    use std::thread;
    use std::time::Instant;

    #[test]
    fn bytes_written_on_one_end_are_read_on_the_other() {
        let (mut a, mut b) = MemoryStream::pair();
        a.write_all(&[1, 2, 3]).unwrap();
        b.write_all(&[9]).unwrap();
        let mut buf = [0u8; 3];
        b.read_exact(&mut buf).unwrap();
        assert_eq!(buf, [1, 2, 3]);
        assert_eq!(a.read(&mut buf).unwrap(), 1);
        assert_eq!(buf[0], 9);
    }

    #[test]
    fn a_read_returns_the_bytes_of_several_writes_up_to_its_buffer() {
        let (mut a, mut b) = MemoryStream::pair();
        a.write_all(&[1, 2]).unwrap();
        a.write_all(&[3, 4, 5]).unwrap();
        let mut buf = [0u8; 4];
        assert_eq!(b.read(&mut buf).unwrap(), 4);
        assert_eq!(buf, [1, 2, 3, 4]);
        assert_eq!(b.read(&mut buf).unwrap(), 1);
        assert_eq!(buf[0], 5);
    }

    #[test]
    fn a_read_waits_for_the_bytes_of_another_thread() {
        let (mut a, mut b) = MemoryStream::pair();
        let writer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            a.write_all(&[7]).unwrap();
            a
        });
        let mut buf = [0u8; 1];
        assert_eq!(b.read(&mut buf).unwrap(), 1);
        assert_eq!(buf, [7]);
        drop(writer.join().unwrap());
    }

    #[test]
    fn the_other_end_reads_what_is_left_then_zero_after_a_drop() {
        let (mut a, mut b) = MemoryStream::pair();
        a.write_all(&[1, 2]).unwrap();
        drop(a);
        let mut buf = [0u8; 8];
        assert_eq!(b.read(&mut buf).unwrap(), 2);
        assert_eq!(b.read(&mut buf).unwrap(), 0);
    }

    #[test]
    fn a_waiting_read_returns_zero_when_the_other_end_is_dropped() {
        let (a, mut b) = MemoryStream::pair();
        let closer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            drop(a);
        });
        assert_eq!(b.read(&mut [0u8; 1]).unwrap(), 0);
        closer.join().unwrap();
    }

    #[test]
    fn a_write_fails_once_the_other_end_is_dropped() {
        let (mut a, b) = MemoryStream::pair();
        drop(b);
        let error = a.write(&[1]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn the_read_timeout_gives_would_block() {
        let (_a, mut b) = MemoryStream::pair();
        b.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let start = Instant::now();
        let error = b.read(&mut [0u8; 1]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(start.elapsed() >= Duration::from_millis(50));
    }

    #[test]
    fn a_read_with_a_timeout_returns_bytes_that_arrive_in_time() {
        let (mut a, mut b) = MemoryStream::pair();
        b.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let writer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            a.write_all(&[3]).unwrap();
            a
        });
        let mut buf = [0u8; 1];
        assert_eq!(b.read(&mut buf).unwrap(), 1);
        assert_eq!(buf, [3]);
        drop(writer.join().unwrap());
    }

    #[test]
    fn clearing_the_read_timeout_waits_as_long_as_it_takes() {
        let (mut a, mut b) = MemoryStream::pair();
        b.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
        b.set_read_timeout(None).unwrap();
        let writer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            a.write_all(&[8]).unwrap();
            a
        });
        let mut buf = [0u8; 1];
        assert_eq!(b.read(&mut buf).unwrap(), 1);
        assert_eq!(buf, [8]);
        drop(writer.join().unwrap());
    }

    #[test]
    fn a_zero_read_timeout_is_refused() {
        let (mut a, _b) = MemoryStream::pair();
        let error = a.set_read_timeout(Some(Duration::ZERO)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn shutting_down_both_ways_ends_the_stream_for_both_ends() {
        let (mut a, mut b) = MemoryStream::pair();
        b.write_all(&[1]).unwrap();
        a.shutdown(Shutdown::Both).unwrap();
        assert_eq!(a.read(&mut [0u8; 1]).unwrap(), 0);
        assert_eq!(a.write(&[1]).unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(b.read(&mut [0u8; 1]).unwrap(), 0);
        assert_eq!(b.write(&[1]).unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn shutting_down_reads_ends_them_and_fails_the_other_ends_writes() {
        let (mut a, mut b) = MemoryStream::pair();
        a.shutdown(Shutdown::Read).unwrap();
        assert_eq!(a.read(&mut [0u8; 1]).unwrap(), 0);
        assert_eq!(b.write(&[1]).unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        a.write_all(&[2]).unwrap();
        assert_eq!(b.read(&mut [0u8; 1]).unwrap(), 1);
    }

    #[test]
    fn shutting_down_writes_lets_the_other_end_read_what_was_written() {
        let (mut a, mut b) = MemoryStream::pair();
        a.write_all(&[4, 5]).unwrap();
        a.shutdown(Shutdown::Write).unwrap();
        let mut buf = Vec::new();
        b.read_to_end(&mut buf).unwrap();
        assert_eq!(buf, [4, 5]);
        b.write_all(&[6]).unwrap();
        assert_eq!(a.read(&mut [0u8; 1]).unwrap(), 1);
    }

    #[test]
    fn pending_bytes_are_read_and_dropped_without_waiting() {
        let (mut a, mut b) = MemoryStream::pair();
        assert_eq!(b.bose_read_pending_byte().unwrap(), None);
        b.bose_discard_pending().unwrap();
        a.write_all(&[1, 2, 3]).unwrap();
        assert_eq!(b.bose_read_pending_byte().unwrap(), Some(1));
        b.bose_discard_pending().unwrap();
        assert_eq!(b.bose_read_pending_byte().unwrap(), None);
        drop(a);
        assert_eq!(b.bose_read_pending_byte().unwrap(), None);
        b.bose_discard_pending().unwrap();
    }

    #[test]
    fn read_exact_past_the_end_is_a_short_read() {
        let (mut a, mut b) = MemoryStream::pair();
        a.write_all(&[1]).unwrap();
        drop(a);
        let result = b.bose_read_exact(&mut [0u8; 3]);
        assert!(
            matches!(
                result,
                Err(BoseError::ShortRead {
                    expected: 3,
                    actual: 1
                })
            ),
            "got {result:?}"
        );
    }
}
