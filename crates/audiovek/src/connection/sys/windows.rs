//! Windows backend: a Winsock RFCOMM socket (`AF_BTH`), driven with
//! `windows-sys`.
//!
//! The socket is non-blocking from the start, and every wait that can
//! expire is a `select()`. Winsock's own timeouts are not used: they do
//! not limit a blocking `connect()`, and Microsoft documents that a
//! socket whose `SO_RCVTIMEO` or `SO_SNDTIMEO` expired is left in an
//! indeterminate state and should be closed, while the callers keep
//! reading from a socket after a read timed out.
//!
//! The channels to try come from the device's service records (SDP)
//! when it publishes serial ports: see [`serial_port_channels`].

use std::io;
use std::os::windows::io::{AsRawSocket, FromRawSocket, OwnedSocket, RawSocket};
use std::ptr;
use std::time::Duration;

use windows_sys::core::GUID;
use windows_sys::Win32::Devices::Bluetooth::{AF_BTH, BTHPROTO_RFCOMM, NS_BTH, SOCKADDR_BTH};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Networking::WinSock::{
    connect, getsockopt, ioctlsocket, recv, select, send, socket, WSACleanup, WSAGetLastError,
    WSALookupServiceBeginW, WSALookupServiceEnd, WSALookupServiceNextW, WSAStartup, CSADDR_INFO,
    FD_SET, FD_SETSIZE, FIONBIO, INVALID_SOCKET, LUP_FLUSHCACHE, LUP_RETURN_ADDR, SOCKADDR, SOCKET,
    SOCKET_ERROR, SOCK_STREAM, SOL_SOCKET, SO_ERROR, TIMEVAL, WSADATA, WSAEADDRINUSE,
    WSAECONNABORTED, WSAECONNREFUSED, WSAECONNRESET, WSAEDISCON, WSAEFAULT, WSAEHOSTDOWN,
    WSAENETDOWN, WSAENETUNREACH, WSAENOMORE, WSAETIMEDOUT, WSAEWOULDBLOCK, WSAQUERYSETW,
    WSA_E_NO_MORE,
};

use crate::connection::ConnectFailure;
use crate::types::BdAddr;

/// How long `connect` waits at most. Not the send timeout, which limits
/// a connect on Linux: Windows already gives up on a device that does
/// not answer when its page times out (5.12 s), while a device that
/// does answer can take longer. Right after a QC Ultra Headphones
/// refused channel 8, a connection to its channel 2 took 20.1 s in 4 of
/// 5 tries and a refusal up to 21.8 s; on its own, channel 2 connected
/// in about 1 s (firmware 1.6.7, Windows 11, 2026-12-19). This limit
/// only stops a connect that Windows never ends, seen once after 60 s.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// One use of Winsock by this process: `WSAStartup` when made,
/// `WSACleanup` when dropped. Winsock counts them, so this is safe
/// whatever else the process does with Winsock, the program that loads
/// the C library included.
#[derive(Debug)]
struct Winsock(());

impl Winsock {
    fn start() -> io::Result<Self> {
        let mut data = std::mem::MaybeUninit::<WSADATA>::uninit();
        // Version 2.2, the current one since Windows 98.
        let code = unsafe { WSAStartup(0x0202, data.as_mut_ptr()) };
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code));
        }
        Ok(Winsock(()))
    }
}

impl Drop for Winsock {
    fn drop(&mut self) {
        unsafe { WSACleanup() };
    }
}

/// An RFCOMM socket. Dropping it closes it.
#[derive(Debug)]
pub(crate) struct Socket {
    /// The non-blocking socket. Fields are dropped in order, so it is
    /// closed before `_winsock` lets Winsock go.
    socket: OwnedSocket,
    /// How long `write` waits; `None` waits as long as it takes.
    send_timeout: Option<Duration>,
    /// How long `read` waits; `None` waits as long as it takes.
    receive_timeout: Option<Duration>,
    _winsock: Winsock,
}

impl Socket {
    /// Open a non-blocking RFCOMM socket.
    pub(crate) fn open() -> io::Result<Self> {
        Self::new(i32::from(AF_BTH), SOCK_STREAM, BTHPROTO_RFCOMM as i32)
    }

