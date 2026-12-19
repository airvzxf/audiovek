//! Backend for the platforms that do not have one yet: no socket can
//! be opened, so every connection fails with
//! [`io::ErrorKind::Unsupported`].

use std::io;
use std::time::Duration;

use crate::connection::ConnectFailure;
use crate::types::BdAddr;

/// An RFCOMM socket, which this platform cannot open: the type has no
/// values, so its methods can never be called.
#[derive(Debug)]
pub(crate) enum Socket {}

impl Socket {
    pub(crate) fn open() -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Bluetooth RFCOMM sockets are not supported on this platform yet",
        ))
    }

    pub(crate) fn set_send_timeout(&mut self, _timeout: Duration) -> io::Result<()> {
        match *self {}
    }

    pub(crate) fn set_receive_timeout(&mut self, _timeout: Duration) -> io::Result<()> {
        match *self {}
    }

    pub(crate) fn connect(&mut self, _addr: BdAddr, _channel: u8) -> io::Result<()> {
        match *self {}
    }

    pub(crate) fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        match *self {}
    }

    pub(crate) fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
        match *self {}
    }

    pub(crate) fn recv_nonblocking(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        match *self {}
    }
}

/// None: no connection is made here.
pub(crate) fn serial_port_channels(_addr: BdAddr) -> Vec<u8> {
    Vec::new()
}

/// No `connect()` can fail here: it never runs.
pub(crate) fn connect_failure(_error: &io::Error) -> Option<ConnectFailure> {
    None
}
