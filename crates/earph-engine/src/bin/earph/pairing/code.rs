// ABOUTME: Runs a single pairing attempt over the desktop's dedicated input and output pipes.
// ABOUTME: Sends only transient display events and the confirmed public server selector.
use super::{
    Arguments, Duration, Failure, Instant, Outcome, connect, encode_key, initialize, refusal,
};
use crate::play::INTERRUPTED;
use earph_credentials::StoreError;
use earph_network::sendspin::MonotonicDomain;
use earph_sendspin::{pairing::AttemptId, session::SessionEvent};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{FileType, fstat},
};
use serde::Serialize;
use std::{
    io::{self, Write},
    os::fd::AsFd,
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

const WINDOW: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Reason {
    InvalidRequest,
    Cancelled,
    Expired,
    CredentialStore,
    StoreBusy,
    StoreLocked,
    StoreAmbiguous,
    StoreInvalid,
    StoreUncertain,
    ConnectionFailed,
    PairingFailed,
    NotConfirmed,
}
pub(super) struct PairError {
    pub(super) reason: Reason,
    pub(super) failure: Failure,
}
pub(super) type PairResult<T> = Result<T, PairError>;
impl PairError {
    pub(super) fn new(reason: Reason, failure: Failure) -> Self {
        Self { reason, failure }
    }
    pub(super) fn store(error: StoreError) -> Self {
        let reason = match error {
            StoreError::Uncertain => Reason::StoreUncertain,
            StoreError::Cancelled => Reason::Cancelled,
            StoreError::Busy => Reason::StoreBusy,
            StoreError::Locked => Reason::StoreLocked,
            StoreError::Ambiguous => Reason::StoreAmbiguous,
            StoreError::InvalidDocument => Reason::StoreInvalid,
            StoreError::Missing | StoreError::Unavailable | StoreError::PermissionRequired => {
                Reason::CredentialStore
            }
        };
        Self::new(reason, refusal(error))
    }
    pub(super) fn cancelled() -> Self {
        Self::new(
            Reason::Cancelled,
            Failure {
                exit: INTERRUPTED,
                message: "interrupted".into(),
            },
        )
    }
}
impl From<Failure> for PairError {
    fn from(failure: Failure) -> Self {
        Self::new(Reason::PairingFailed, failure)
    }
}
impl From<PairError> for Failure {
    fn from(error: PairError) -> Self {
        error.failure
    }
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Notice<'a> {
    Code {
        code: &'a str,
        expires_in_seconds: u64,
    },
    Clear,
    Paired {
        server_key: &'a str,
    },
    Failed {
        reason: Reason,
    },
}
fn send(notice: Notice<'_>) -> io::Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, &notice)?;
    output.write_all(b"\n")?;
    output.flush()
}

#[derive(Default)]
pub(super) struct Display {
    visible: Option<AttemptId>,
}
impl Display {
    pub(super) fn on_event(
        &mut self,
        event: &SessionEvent,
        clock: &MonotonicDomain,
    ) -> io::Result<()> {
        match event {
            SessionEvent::ShowPairingCode(attempt, digits, expires) => {
                let remaining = expires.saturating_sub(clock.milliseconds()) / 1000;
                if remaining > 0 {
                    let code = std::str::from_utf8(digits.as_bytes()).map_err(io::Error::other)?;
                    self.visible = Some(*attempt);
                    send(Notice::Code {
                        code,
                        expires_in_seconds: remaining,
                    })?;
                }
            }
            SessionEvent::ClearPairingCode(attempt) if self.visible == Some(*attempt) => {
                self.clear()?
            }
            _ => {}
        }
        Ok(())
    }
    pub(super) fn clear(&mut self) -> io::Result<()> {
        if self.visible.take().is_some() {
            send(Notice::Clear)?;
        }
        Ok(())
    }
}
fn is_pipe(fd: impl AsFd) -> bool {
    fstat(fd).is_ok_and(|stat| {
        matches!(
            FileType::from_raw_mode(stat.st_mode),
            FileType::Fifo | FileType::Socket
        )
    })
}

// The desktop never writes to stdin. Readable data, EOF or a broken pipe ends its intent.
fn input_ended(wait: Duration) -> bool {
    let stdin = io::stdin();
    let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
    let timeout = Timespec::try_from(wait).expect("short poll interval");
    match poll(&mut fds, Some(&timeout)) {
        Ok(n) => n > 0,
        Err(error) => error != rustix::io::Errno::INTR,
    }
}

fn attempt(arguments: &Arguments, interrupted: &AtomicBool) -> PairResult<[u8; 32]> {
    let invalid = || {
        PairError::new(
            Reason::InvalidRequest,
            Failure::usage(
                "use sendspin pair-code --server ws://IP:PORT/PATH --json through the desktop",
            ),
        )
    };
    let window = arguments.timeout.unwrap_or(WINDOW);
    if !arguments.json || window > WINDOW {
        return Err(invalid());
    }
    let server = arguments.server.as_deref().ok_or_else(invalid)?;
    let pinned = super::address(server).map_err(|_| invalid())?;
    if !is_pipe(io::stdin()) || !is_pipe(io::stdout()) {
        return Err(invalid());
    }
    if input_ended(Duration::ZERO) || interrupted.load(Ordering::Acquire) {
        return Err(PairError::cancelled());
    }
    let expires = Instant::now() + window;
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Acquire) {
                if input_ended(Duration::from_millis(25)) || Instant::now() >= expires {
                    interrupted.store(true, Ordering::Release);
                    return;
                }
            }
        });
        // Stop the watcher also when an operation unwinds.
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let _stop = Stop(&done);
        let runtime =
            crate::sendspin_launch::setup_runtime(&arguments.runtime).map_err(|_| invalid())?;
        let configuration = crate::sendspin_launch::store(
            &runtime,
            arguments.credential_helper.as_deref(),
            arguments.credential_store.as_deref(),
            arguments.credential_lock.as_deref(),
        )
        .map_err(|error| {
            PairError::new(Reason::CredentialStore, Failure::playback(error.message))
        })?;
        let result = initialize(configuration.clone(), interrupted).and_then(|_| {
            connect(
                configuration,
                interrupted,
                server,
                pinned,
                expires,
                window,
                Some(&mut Display::default()),
            )
        });
        result.map_err(|mut error| {
            if error.reason == Reason::Cancelled && Instant::now() >= expires {
                error.reason = Reason::Expired;
            }
            error
        })
    })
}
pub fn run(arguments: &Arguments, interrupted: &AtomicBool) -> Outcome<u8> {
    let result = attempt(arguments, interrupted);
    let key;
    let (notice, exit) = match result {
        Ok(public) => {
            key = encode_key(&public);
            (Notice::Paired { server_key: &key }, 0)
        }
        Err(error) => (
            Notice::Failed {
                reason: error.reason,
            },
            error.failure.exit,
        ),
    };
    if send(notice).is_err() {
        return Ok(1);
    }
    Ok(exit)
}