    /// Open a non-blocking socket of any kind: the tests use TCP.
    fn new(family: i32, kind: i32, protocol: i32) -> io::Result<Self> {
        let winsock = Winsock::start()?;
        let raw = unsafe { socket(family, kind, protocol) };
        if raw == INVALID_SOCKET {
            return Err(last_error());
        }
        // SAFETY: `raw` is a socket that nothing else owns.
        let socket = unsafe { OwnedSocket::from_raw_socket(raw as RawSocket) };
        let mut nonblocking: u32 = 1;
        if unsafe { ioctlsocket(raw, FIONBIO, &mut nonblocking) } == SOCKET_ERROR {
            return Err(last_error());
        }
        Ok(Socket {
            socket,
            send_timeout: None,
            receive_timeout: None,
            _winsock: winsock,
        })
    }

    /// How long `write` waits. As with `SO_SNDTIMEO` on Linux, zero
    /// waits as long as it takes. Unlike on Linux, it does not limit
    /// `connect`, which waits at most [`CONNECT_TIMEOUT`].
    pub(crate) fn set_send_timeout(&mut self, timeout: Duration) -> io::Result<()> {
        self.send_timeout = (!timeout.is_zero()).then_some(timeout);
        Ok(())
    }

    /// How long `read` waits. As with `SO_RCVTIMEO` on Linux, zero
    /// waits as long as it takes.
    pub(crate) fn set_receive_timeout(&mut self, timeout: Duration) -> io::Result<()> {
        self.receive_timeout = (!timeout.is_zero()).then_some(timeout);
        Ok(())
    }

    /// Connect to `addr` on RFCOMM `channel`, waiting at most
    /// [`CONNECT_TIMEOUT`]. When that runs out, fails with
    /// `WSAETIMEDOUT`, which is also what Winsock gives for a device
    /// that does not answer.
    pub(crate) fn connect(&mut self, addr: BdAddr, channel: u8) -> io::Result<()> {
        let sockaddr = build_sockaddr_bth(addr, channel);
        self.connect_to(
            &sockaddr as *const SOCKADDR_BTH as *const SOCKADDR,
            std::mem::size_of::<SOCKADDR_BTH>(),
        )
    }

    /// Connect to the address `sockaddr` of `len` bytes, as
    /// [`Socket::connect`] does.
    fn connect_to(&mut self, sockaddr: *const SOCKADDR, len: usize) -> io::Result<()> {
        if unsafe { connect(self.raw(), sockaddr, len as i32) } == 0 {
            return Ok(());
        }
        let error = last_error();
        if error.raw_os_error() != Some(WSAEWOULDBLOCK) {
            // Some failures come at once, such as `WSAENETDOWN` from
            // a Bluetooth radio that is switched off.
            return Err(error);
        }
        // A failed connection shows in `exceptfds`, not in `writefds`
        // as it does on Linux.
        let ready = self.select(Wait::Connected, Some(CONNECT_TIMEOUT))?;
        if !ready.writable && !ready.failed {
            return Err(io::Error::from_raw_os_error(WSAETIMEDOUT));
        }
        match self.socket_error()? {
            0 if ready.writable => Ok(()),
            0 => Err(io::Error::other("connect() failed without an error code")),
            code => Err(io::Error::from_raw_os_error(code)),
        }
    }

