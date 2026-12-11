// ABOUTME: Frames one bounded command and response on each Unix connection.
// ABOUTME: Uses absolute deadlines so trickled bytes cannot retain the owner forever.
use earph_core::{EngineError, ErrorCode};
use rustix::event::{self, PollFd, PollFlags, Timespec};
use std::{
    io::{Read, Write},
    os::fd::AsFd,
    os::unix::net::UnixStream,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub(crate) const MAX_BYTES: usize = 1_048_576;
pub(crate) const DEADLINE: Duration = Duration::from_secs(1);
const IO: EngineError = EngineError::new(ErrorCode::DeviceUnavailable, "local IPC I/O failed");
const PEER_CLOSED: EngineError = EngineError::new(
    ErrorCode::DeviceUnavailable,
    "local IPC peer closed the connection",
);
const CONNECT_TIMEOUT: EngineError = EngineError::new(
    ErrorCode::DeviceUnavailable,
    "local IPC connect deadline expired",
);
const READ_TIMEOUT: EngineError = EngineError::new(
    ErrorCode::DeviceUnavailable,
    "local IPC read deadline expired",
);
const WRITE_TIMEOUT: EngineError = EngineError::new(
    ErrorCode::DeviceUnavailable,
    "local IPC write deadline expired",
);
const BUDGET: EngineError = EngineError::new(
    ErrorCode::ResourceBudgetExceeded,
    "IPC frame exceeds byte limit",
);

const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(10);

pub(crate) fn check_cancelled(cancelled: Option<&AtomicBool>) -> Result<(), EngineError> {
    if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(EngineError::new(
            ErrorCode::OperationCancelled,
            "local request wait cancelled; owner outcome may be unknown",
        ));
    }
    Ok(())
}

pub(crate) fn connect(
    path: &Path,
    cancelled: Option<&AtomicBool>,
) -> Result<UnixStream, EngineError> {
    use rustix::net::{self, AddressFamily, SocketAddrUnix, SocketType};
    #[cfg(target_os = "linux")]
    let socket = net::socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        net::SocketFlags::NONBLOCK | net::SocketFlags::CLOEXEC,
        None,
    )
    .map_err(|_| IO)?;
    #[cfg(not(target_os = "linux"))]
    let socket = {
        let socket = net::socket(AddressFamily::UNIX, SocketType::STREAM, None).map_err(|_| IO)?;
        rustix::io::fcntl_setfd(&socket, rustix::io::FdFlags::CLOEXEC).map_err(|_| IO)?;
        rustix::io::ioctl_fionbio(&socket, true).map_err(|_| IO)?;
        socket
    };
    let address = SocketAddrUnix::new(path).map_err(|_| IO)?;
    check_cancelled(cancelled)?;
    match net::connect(&socket, &address) {
        Ok(()) => {}
        Err(rustix::io::Errno::INPROGRESS) => {
            wait_ready(
                &socket,
                PollFlags::OUT,
                Instant::now() + DEADLINE,
                CONNECT_TIMEOUT,
                cancelled,
            )?;
            net::sockopt::socket_error(&socket)
                .map_err(|_| IO)?
                .map_err(|_| IO)?;
        }
        // A full Unix backlog may report EAGAIN without initiating a connection.
        Err(_) => return Err(IO),
    }
    let stream = UnixStream::from(socket);
    Ok(stream)
}

fn wait_ready(
    fd: &impl AsFd,
    interest: PollFlags,
    deadline: Instant,
    timeout_error: EngineError,
    cancelled: Option<&AtomicBool>,
) -> Result<(), EngineError> {
    loop {
        check_cancelled(cancelled)?;
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or(timeout_error)?;
        let span = if cancelled.is_some() {
            remaining.min(CANCEL_POLL_INTERVAL)
        } else {
            remaining
        };
        let timeout = Timespec::try_from(span).map_err(|_| IO)?;
        let mut descriptors = [PollFd::new(fd, interest)];
        match event::poll(&mut descriptors, Some(&timeout)) {
            Ok(0) => continue,
            Ok(_) => return Ok(()),
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => return Err(IO),
        }
    }
}

pub(crate) fn read_frame(stream: &mut UnixStream) -> Result<Vec<u8>, EngineError> {
    read_frame_with_cancel(stream, None)
}

pub(crate) fn read_frame_with_cancel(
    stream: &mut UnixStream,
    cancelled: Option<&AtomicBool>,
) -> Result<Vec<u8>, EngineError> {
    stream.set_nonblocking(true).map_err(|_| IO)?;
    let deadline = Instant::now() + DEADLINE;
    let mut header = [0; 4];
    read_exact(stream, &mut header, deadline, cancelled)?;
    let length = u32::from_be_bytes(header) as usize;
    if length == 0 || length > MAX_BYTES {
        return Err(BUDGET);
    }
    let mut bytes = vec![0; length];
    read_exact(stream, &mut bytes, deadline, cancelled)?;
    Ok(bytes)
}
fn stream_error(error: std::io::Error) -> EngineError {
    use std::io::ErrorKind::{BrokenPipe, ConnectionReset};
    match error.kind() {
        BrokenPipe | ConnectionReset => PEER_CLOSED,
        _ => IO,
    }
}

