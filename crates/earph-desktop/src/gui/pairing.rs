// ABOUTME: Owns one short-lived Music Assistant setup process and its private display state.
// ABOUTME: Keeps codes outside controller snapshots and closes the input pipe on dismissal.
use earph_engine::sendspin_launch;
use serde::Deserialize;
use std::{
    io::{ErrorKind, Read},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(120);
const MAX_BYTES: usize = 2048;
const INVALID: &str = "Earph could not finish pairing. Check the server address and try again.";
const EXPIRED: &str = "The pairing code expired. Pair again to get another code.";

#[derive(Clone, PartialEq, uniffi::Enum)]
pub enum PairingDisplay {
    Waiting,
    Code { formatted: String },
    Finishing,
    Paired { server_key: String },
    Failed { message: String },
    Canceled,
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
enum Event {
    Code {
        code: String,
        expires_in_seconds: u64,
    },
    Clear,
    Paired {
        server_key: String,
    },
    Failed {
        reason: String,
    },
}

struct Attempt {
    child: Child,
    output: UnixStream,
    deadline: Instant,
    expires: Option<Instant>,
    buffer: Vec<u8>,
    bytes: usize,
    result: Option<String>,
    display: PairingDisplay,
}

impl Attempt {
    fn start(
        executable: &Path,
        runtime: &str,
        keychain: Option<&str>,
        server: &str,
    ) -> Result<Self, &'static str> {
        let (output, writer) = UnixStream::pair().map_err(|_| INVALID)?;
        output.set_nonblocking(true).map_err(|_| INVALID)?;
        let mut command = Command::new(executable);
        command.args(["--runtime", runtime]);
        if let Some(keychain) = keychain {
            command.args(["--credential-store", keychain]);
        }
        let child = command
            .args(["sendspin", "pair-code", "--server", server, "--json"])
            .stdin(Stdio::piped())
            .stdout(Stdio::from(OwnedFd::from(writer)))
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Cannot start the packaged Earph pairing helper.")?;
        Ok(Self {
            child,
            output,
            deadline: Instant::now() + TIMEOUT,
            expires: None,
            buffer: Vec::new(),
            bytes: 0,
            result: None,
            display: PairingDisplay::Waiting,
        })
    }
    fn consume(&mut self, now: Instant) -> Result<(), &'static str> {
        let mut block = [0u8; 512];
        loop {
            match self.output.read(&mut block) {
                Ok(0) => {
                    if !self.buffer.is_empty() || self.result.is_none() {
                        return Err(INVALID);
                    }
                    if let Some(status) = self.child.try_wait().map_err(|_| INVALID)? {
                        if !status.success() {
                            return Err(INVALID);
                        }
                        self.display = PairingDisplay::Paired {
                            server_key: self.result.take().ok_or(INVALID)?,
                        };
                    }
                    break;
                }
                Ok(count) => {
                    self.bytes += count;
                    if self.bytes > MAX_BYTES {
                        return Err(INVALID);
                    }
                    self.buffer.extend_from_slice(&block[..count]);
                    while let Some(end) = self.buffer.iter().position(|byte| *byte == b'\n') {
                        let line = self.buffer.drain(..=end).collect::<Vec<_>>();
                        let event = serde_json::from_slice(&line).map_err(|_| INVALID)?;
                        self.receive(event, now)?;
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return Err(INVALID),
            }
        }
        if now >= self.deadline || self.expires.is_some_and(|expires| now >= expires) {
            return Err(EXPIRED);
        }
        Ok(())
    }
    fn receive(&mut self, event: Event, now: Instant) -> Result<(), &'static str> {
        if self.result.is_some() {
            return Err(INVALID);
        }
        match event {
            Event::Code {
                code,
                expires_in_seconds,
            } if self.display == PairingDisplay::Waiting
                && code.len() == 6
                && code.bytes().all(|byte| byte.is_ascii_digit())
                && (1..=120).contains(&expires_in_seconds) =>
            {
                self.expires = Some(now + Duration::from_secs(expires_in_seconds));
                self.display = PairingDisplay::Code {
                    formatted: format!("{}-{}", &code[..3], &code[3..]),
                };
            }
            Event::Clear if matches!(self.display, PairingDisplay::Code { .. }) => {
                self.expires = None;
                self.display = PairingDisplay::Finishing;
            }
            Event::Paired { server_key }
                if matches!(
                    self.display,
                    PairingDisplay::Code { .. } | PairingDisplay::Finishing
                ) && sendspin_launch::public_key(&server_key).is_ok() =>
            {
                self.expires = None;
                self.display = PairingDisplay::Finishing;
                self.result = Some(server_key);
            }
            Event::Failed { reason } => {
                return Err(match reason.as_str() {
                    "expired" => EXPIRED,
                    "cancelled" => "Pairing was canceled.",
                    "invalid_request" => "Check the runtime directory, keyring and server address.",
                    "store_busy" => {
                        "Another Earph operation is using the credential store. Stop any active Sendspin session or pairing attempt, then try again."
                    }
                    "store_locked" => {
                        "Earph could not access the saved identity. Check that the credential store is unlocked and allows Earph to read it."
                    }
                    "store_ambiguous" => {
                        "The credential store contains multiple Earph identities. Choose the store used for the original pairing."
                    }
                    "store_invalid" => {
                        "Earph could not read the saved identity. Pairing stopped before replacing it."
                    }
                    "credential_store" => {
                        "Earph could not open the credential store. Check that it is available, then try again."
                    }
                    "store_uncertain" => {
                        "Earph could not confirm the saved identity. Read paired servers before trying again."
                    }
                    "pairing_failed" => {
                        "Pairing ended before Music Assistant confirmed the code. Open player setup in Music Assistant and try again."
                    }
                    "connection_failed" => {
                        "Could not reach Music Assistant. Check the server address and its Sendspin settings."
                    }
                    "not_confirmed" => {
                        "Music Assistant did not confirm pairing. Open its player setup and try again."
                    }
                    _ => INVALID,
                });
            }
            _ => return Err(INVALID),
        }
        Ok(())
    }
    fn retire(mut self) {
        drop(self.child.stdin.take());
        let mut child = self.child;
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        // The packaged helper bounds its own lifetime and finishes any pending keyring write.
        thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

struct PrivateState {
    attempt: Option<Attempt>,
    display: PairingDisplay,
}

impl Drop for PrivateState {
    fn drop(&mut self) {
        if let Some(attempt) = self.attempt.take() {
            attempt.retire();
        }
    }
}

#[derive(uniffi::Object)]
pub struct PairingSession {
    state: Mutex<PrivateState>,
}

#[uniffi::export]
impl PairingSession {
    #[uniffi::constructor]
    pub fn start(runtime: String, keychain: Option<String>, server: String) -> Arc<Self> {
        let started = (|| {
            super::workflow::validate_runtime(&runtime)
                .map_err(|_| "Enter a valid private runtime directory.")?;
            sendspin_launch::address(&server).map_err(|error| error.message)?;
            let executable = std::env::current_exe()
                .map_err(|_| INVALID)?
                .with_file_name("earph");
            Attempt::start(&executable, &runtime, keychain.as_deref(), &server)
        })();
        let (attempt, display) = match started {
            Ok(attempt) => (Some(attempt), PairingDisplay::Waiting),
            Err(message) => (
                None,
                PairingDisplay::Failed {
                    message: message.into(),
                },
            ),
        };
        Arc::new(Self {
            state: Mutex::new(PrivateState { attempt, display }),
        })
    }

    pub fn poll(&self) -> PairingDisplay {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(attempt) = &mut state.attempt {
            let display = match attempt.consume(Instant::now()) {
                Ok(()) => attempt.display.clone(),
                Err(message) => PairingDisplay::Failed {
                    message: message.into(),
                },
            };
            if matches!(
                display,
                PairingDisplay::Failed { .. } | PairingDisplay::Paired { .. }
            ) {
                if let Some(attempt) = state.attempt.take() {
                    attempt.retire();
                }
                state.display = display;
            } else {
                return display;
            }
        }
        state.display.clone()
    }

    pub fn cancel(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(attempt) = state.attempt.take() {
            attempt.retire();
        }
        state.display = PairingDisplay::Canceled;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

    // Real pipe and process fixtures exercise a private, synthetic helper transcript.
    fn fixture(body: &str) -> (PathBuf, Arc<PairingSession>) {
        let path = earph_test::directory().join(super::super::request_id().unwrap().as_str());
        fs::create_dir(&path).unwrap();
        let executable = path.join("earph");
        fs::write(&executable, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let attempt = Attempt::start(
            &executable,
            "/tmp/test",
            None,
            "ws://192.168.1.1:8927/sendspin",
        )
        .unwrap();
        (
            path,
            Arc::new(PairingSession {
                state: Mutex::new(PrivateState {
                    attempt: Some(attempt),
                    display: PairingDisplay::Waiting,
                }),
            }),
        )
    }
    fn until(session: &PairingSession, check: impl Fn(&PairingDisplay) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if check(&session.poll()) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "pairing failed to reach the expected phase"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn code_cancellation_closes_input_and_discards_late_output() {
        let (path, session) = fixture(
            r#"
printf '%s\n' '{"event":"code","code":"000000","expires_in_seconds":45}'
cat >/dev/null
touch "$(dirname "$0")/closed"
printf '%s\n' '{"event":"failed","reason":"connection_failed"}'"#,
        );
        until(
            &session,
            |state| matches!(state, PairingDisplay::Code { formatted } if formatted == "000-000"),
        );
        session.cancel();
        until(&session, |state| matches!(state, PairingDisplay::Canceled));
        let deadline = Instant::now() + Duration::from_secs(2);
        while !path.join("closed").exists() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(session.poll(), PairingDisplay::Canceled));
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn clear_hides_code_while_the_helper_persists_the_server() {
        let (path, session) = fixture(
            r#"
printf '%s\n' '{"event":"code","code":"000000","expires_in_seconds":45}' '{"event":"clear"}'
while ! test -e "$(dirname "$0")/commit"; do sleep 0.02; done
printf '%s\n' '{"event":"paired","server_key":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}'"#,
        );
        until(&session, |state| matches!(state, PairingDisplay::Finishing));
        fs::write(path.join("commit"), "").unwrap();
        until(
            &session,
            |state| matches!(state, PairingDisplay::Paired { server_key } if server_key.len() == 43),
        );
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn timeouts_clear_a_code_even_if_the_helper_has_not_responded() {
        let (path, session) = fixture(
            r#"
printf '%s\n' '{"event":"code","code":"000000","expires_in_seconds":1}'
cat >/dev/null"#,
        );
        until(&session, |state| {
            matches!(state, PairingDisplay::Code { .. })
        });
        until(
            &session,
            |state| matches!(state, PairingDisplay::Failed { message } if message == EXPIRED),
        );
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn helpers_cannot_publish_unbounded_or_unrecognized_text_to_the_panel() {
        for body in [
            r#"printf '%s\n' '{"event":"failed","reason":"PRIVATE_FIXTURE"}'"#,
            r#"printf '%s\n' '{"event":"code","code":"invalid","expires_in_seconds":1}'"#,
            r#"printf '%s\n' '{"event":"code","code":"000000","expires_in_seconds":999}'"#,
            "head -c 4096 /dev/zero",
        ] {
            let (path, session) = fixture(body);
            until(
                &session,
                |state| matches!(state, PairingDisplay::Failed { message } if message == INVALID),
            );
            fs::remove_dir_all(path).unwrap();
        }
    }
    #[test]
    fn helper_reasons_offer_an_action_without_repeating_subprocess_text() {
        let (path, session) =
            fixture(r#"printf '%s\n' '{"event":"failed","reason":"store_uncertain"}'"#);
        until(
            &session,
            |state| matches!(state, PairingDisplay::Failed { message } if message.contains("Read paired servers")),
        );
        fs::remove_dir_all(path).unwrap();
    }
}