    /// One `recv()`, waiting at most the receive timeout; fails with
    /// `WSAEWOULDBLOCK` when that runs out.
    pub(crate) fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.recv_nonblocking(buf) {
            Err(error) if error.raw_os_error() == Some(WSAEWOULDBLOCK) => {
                if !self.select(Wait::Readable, self.receive_timeout)?.readable {
                    return Err(error);
                }
                self.recv_nonblocking(buf)
            }
            result => result,
        }
    }

    /// One `send()`, waiting at most the send timeout; fails with
    /// `WSAEWOULDBLOCK` when that runs out.
    pub(crate) fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self.send_nonblocking(buf) {
            Err(error) if error.raw_os_error() == Some(WSAEWOULDBLOCK) => {
                if !self.select(Wait::Writable, self.send_timeout)?.writable {
                    return Err(error);
                }
                self.send_nonblocking(buf)
            }
            result => result,
        }
    }

    /// One `recv()`: returns `WouldBlock` at once when nothing is
    /// waiting.
    pub(crate) fn recv_nonblocking(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = i32::try_from(buf.len()).unwrap_or(i32::MAX);
        let n = unsafe { recv(self.raw(), buf.as_mut_ptr(), len, 0) };
        if n != SOCKET_ERROR {
            return Ok(n as usize);
        }
        match last_error() {
            // The other end closed the connection in order, which a
            // stream reports as 0 bytes.
            error if error.raw_os_error() == Some(WSAEDISCON) => Ok(0),
            error => Err(error),
        }
    }

    /// One `send()`: returns `WouldBlock` at once when it cannot send.
    fn send_nonblocking(&mut self, buf: &[u8]) -> io::Result<usize> {
        let len = i32::try_from(buf.len()).unwrap_or(i32::MAX);
        let n = unsafe { send(self.raw(), buf.as_ptr(), len, 0) };
        if n == SOCKET_ERROR {
            Err(last_error())
        } else {
            Ok(n as usize)
        }
    }

    /// Wait at most `timeout`, as long as it takes with `None`, until
    /// the socket is ready for `wait`. Says nothing is ready when the
    /// time ran out.
    fn select(&self, wait: Wait, timeout: Option<Duration>) -> io::Result<Ready> {
        let (readable, writable, failed) = match wait {
            Wait::Readable => (true, false, false),
            Wait::Writable => (false, true, false),
            Wait::Connected => (false, true, true),
        };
        let raw = self.raw();
        let just_this_socket = || {
            let mut fd_array = [0; FD_SETSIZE as usize];
            fd_array[0] = raw;
            FD_SET {
                fd_count: 1,
                fd_array,
            }
        };
        let mut read_set = just_this_socket();
        let mut write_set = just_this_socket();
        let mut except_set = just_this_socket();
        let pointer = |set: &mut FD_SET, wanted: bool| {
            if wanted {
                set as *mut FD_SET
            } else {
                ptr::null_mut()
            }
        };
        let timeval = timeout.map(timeval);
        let timeval = timeval
            .as_ref()
            .map_or(ptr::null(), |timeval| timeval as *const TIMEVAL);
        let res = unsafe {
            // The first argument is ignored: it is there for Berkeley
            // sockets.
            select(
                0,
                pointer(&mut read_set, readable),
                pointer(&mut write_set, writable),
                pointer(&mut except_set, failed),
                timeval,
            )
        };
        if res == SOCKET_ERROR {
            return Err(last_error());
        }
        // `select` leaves in each set only the sockets that are ready.
        Ok(Ready {
            readable: readable && read_set.fd_count > 0,
            writable: writable && write_set.fd_count > 0,
            failed: failed && except_set.fd_count > 0,
        })
    }

    /// The error of the last failed operation on the socket, such as a
    /// `connect()` that ran in the background; 0 for none.
    fn socket_error(&self) -> io::Result<i32> {
        let mut code: i32 = 0;
        let mut len = std::mem::size_of::<i32>() as i32;
        let res = unsafe {
            getsockopt(
                self.raw(),
                SOL_SOCKET,
                SO_ERROR,
                &mut code as *mut i32 as *mut u8,
                &mut len,
            )
        };
        if res == SOCKET_ERROR {
            Err(last_error())
        } else {
            Ok(code)
        }
    }

    fn raw(&self) -> SOCKET {
        self.socket.as_raw_socket() as SOCKET
    }
}

/// What [`Socket::select`] waits for.
#[derive(Debug, Clone, Copy)]
enum Wait {
    /// Bytes to read, the end of the stream, or a broken connection.
    Readable,
    /// Room to send.
    Writable,
    /// The end of a `connect()` that runs in the background, whether
    /// it connected or failed.
    Connected,
}

/// What [`Socket::select`] found the socket ready for.
#[derive(Debug, Clone, Copy)]
struct Ready {
    readable: bool,
    writable: bool,
    /// A `connect()` failed.
    failed: bool,
}

/// The error of the last failed Winsock call.
fn last_error() -> io::Error {
    io::Error::from_raw_os_error(unsafe { WSAGetLastError() })
}