fn read_exact(
    stream: &mut UnixStream,
    bytes: &mut [u8],
    deadline: Instant,
    cancelled: Option<&AtomicBool>,
) -> Result<(), EngineError> {
    let mut offset = 0;
    while offset < bytes.len() {
        check_cancelled(cancelled)?;
        if Instant::now() >= deadline {
            return Err(READ_TIMEOUT);
        }
        match stream.read(&mut bytes[offset..]) {
            Ok(0) => return Err(PEER_CLOSED),
            Ok(count) => offset += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                wait_ready(stream, PollFlags::IN, deadline, READ_TIMEOUT, cancelled)?
            }
            Err(error) => return Err(stream_error(error)),
        }
    }
    Ok(())
}

pub(crate) fn write_frame(stream: &mut UnixStream, bytes: &[u8]) -> Result<(), EngineError> {
    write_frame_with_cancel(stream, bytes, None)
}

pub(crate) fn write_frame_with_cancel(
    stream: &mut UnixStream,
    bytes: &[u8],
    cancelled: Option<&AtomicBool>,
) -> Result<(), EngineError> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err(BUDGET);
    }
    stream.set_nonblocking(true).map_err(|_| IO)?;
    let deadline = Instant::now() + DEADLINE;
    for part in [&(bytes.len() as u32).to_be_bytes()[..], bytes] {
        let mut offset = 0;
        while offset < part.len() {
            check_cancelled(cancelled)?;
            if Instant::now() >= deadline {
                return Err(WRITE_TIMEOUT);
            }
            match stream.write(&part[offset..]) {
                Ok(0) => return Err(IO),
                Ok(count) => offset += count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    wait_ready(stream, PollFlags::OUT, deadline, WRITE_TIMEOUT, cancelled)?
                }
                Err(error) => return Err(stream_error(error)),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_releases_a_blocked_unix_frame_writer_before_the_deadline() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc,
        };

        let (mut sender, mut receiver) = UnixStream::pair().unwrap();
        rustix::net::sockopt::set_socket_send_buffer_size(&sender, 4096).unwrap();
        receiver.set_read_timeout(Some(DEADLINE)).unwrap();
        let flag = Arc::new(AtomicBool::new(false));
        let cancelled = flag.clone();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            tx.send(write_frame_with_cancel(
                &mut sender,
                &vec![7; MAX_BYTES],
                Some(&cancelled),
            ))
            .unwrap();
        });
        let mut header = [0; 4];
        receiver.read_exact(&mut header).unwrap();
        assert_eq!(u32::from_be_bytes(header) as usize, MAX_BYTES);
        flag.store(true, Ordering::Release);
        let result = rx.recv_timeout(Duration::from_millis(500)).unwrap();
        assert_eq!(result.unwrap_err().code, ErrorCode::OperationCancelled);
        let mut partial = Vec::new();
        receiver.read_to_end(&mut partial).unwrap();
        assert!(partial.len() < MAX_BYTES);
        worker.join().unwrap();
    }

    #[test]
    fn frame_reader_drains_buffered_reply_after_sender_closes() {
        let (mut sender, mut receiver) = UnixStream::pair().unwrap();
        sender
            .write_all(&[0, 0, 0, 4, b'd', b'a', b't', b'a'])
            .unwrap();
        drop(sender);
        assert_eq!(read_frame(&mut receiver).unwrap(), b"data");
    }

    #[test]
    fn frame_reader_accepts_independent_big_endian_wire_bytes() {
        let (mut sender, mut receiver) = UnixStream::pair().unwrap();
        sender.write_all(&[0, 0, 0, 3, b'a', b'b', b'c']).unwrap();
        assert_eq!(read_frame(&mut receiver).unwrap(), b"abc");
    }

    #[test]
    fn empty_oversized_and_incomplete_frames_are_typed_failures() {
        for length in [0_u32, 1_048_577] {
            let (mut sender, mut receiver) = UnixStream::pair().unwrap();
            sender.write_all(&length.to_be_bytes()).unwrap();
            assert_eq!(
                read_frame(&mut receiver).unwrap_err().code,
                ErrorCode::ResourceBudgetExceeded
            );
        }
        let (mut sender, mut receiver) = UnixStream::pair().unwrap();
        sender.write_all(&[0, 0]).unwrap();
        sender.shutdown(std::net::Shutdown::Write).unwrap();
        let error = read_frame(&mut receiver).unwrap_err();
        assert_eq!(error.code, ErrorCode::DeviceUnavailable);
        assert_eq!(error.message, "local IPC peer closed the connection");
    }

    #[test]
    fn frame_writer_distinguishes_a_closed_peer_from_a_stalled_peer() {
        let (mut sender, peer) = UnixStream::pair().unwrap();
        rustix::net::sockopt::set_socket_send_buffer_size(&sender, 4096).unwrap();
        let error = write_frame(&mut sender, &vec![7; MAX_BYTES]).unwrap_err();
        assert_eq!(error.code, ErrorCode::DeviceUnavailable);
        assert_eq!(error.message, "local IPC write deadline expired");

        drop(peer);
        let error = write_frame(&mut sender, b"data").unwrap_err();
        assert_eq!(error.code, ErrorCode::DeviceUnavailable);
        assert_eq!(error.message, "local IPC peer closed the connection");
    }

    #[test]
    fn maximum_frame_round_trips_without_truncation() {
        let (mut sender, mut receiver) = UnixStream::pair().unwrap();
        let worker = std::thread::spawn(move || {
            let mut bytes = vec![7; 1_048_576];
            bytes[1_048_575] = 255;
            write_frame(&mut sender, &bytes).unwrap();
        });
        let received = read_frame(&mut receiver).unwrap();
        worker.join().unwrap();
        assert_eq!(received.len(), 1_048_576);
        assert_eq!(received[0], 7);
        assert_eq!(received[1_048_575], 255);
    }
}
