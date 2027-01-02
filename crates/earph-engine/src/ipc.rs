// ABOUTME: Keeps bounded socket parsing outside the playback control actor.
// ABOUTME: Uses one request slot and bounded deadlines without blocking output progress.
use crate::transport;
use earph_core::{
    EngineError, ErrorCode,
    control::{Command, CommandEnvelope, ControlLimits, Receipt, ReceiptStatus, decode_command},
};
use std::{
    os::{fd::AsFd, unix::net::UnixListener},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

fn peer_matches_owner(socket: &impl AsFd, owner_uid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
        getsockopt(socket, PeerCredentials).is_ok_and(|peer| peer.uid() == owner_uid)
    }
    #[cfg(target_os = "macos")]
    {
        nix::unistd::getpeereid(socket).is_ok_and(|(uid, _)| uid.as_raw() == owner_uid)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (socket, owner_uid);
        false
    }
}

pub(crate) struct Pending {
    pub command: CommandEnvelope,
    pub reply: SyncSender<Result<Receipt, EngineError>>,
    /// Signals that the complete Stop reply was written to the client socket.
    pub stop_written: Option<Receiver<()>>,
}
/// Says whether a failed accept can succeed later, because it lacked a descriptor or memory, or lost its peer.
fn accept_recovers(error: &std::io::Error) -> bool {
    use rustix::io::Errno;
    Errno::from_io_error(error).is_some_and(|code| {
        [
            Errno::MFILE,
            Errno::NFILE,
            Errno::NOBUFS,
            Errno::NOMEM,
            Errno::CONNABORTED,
        ]
        .contains(&code)
    })
}
pub(crate) struct Server {
    pub requests: Receiver<Pending>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}
impl Server {
    pub fn spawn(listener: UnixListener) -> Result<Self, EngineError> {
        listener.set_nonblocking(true).map_err(|_| {
            EngineError::new(
                ErrorCode::InternalFault,
                "cannot prepare local IPC listener",
            )
        })?;
        let (sender, requests) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let join = thread::spawn(move || {
            while !stopping.load(Ordering::Acquire) {
                let (mut stream, _) = match listener.accept() {
                    Ok(value) => value,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(error) if accept_recovers(&error) => {
                        thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    Err(_) => break,
                };
                if !peer_matches_owner(&stream, rustix::process::geteuid().as_raw()) {
                    continue;
                }
                let result = transport::read_frame(&mut stream)
                    .and_then(|bytes| decode_command(&bytes, &ControlLimits::default()));
                let mut written = None;
                let bytes = match result {
                    Ok(command) => {
                        let (reply, receive) = mpsc::sync_channel(1);
                        let (stop_signal, stop_written) = matches!(command.payload, Command::Stop)
                            .then(|| mpsc::sync_channel(1))
                            .unzip();
                        if sender
                            .try_send(Pending {
                                command,
                                reply,
                                stop_written,
                            })
                            .is_err()
                        {
                            error(EngineError::new(
                                ErrorCode::SourceBusy,
                                "local control queue is full",
                            ))
                        } else {
                            match receive.recv_timeout(transport::DEADLINE) {
                                Ok(Ok(receipt)) => {
                                    serde_json::to_vec(&serde_json::json!({"receipt":receipt}))
                                        .inspect(|_| {
                                            if matches!(
                                                receipt.status,
                                                ReceiptStatus::Applied
                                                    | ReceiptStatus::Failed
                                                    | ReceiptStatus::Cancelled
                                            ) {
                                                written = stop_signal;
                                            }
                                        })
                                        .unwrap_or_else(|_| {
                                            error(EngineError::new(
                                                ErrorCode::InternalFault,
                                                "cannot serialize control receipt",
                                            ))
                                        })
                                }
                                Ok(Err(cause)) => error(cause),
                                Err(_) => error(EngineError::new(
                                    ErrorCode::DeviceUnavailable,
                                    "control result is uncertain; reconcile through fresh state",
                                )),
                            }
                        }
                    }
                    Err(value) => error(value),
                };
                if transport::write_frame(&mut stream, &bytes).is_ok()
                    && let Some(signal) = written
                {
                    let _ = signal.try_send(());
                }
            }
        });
        Ok(Self {
            requests,
            stop,
            join: Some(join),
        })
    }
}
fn error(error: EngineError) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({"error":error})).unwrap_or_default()
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::{fs::DirBuilderExt, net::UnixStream},
    };

    #[test]
    fn a_shortage_during_accept_passes_but_a_broken_listener_does_not() {
        use rustix::io::Errno;
        for code in [Errno::MFILE, Errno::NFILE, Errno::NOMEM, Errno::CONNABORTED] {
            assert!(accept_recovers(&code.into()), "{code}");
        }
        for code in [Errno::BADF, Errno::INVAL] {
            assert!(!accept_recovers(&code.into()), "{code}");
        }
    }
    #[test]
    fn a_connected_peer_must_match_the_expected_owner() {
        let (peer, _client) = UnixStream::pair().unwrap();
        let owner = rustix::process::geteuid().as_raw();
        assert!(peer_matches_owner(&peer, owner));
        assert!(!peer_matches_owner(&peer, owner ^ 1));
        let directory = fs::File::open(std::env::temp_dir()).unwrap();
        assert!(!peer_matches_owner(&directory, owner));
    }

    #[test]
    fn an_uncertain_socket_response_does_not_confirm_a_stop_receipt() {
        let directory = earph_test::socket_path();
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let socket = directory.join("owner.sock");
        let server = Server::spawn(UnixListener::bind(&socket).unwrap()).unwrap();
        let mut client = UnixStream::connect(&socket).unwrap();
        let stop = br#"{"schema_version":1,"zone_id":"main","owner_id":"owner","session_id":"session","request_id":"stop","expected_revision":1,"payload":{"method":"sessions.stop"}}"#;
        transport::write_frame(&mut client, stop).unwrap();
        let pending = server.requests.recv_timeout(transport::DEADLINE).unwrap();
        let written = pending.stop_written.unwrap();
        // Dropping the actor's response uses the same uncertain socket reply as a deadline.
        drop(pending.reply);
        let bytes = transport::read_frame(&mut client).unwrap();
        let document: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(document["error"]["code"], "DEVICE_UNAVAILABLE");
        assert_eq!(
            written.recv_timeout(transport::DEADLINE),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        drop(server);
        fs::remove_dir_all(directory).unwrap();
    }
}