/// `timeout` as `select()` takes it.
fn timeval(timeout: Duration) -> TIMEVAL {
    TIMEVAL {
        tv_sec: i32::try_from(timeout.as_secs()).unwrap_or(i32::MAX),
        // Below 1,000,000, so it fits.
        tv_usec: timeout.subsec_micros() as i32,
    }
}

/// What the Winsock error of a failed `connect()` means; `None` for one
/// that has no meaning of its own, such as `WSAEACCES`. Measured on a
/// QC35 II and a QC Ultra Headphones with an Intel AC 9260 adapter on
/// Windows 11 (2026-12-18).
pub(crate) fn connect_failure(error: &io::Error) -> Option<ConnectFailure> {
    Some(match error.raw_os_error()? {
        // The device does not serve the channel, or another device holds
        // it. Linux says `ECONNREFUSED` for both: taking this for a
        // device that is down would keep a QC Ultra from falling back
        // from channel 8 to 2.
        WSAEHOSTDOWN => ConnectFailure::Refused,
        // Not seen, but it can only mean the same.
        WSAECONNREFUSED => ConnectFailure::Refused,
        // Another connection from this computer holds the channel.
        WSAEADDRINUSE => ConnectFailure::Busy,
        // No answer: the page timed out (5.12 s), or `CONNECT_TIMEOUT`
        // ran out first.
        WSAETIMEDOUT => ConnectFailure::Unreachable,
        // The Bluetooth link was being set up or torn down at the same
        // moment, as `EALREADY` on Linux. It is not a radio that is off.
        WSAENETUNREACH => ConnectFailure::Transient,
        WSAECONNRESET => ConnectFailure::Reset,
        WSAECONNABORTED => ConnectFailure::Aborted,
        // The Bluetooth radio is switched off, or the adapter disabled.
        WSAENETDOWN => ConnectFailure::AdapterOff,
        _ => return None,
    })
}

/// The Serial Port Profile's service class, `0x1101` in the Bluetooth
/// base UUID.
const SERIAL_PORT_CLASS: GUID = GUID::from_u128(0x0000_1101_0000_1000_8000_0080_5f9b_34fb);

/// The L2CAP protocol, `0x0100` in the Bluetooth base UUID: every
/// service record lists it, so a lookup for it finds them all.
const L2CAP_PROTOCOL: GUID = GUID::from_u128(0x0000_0100_0000_1000_8000_0080_5f9b_34fb);

/// The largest record [`lookup_services`] makes room for. A service
/// record of a headphone takes a few hundred bytes; a bigger size from
/// Winsock is taken as an error.
const MAX_RECORD_SIZE: usize = 1 << 20;

/// The RFCOMM channels of the serial ports (SPP) that the device at
/// `addr` publishes in its service records, in their order; none when
/// it publishes none or the lookup fails. Windows keeps the records of a
/// device whose services it has set up, so they are looked up there
/// first, and on the device only when Windows has none of its records.
/// Looking up the serial ports on the device added nothing to what
/// Windows keeps (QC35 II, QC Ultra), so for a device Windows has no
/// records of, every connection asks the device.
///
/// Measured on Windows 11 (2026-12-19): a QC Ultra Headphones
/// (firmware 1.6.7) publishes its channels 1 and 2, and connects to
/// either in under 0.1 s, while a connection to channel 2 right after
/// it refused channel 8 took 20.1 s. A QC35 II (firmware 4.8.1)
/// publishes no serial port, its channel 8 included; asking it takes
/// 0.35 to 0.76 s, and the records Windows keeps take 1 to 4 ms. A
/// SoundLink Color II (firmware 4.0.1, 2026-12-21) publishes no serial
/// port either, and connects to channel 8.
pub(crate) fn serial_port_channels(addr: BdAddr) -> Vec<u8> {
    let kept = lookup_services(addr, &SERIAL_PORT_CLASS, 0).unwrap_or_default();
    let channels = rfcomm_channels(kept);
    if !channels.is_empty() {
        return channels;
    }
    // Windows has the device's records, and no serial port among them:
    // the device would say the same, later.
    if lookup_services(addr, &L2CAP_PROTOCOL, 0).is_ok_and(|services| !services.is_empty()) {
        return Vec::new();
    }
    rfcomm_channels(lookup_services(addr, &SERIAL_PORT_CLASS, LUP_FLUSHCACHE).unwrap_or_default())
}

/// Where a service record says its service is: its protocol
/// (`BTHPROTO_RFCOMM` or `BTHPROTO_L2CAP`) and its port, the RFCOMM
/// channel or the L2CAP PSM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Service {
    protocol: i32,
    port: u32,
}

/// The services of the records of `addr` that list `class`, from one
/// service lookup in the records Windows keeps, or on the device with
/// `LUP_FLUSHCACHE` in `flags`.
fn lookup_services(addr: BdAddr, class: &GUID, flags: u32) -> io::Result<Vec<Service>> {
    let _winsock = Winsock::start()?;
    let mut class = *class;
    let mut context = lookup_context(addr);
    let restrictions = WSAQUERYSETW {
        dwSize: std::mem::size_of::<WSAQUERYSETW>() as u32,
        lpServiceClassId: &mut class,
        dwNameSpace: NS_BTH,
        lpszContext: context.as_mut_ptr(),
        ..Default::default()
    };
    let mut handle: HANDLE = ptr::null_mut();
    let flags = flags | LUP_RETURN_ADDR;
    if unsafe { WSALookupServiceBeginW(&restrictions, flags, &mut handle) } == SOCKET_ERROR {
        return Err(last_error());
    }
    let lookup = Lookup(handle);
    let mut services = Vec::new();
    // `u64`, so that the `WSAQUERYSETW` at its start is aligned.
    let mut buffer = vec![0u64; 512];
    loop {
        let size = buffer.len() * std::mem::size_of::<u64>();
        let mut len = u32::try_from(size).unwrap_or(u32::MAX);
        let result = buffer.as_mut_ptr().cast::<WSAQUERYSETW>();
        if unsafe { WSALookupServiceNextW(lookup.0, flags, &mut len, result) } == SOCKET_ERROR {
            let needed = len as usize;
            match unsafe { WSAGetLastError() } {
                WSA_E_NO_MORE | WSAENOMORE => break,
                // The buffer is too small for the next record: `len`
                // says how big it has to be.
                WSAEFAULT if needed > size && needed <= MAX_RECORD_SIZE => {
                    buffer.resize(needed.div_ceil(std::mem::size_of::<u64>()), 0);
                    continue;
                }
                code => return Err(io::Error::from_raw_os_error(code)),
            }
        }
        // SAFETY: Winsock wrote a `WSAQUERYSETW` at the start of
        // `buffer`, whose pointers point into `buffer`.
        let record = unsafe { &*result };
        if record.lpcsaBuffer.is_null() {
            continue;
        }
        let addresses = unsafe {
            std::slice::from_raw_parts::<CSADDR_INFO>(
                record.lpcsaBuffer,
                record.dwNumberOfCsAddrs as usize,
            )
        };
        for address in addresses {
            let remote = address.RemoteAddr;
            let fits = usize::try_from(remote.iSockaddrLength)
                .is_ok_and(|len| len >= std::mem::size_of::<SOCKADDR_BTH>());
            if remote.lpSockaddr.is_null() || !fits {
                continue;
            }
            // Read unaligned: the struct is packed.
            let sockaddr = unsafe { ptr::read_unaligned(remote.lpSockaddr.cast::<SOCKADDR_BTH>()) };
            if sockaddr.addressFamily != AF_BTH {
                continue;
            }
            services.push(Service {
                protocol: address.iProtocol,
                port: sockaddr.port,
            });
        }
    }
    Ok(services)
}

/// The context of a service lookup for the device at `addr`: its
/// address as printed, in parentheses, as a null-terminated UTF-16
/// string.
fn lookup_context(addr: BdAddr) -> Vec<u16> {
    let printed = addr.b.map(|b| format!("{b:02X}")).join(":");
    format!("({printed})")
        .encode_utf16()
        .chain(Some(0))
        .collect()
}

/// A service lookup that is ended when dropped.
struct Lookup(HANDLE);

impl Drop for Lookup {
    fn drop(&mut self) {
        unsafe { WSALookupServiceEnd(self.0) };
    }
}

/// The RFCOMM channels among `services`, 1 to 30, each once, in order.
/// An L2CAP service's port is a PSM, not a channel: a QC Ultra
/// Headphones has its audio on PSM 25 and its remote control on 23.
fn rfcomm_channels(services: impl IntoIterator<Item = Service>) -> Vec<u8> {
    let mut channels = Vec::new();
    for service in services {
        if service.protocol != BTHPROTO_RFCOMM as i32 {
            continue;
        }
        if let Ok(channel @ 1..=30) = u8::try_from(service.port) {
            if !channels.contains(&channel) {
                channels.push(channel);
            }
        }
    }
    channels
}

/// Build a `SOCKADDR_BTH` for `addr` on RFCOMM `channel`. Winsock takes
/// the address as a number whose most significant byte is the first
/// one printed, `0xAABBCCDDEEFF` for "AA:BB:CC:DD:EE:FF", and the
/// channel as the port, with no service class.
fn build_sockaddr_bth(addr: BdAddr, channel: u8) -> SOCKADDR_BTH {
    SOCKADDR_BTH {
        addressFamily: AF_BTH,
        btAddr: addr.b.iter().fold(0, |acc, &b| acc << 8 | u64::from(b)),
        port: u32::from(channel),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::time::Instant;

    use windows_sys::Win32::Devices::Bluetooth::BTHPROTO_L2CAP;
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET, IN_ADDR, IN_ADDR_0, IPPROTO_TCP, SOCKADDR_IN, WSAEACCES,
    };

    use super::*;
    use crate::connection::{
        connect_error, with_channel_fallback, with_connect_retries, CONNECT_ATTEMPTS,
        CONNECT_DEADLINE, DEFAULT_CHANNELS,
    };
    use crate::error::BoseError;

    #[test]
    fn every_winsock_error_of_a_failed_connect_has_its_meaning() {
        use ConnectFailure::*;
        for (code, failure) in [
            (WSAEHOSTDOWN, Some(Refused)),
            (WSAECONNREFUSED, Some(Refused)),
            (WSAEADDRINUSE, Some(Busy)),
            (WSAETIMEDOUT, Some(Unreachable)),
            (WSAENETUNREACH, Some(Transient)),
            (WSAECONNRESET, Some(Reset)),
            (WSAECONNABORTED, Some(Aborted)),
            (WSAENETDOWN, Some(AdapterOff)),
            (WSAEACCES, None),
            (WSAEWOULDBLOCK, None),
        ] {
            let error = io::Error::from_raw_os_error(code);
            assert_eq!(connect_failure(&error), failure, "os error {code}");
        }
        assert_eq!(connect_failure(&io::Error::other("no code")), None);
    }

    fn os_error(code: i32) -> BoseError {
        connect_error("AA:BB:CC:DD:EE:FF", io::Error::from_raw_os_error(code))
    }

    /// The channels `with_channel_fallback` tries when every attempt
    /// fails with `code`.
    fn channels_tried(code: i32) -> Vec<u8> {
        let mut tried = Vec::new();
        let _ = with_channel_fallback(&DEFAULT_CHANNELS, |channel| {
            tried.push(channel);
            Err(os_error(code))
        });
        tried
    }

    #[test]
    fn a_channel_without_the_service_falls_back_to_the_other_channels() {
        assert_eq!(channels_tried(WSAEHOSTDOWN), [8, 2, 1]);
        assert_eq!(channels_tried(WSAEADDRINUSE), [8, 2, 1]);
        assert_eq!(channels_tried(WSAETIMEDOUT), [8]);
        assert_eq!(channels_tried(WSAENETDOWN), [8]);
    }

    /// How many times `with_connect_retries` runs `connect` when every
    /// attempt fails with `code`.
    fn attempts(code: i32) -> usize {
        let mut attempts = 0;
        let _ = with_connect_retries(Duration::ZERO, CONNECT_DEADLINE, || {
            attempts += 1;
            Err(os_error(code))
        });
        attempts
    }

    #[test]
    fn only_a_radio_that_is_off_is_not_retried() {
        for code in [
            WSAEHOSTDOWN,
            WSAEADDRINUSE,
            WSAETIMEDOUT,
            WSAENETUNREACH,
            WSAECONNRESET,
            WSAECONNABORTED,
        ] {
            assert_eq!(attempts(code), CONNECT_ATTEMPTS, "os error {code}");
        }
        assert_eq!(attempts(WSAENETDOWN), 1);
        assert_eq!(attempts(WSAEACCES), 1);
    }

    #[test]
    fn an_unanswered_connect_is_unreachable() {
        assert!(matches!(
            os_error(WSAETIMEDOUT),
            BoseError::Unreachable { .. }
        ));
    }

    #[test]
    fn the_sockaddr_holds_the_address_as_printed() {
        let addr = BdAddr {
            b: [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff],
        };
        let sockaddr = build_sockaddr_bth(addr, 8);
        // Copied out first: the struct is packed.
        let (family, bt_addr, port) = (sockaddr.addressFamily, sockaddr.btAddr, sockaddr.port);
        assert_eq!(family, 32);
        assert_eq!(bt_addr, 0xaabb_ccdd_eeff);
        assert_eq!(port, 8);
        let class = sockaddr.serviceClassId;
        let (data1, data2, data3, data4) = (class.data1, class.data2, class.data3, class.data4);
        assert_eq!((data1, data2, data3, data4), (0, 0, 0, [0; 8]));
        assert_eq!(std::mem::size_of::<SOCKADDR_BTH>(), 30);
    }

    fn rfcomm(port: u32) -> Service {
        Service {
            protocol: BTHPROTO_RFCOMM as i32,
            port,
        }
    }

    #[test]
    fn only_rfcomm_channels_are_kept_each_once() {
        assert_eq!(rfcomm_channels([rfcomm(1), rfcomm(2)]), [1, 2]);
        let ports = [2, 0, 31, 2, 1, 0x1_0002].map(rfcomm);
        assert_eq!(rfcomm_channels(ports), [2, 1]);
        assert!(rfcomm_channels([]).is_empty());
    }

    #[test]
    fn the_psm_of_an_l2cap_service_is_not_a_channel() {
        let l2cap = |port| Service {
            protocol: BTHPROTO_L2CAP as i32,
            port,
        };
        assert_eq!(rfcomm_channels([l2cap(25), rfcomm(2), l2cap(23)]), [2]);
    }

    /// `(data1, data2, data3)` of `guid`, after checking that its
    /// `data4` is that of the Bluetooth base UUID.
    fn base_uuid_fields(guid: GUID) -> (u32, u16, u16) {
        let GUID {
            data1,
            data2,
            data3,
            data4,
        } = guid;
        assert_eq!(data4, [0x80, 0x00, 0x00, 0x80, 0x5f, 0x9b, 0x34, 0xfb]);
        (data1, data2, data3)
    }

    #[test]
    fn the_serial_port_class_is_0x1101() {
        assert_eq!(base_uuid_fields(SERIAL_PORT_CLASS), (0x1101, 0, 0x1000));
    }

    #[test]
    fn the_l2cap_protocol_is_0x0100() {
        assert_eq!(base_uuid_fields(L2CAP_PROTOCOL), (0x0100, 0, 0x1000));
    }

    #[test]
    fn the_lookup_context_is_the_address_as_printed() {
        let addr = BdAddr {
            b: [0xaa, 0xbb, 0xcc, 0xdd, 0x0e, 0xf0],
        };
        let context = lookup_context(addr);
        assert_eq!(context.last(), Some(&0));
        let text = String::from_utf16(&context[..context.len() - 1]).unwrap();
        assert_eq!(text, "(AA:BB:CC:DD:0E:F0)");
    }

    #[test]
    fn timeouts_are_given_to_select_in_seconds_and_microseconds() {
        let cases = [
            (Duration::from_secs(5), (5, 0)),
            (Duration::from_millis(1500), (1, 500_000)),
            (Duration::from_secs(u64::MAX), (i32::MAX, 0)),
        ];
        for (timeout, expected) in cases {
            let timeval = timeval(timeout);
            assert_eq!((timeval.tv_sec, timeval.tv_usec), expected, "{timeout:?}");
        }
    }

    // The tests below drive the same socket calls over TCP on the
    // loopback interface, which every Windows computer has.

    fn tcp_socket() -> Socket {
        Socket::new(i32::from(AF_INET), SOCK_STREAM, IPPROTO_TCP).unwrap()
    }

    fn connect_tcp(socket: &mut Socket, addr: SocketAddr) -> io::Result<()> {
        let SocketAddr::V4(addr) = addr else {
            unreachable!("bound to 127.0.0.1")
        };
        let sockaddr = SOCKADDR_IN {
            sin_family: AF_INET,
            sin_port: addr.port().to_be(),
            sin_addr: IN_ADDR {
                S_un: IN_ADDR_0 {
                    S_addr: u32::from_ne_bytes(addr.ip().octets()),
                },
            },
            sin_zero: [0; 8],
        };
        socket.connect_to(
            &sockaddr as *const SOCKADDR_IN as *const SOCKADDR,
            std::mem::size_of::<SOCKADDR_IN>(),
        )
    }

    /// A socket connected to the other end, `TcpStream`, which a test
    /// drives with blocking calls.
    fn connected_pair() -> (Socket, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut socket = tcp_socket();
        connect_tcp(&mut socket, listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        (socket, peer)
    }

    #[test]
    fn bytes_go_both_ways() {
        let (mut socket, mut peer) = connected_pair();
        socket.set_receive_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(socket.write(b"\x00\x01\x01\x00").unwrap(), 4);
        let mut request = [0; 4];
        peer.read_exact(&mut request).unwrap();
        assert_eq!(request, [0x00, 0x01, 0x01, 0x00]);

        peer.write_all(b"\x00\x01\x03\x05").unwrap();
        let mut reply = Vec::new();
        while reply.len() < 4 {
            let mut buf = [0; 4];
            let n = socket.read(&mut buf).unwrap();
            reply.extend_from_slice(&buf[..n]);
        }
        assert_eq!(reply, [0x00, 0x01, 0x03, 0x05]);
    }

    #[test]
    fn a_read_gives_up_after_the_receive_timeout_and_the_socket_still_works() {
        let (mut socket, mut peer) = connected_pair();
        socket
            .set_receive_timeout(Duration::from_millis(200))
            .unwrap();
        let mut buf = [0; 1];
        let start = Instant::now();
        let error = socket.read(&mut buf).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        // `select` may wake up a little early on a coarse clock.
        assert!(start.elapsed() >= Duration::from_millis(150));

        peer.write_all(b"\x42").unwrap();
        socket.set_receive_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(socket.read(&mut buf).unwrap(), 1);
        assert_eq!(buf, [0x42]);
    }

    #[test]
    fn a_nonblocking_read_does_not_wait() {
        let (mut socket, mut peer) = connected_pair();
        socket.set_receive_timeout(Duration::from_secs(5)).unwrap();
        let mut buf = [0; 1];
        let start = Instant::now();
        let error = socket.recv_nonblocking(&mut buf).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(start.elapsed() < Duration::from_secs(1));

        peer.write_all(b"\x42\x43").unwrap();
        assert_eq!(socket.read(&mut buf).unwrap(), 1);
        // The second byte arrived with the first.
        assert_eq!(socket.recv_nonblocking(&mut buf).unwrap(), 1);
        assert_eq!(buf, [0x43]);
    }

    #[test]
    fn a_closed_connection_reads_as_the_end_of_the_stream() {
        let (mut socket, peer) = connected_pair();
        socket.set_receive_timeout(Duration::from_secs(5)).unwrap();
        drop(peer);
        assert_eq!(socket.read(&mut [0; 1]).unwrap(), 0);
    }

    #[test]
    fn a_refused_connect_fails_with_its_error() {
        // A port that nothing listens on any more.
        let addr = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let mut socket = tcp_socket();
        // Windows tries a refused loopback connection again for about
        // two seconds before it gives up, well within `CONNECT_TIMEOUT`,
        // and the send timeout does not cut it short.
        socket.set_send_timeout(Duration::from_millis(100)).unwrap();
        let error = connect_tcp(&mut socket, addr).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(WSAECONNREFUSED));
    }
}
