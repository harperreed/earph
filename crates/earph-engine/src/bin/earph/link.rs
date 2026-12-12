// ABOUTME: Connects the player CLI to one Engine owner, hosting that owner when none runs.
// ABOUTME: Fences every command with fresh owner state and reports refusals in plain words.
use earph_core::ErrorCode;
use earph_engine::{DeviceDiscoveryHelper, EngineOwner, SendspinConfiguration};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// One user-facing failure with its process exit code.
#[derive(Debug)]
pub struct Failure {
    pub exit: u8,
    pub message: String,
}
impl Failure {
    pub fn usage(message: impl Into<String>) -> Self {
        Self {
            exit: 2,
            message: message.into(),
        }
    }
    pub fn engine(message: impl Into<String>) -> Self {
        Self {
            exit: 3,
            message: message.into(),
        }
    }
    pub fn playback(message: impl Into<String>) -> Self {
        Self {
            exit: 1,
            message: message.into(),
        }
    }
}
pub type Outcome<T> = Result<T, Failure>;

/// Which session a command targets.
pub enum Target<'a> {
    None,
    Current,
    Exact(&'a str),
}

/// Setup advances only through receipts for this player's own writes.
pub struct SetupRevision {
    owner: String,
    revision: u64,
}
impl SetupRevision {
    pub fn from_state(state: &Value) -> Outcome<Self> {
        Ok(Self {
            owner: state["owner_id"]
                .as_str()
                .ok_or_else(|| Failure::engine("missing Engine owner"))?
                .to_owned(),
            revision: state["revision"]
                .as_u64()
                .ok_or_else(|| Failure::engine("missing Engine revision"))?,
        })
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// Use the terminal Stop receipt as the boundary for the old player's queue cleanup.
    pub fn stop_session(&mut self, link: &mut Link, session: &str) -> Outcome<()> {
        let request = self.apply(link, json!({"method":"sessions.stop"}), Some(session))?;
        let receipt = link.exchange(&request)?;
        let terminal = link.wait_for_receipt("sessions.stop", receipt, &request)?;
        self.revision = terminal["revision"]
            .as_u64()
            .ok_or_else(|| Failure::engine("missing Engine receipt revision"))?;
        Ok(())
    }
    pub fn owner(&self) -> &str {
        &self.owner
    }
    pub fn state(&self, link: &mut Link) -> Outcome<Value> {
        let state = link.state()?;
        if state["owner_id"] != self.owner || state["revision"] != self.revision {
            return Err(Failure::engine("the Engine changed during playback setup"));
        }
        Ok(state)
    }
    /// Returns the exact request so its caller can read the final receipt.
    pub fn apply(
        &mut self,
        link: &mut Link,
        payload: Value,
        session: Option<&str>,
    ) -> Outcome<Vec<u8>> {
        let method = text(&payload["method"]);
        let envelope = link.envelope(Some(&self.owner), session, Some(self.revision), payload);
        let receipt = link.exchange(&envelope).map_err(|failure| Failure {
            message: format!("Could not confirm {method}: {}", failure.message),
            ..failure
        })?;
        self.accept_revision(&receipt, &method)?;
        Ok(envelope)
    }

    fn accept_revision(&mut self, receipt: &Value, method: &str) -> Outcome<()> {
        accepted_or_applied(receipt, method)?;
        self.revision = receipt["revision"]
            .as_u64()
            .ok_or_else(|| Failure::engine("missing Engine receipt revision"))?;
        Ok(())
    }

    /// Recover the original append receipt before attributing any queue entry to this player.
    pub fn append_file(
        &mut self,
        link: &mut Link,
        file: &str,
        interrupted: &AtomicBool,
    ) -> Outcome<()> {
        let envelope = link.envelope(
            Some(&self.owner),
            None,
            Some(self.revision),
            json!({"method": "queue.append", "path": file}),
        );
        let send = || earph_engine::request_cancellable(link.runtime(), &envelope, interrupted);
        let unconfirmed = |cause: String| Failure {
            exit: if interrupted.load(Ordering::Acquire) {
                super::play::INTERRUPTED
            } else {
                3
            },
            message: format!(
                "Could not confirm adding {file}. It may already be queued. Check the queue before trying again. ({cause})"
            ),
        };
        let mut accept =
            |bytes: &[u8]| self.accept_revision(&Link::decode_receipt(bytes)?, "queue.append");
        match send() {
            Ok(bytes) => accept(&bytes),
            Err(error)
                if error.code == ErrorCode::DeviceUnavailable
                    && !interrupted.load(Ordering::Acquire) =>
            {
                // Reuse the owner's receipt key and original revision even if the queue has changed.
                let bytes = send().map_err(|error| unconfirmed(describe(&error)))?;
                accept(&bytes).map_err(|failure| unconfirmed(failure.message))
            }
            Err(error)
                if error.code == ErrorCode::OperationCancelled
                    || interrupted.load(Ordering::Acquire) =>
            {
                Err(unconfirmed(describe(&error)))
            }
            Err(error) => Err(Failure::engine(describe(&error))),
        }
    }
}

struct HostedOwner {
    id: String,
    thread: JoinHandle<Result<(), earph_core::EngineError>>,
}

impl HostedOwner {
    fn join(self) -> Outcome<()> {
        self.thread
            .join()
            .map_err(|_| Failure::engine("the hosted Engine panicked"))?
            .map_err(|error| Failure::engine(describe(&error)))
    }
}

pub struct Link {
    runtime: PathBuf,
    hosted: Option<HostedOwner>,
    next: u64,
}
impl Link {
    /// Attaches to the owner at `runtime`. With `host`, starts an owner here when none runs.
    pub fn open(runtime: &Path, host: bool) -> Outcome<Self> {
        let mut link = Self {
            runtime: runtime.to_owned(),
            hosted: None,
            next: 0,
        };
        if host {
            match EngineOwner::bind(runtime) {
                Ok(owner) => link.host(owner)?,
                Err(error) if error.code == ErrorCode::SourceBusy => {}
                Err(error) => return Err(cannot_start(runtime, &error)),
            }
        }
        link.state().map_err(|failure| {
            if host {
                failure
            } else {
                Failure::engine(format!(
                    "could not read Engine state at {}: {}. If no Engine is running, start one with `earph play`",
                    runtime.display(), failure.message
                ))
            }
        })?;
        Ok(link)
    }
    /// Starts an owner here with a Sendspin server. Refuses when an Engine already runs:
    /// the server comes only from launch configuration, so a running Engine cannot adopt it.
    pub fn open_sendspin(runtime: &Path, configuration: SendspinConfiguration) -> Outcome<Self> {
        let owner = EngineOwner::bind(runtime).map_err(|error| {
            if error.code == ErrorCode::SourceBusy {
                Failure::usage(format!(
                    "an Engine already runs at {}, and a running Engine cannot take a Sendspin server; run `earph quit` first",
                    runtime.display()
                ))
            } else {
                cannot_start(runtime, &error)
            }
        })?;
        let owner = owner
            .with_sendspin(configuration)
            .map_err(|error| Failure::usage(describe(&error)))?;
        let mut link = Self {
            runtime: runtime.to_owned(),
            hosted: None,
            next: 0,
        };
        link.host(owner)?;
        link.state()?;
        Ok(link)
    }
    /// Serves `owner` on a thread of this process, with this executable as its device helper.
    fn host(&mut self, owner: EngineOwner) -> Outcome<()> {
        let executable = std::env::current_exe()
            .map_err(|error| Failure::engine(format!("cannot locate this executable: {error}")))?;
        let helper = DeviceDiscoveryHelper::from_executable(&executable)
            .map_err(|error| Failure::engine(describe(&error)))?;
        let owner = owner.with_device_discovery(helper);
        self.hosted = Some(HostedOwner {
            id: owner.owner_id().to_owned(),
            thread: thread::spawn(move || owner.serve()),
        });
        Ok(())
    }
    pub fn hosted(&self) -> bool {
        self.hosted.is_some()
    }
    pub fn runtime(&self) -> &Path {
        &self.runtime
    }
    fn request_id(&mut self) -> String {
        self.next += 1;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        format!("cli-{:x}-{nanos:x}-{:x}", std::process::id(), self.next)
    }
    /// Builds one envelope. Resend the same bytes to read the same receipt again.
    pub fn envelope(
        &mut self,
        owner: Option<&str>,
        session: Option<&str>,
        revision: Option<u64>,
        payload: Value,
    ) -> Vec<u8> {
        json!({
            "schema_version": 1,
            "request_id": self.request_id(),
            "zone_id": "main",
            "owner_id": owner,
            "session_id": session,
            "expected_revision": revision,
            "payload": payload,
        })
        .to_string()
        .into_bytes()
    }
    /// Sends exact envelope bytes and returns the receipt.
    pub fn exchange(&self, envelope: &[u8]) -> Outcome<Value> {
        let reply = earph_engine::request(&self.runtime, envelope)
            .map_err(|error| Failure::engine(describe(&error)))?;
        Self::decode_receipt(&reply)
    }
    fn decode_receipt(reply: &[u8]) -> Outcome<Value> {
        let mut document: Value = serde_json::from_slice(reply)
            .map_err(|_| Failure::engine("the Engine returned an unreadable reply"))?;
        if let Some(error) = document.get("error").filter(|error| !error.is_null()) {
            return Err(Failure::engine(format!(
                "{}: {}",
                text(&error["code"]),
                text(&error["message"])
            )));
        }
        Ok(document["receipt"].take())
    }
    pub fn query_receipt(&mut self, payload: Value) -> Outcome<Value> {
        let envelope = self.envelope(None, None, None, payload);
        self.exchange(&envelope)
    }
    pub fn query(&mut self, payload: Value) -> Outcome<Value> {
        Self::query_value(self.query_receipt(payload)?)
    }
    pub fn query_value(mut receipt: Value) -> Outcome<Value> {
        accepted_or_applied(&receipt, "query")?;
        Ok(receipt["result"]["value"].take())
    }
    pub fn state(&mut self) -> Outcome<Value> {
        let state = self.query(json!({"method": "state.get"}))?;
        if self
            .hosted
            .as_ref()
            .is_some_and(|host| state["owner_id"].as_str() != Some(&host.id))
        {
            return Err(Failure::engine("the playback owner changed"));
        }
        Ok(state)
    }
    /// Sends one mutation against fresh state. A changed revision earns a fresh attempt.
    pub fn mutate(&mut self, payload: Value, target: Target<'_>) -> Outcome<(Value, Vec<u8>)> {
        self.mutate_for_owner(payload, target, None)
    }
    pub fn mutate_for_owner(
        &mut self,
        payload: Value,
        target: Target<'_>,
        owner: Option<&str>,
    ) -> Outcome<(Value, Vec<u8>)> {
        let method = text(&payload["method"]);
        for _ in 0..8 {
            let state = self.state()?;
            if owner.is_some_and(|owner| state["owner_id"] != owner) {
                return Err(Failure::engine("the playback owner changed"));
            }
            let session = match target {
                Target::None => None,
                Target::Current => state["session_id"].as_str(),
                Target::Exact(id) => Some(id),
            };
            let envelope = self.envelope(
                state["owner_id"].as_str(),
                session,
                state["revision"].as_u64(),
                payload.clone(),
            );
            let receipt = self.exchange(&envelope)?;
            if receipt["error"]["code"] == "STALE_REVISION" {
                continue;
            }
            accepted_or_applied(&receipt, &method)?;
            return Ok((receipt, envelope));
        }
        Err(Failure::engine(format!(
            "{method}: Engine state kept changing; try again"
        )))
    }
    /// Sends one mutation and waits until the Engine finishes it.
    /// An accepted transport change completes only when the playback worker acknowledges it.
    pub fn complete(&mut self, payload: Value, target: Target<'_>) -> Outcome<()> {
        let method = text(&payload["method"]);
        let (receipt, envelope) = self.mutate(payload, target)?;
        self.wait_for_receipt(&method, receipt, &envelope).map(drop)
    }
    /// Keeps a seek bound to the owner revision that supplied its rate and track.
    pub fn complete_at(&mut self, state: &Value, payload: Value) -> Outcome<()> {
        let basis = SetupRevision::from_state(state)?;
        let method = text(&payload["method"]);
        let envelope = self.envelope(
            Some(basis.owner()),
            state["session_id"].as_str(),
            Some(basis.revision),
            payload,
        );
        let receipt = self.exchange(&envelope)?;
        self.wait_for_receipt(&method, receipt, &envelope).map(drop)
    }
    fn wait_for_receipt(
        &self,
        method: &str,
        mut receipt: Value,
        envelope: &[u8],
    ) -> Outcome<Value> {
        let deadline = Instant::now() + Duration::from_secs(10);
        while receipt["status"] == "accepted" {
            if Instant::now() >= deadline {
                return Err(Failure::engine(format!(
                    "{method}: the Engine accepted the request but did not finish it"
                )));
            }
            thread::sleep(Duration::from_millis(20));
            receipt = self.exchange(envelope)?;
        }
        accepted_or_applied(&receipt, method)?;
        Ok(receipt)
    }
    /// Repeats `read` until `done` returns a value or the limit passes.
    pub fn wait<T>(
        &mut self,
        limit: Duration,
        what: &str,
        mut done: impl FnMut(&mut Self) -> Outcome<Option<T>>,
    ) -> Outcome<T> {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(value) = done(self)? {
                return Ok(value);
            }
            if Instant::now() >= deadline {
                return Err(Failure::engine(format!("timed out waiting for {what}")));
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
    /// Reports a clean exit only after joining the owner thread that this command started.
    pub fn reap_finished_host(&mut self) -> Outcome<bool> {
        let Some(host) = self.hosted.take_if(|host| host.thread.is_finished()) else {
            return Ok(false);
        };
        host.join()?;
        Ok(true)
    }

    /// Stops a hosted owner and waits for it. An attached owner keeps running.
    pub fn close(mut self) -> Outcome<()> {
        let Some(host) = self.hosted.take() else {
            return Ok(());
        };
        if !host.thread.is_finished()
            && let Err(failure) = self.mutate_for_owner(
                json!({"method": "owner.shutdown"}),
                Target::Current,
                Some(&host.id),
            )
        {
            // Another command may have shut this owner down already. Then it ends on its own.
            let deadline = Instant::now() + Duration::from_secs(5);
            while !host.thread.is_finished() {
                if Instant::now() >= deadline {
                    return Err(failure);
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        host.join()
    }
}

fn cannot_start(runtime: &Path, error: &earph_core::EngineError) -> Failure {
    Failure::engine(format!(
        "cannot start an Engine at {}: {}",
        runtime.display(),
        describe(error)
    ))
}
fn accepted_or_applied(receipt: &Value, method: &str) -> Outcome<()> {
    if matches!(receipt["status"].as_str(), Some("accepted" | "applied")) {
        return Ok(());
    }
    Err(Failure::engine(format!(
        "{method} was {}: {} ({})",
        text(&receipt["status"]),
        text(&receipt["error"]["message"]),
        text(&receipt["error"]["code"])
    )))
}
pub fn text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}
fn describe(error: &earph_core::EngineError) -> String {
    let document = serde_json::to_value(error).unwrap_or(Value::Null);
    format!(
        "{}: {}",
        text(&document["code"]),
        text(&document["message"])
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_host_retires_once_and_reports_its_error() {
        let host = HostedOwner {
            id: "failed-owner".into(),
            thread: thread::spawn(|| {
                Err(earph_core::EngineError::new(
                    ErrorCode::InternalFault,
                    "host could not finish",
                ))
            }),
        };
        let mut link = Link {
            runtime: earph_test::socket_path(),
            hosted: Some(host),
            next: 0,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match link.reap_finished_host() {
                Err(failure) => {
                    assert_eq!(failure.exit, 3);
                    assert!(failure.message.contains("host could not finish"));
                    break;
                }
                Ok(false) => assert!(Instant::now() < deadline),
                Ok(true) => panic!("a failed host cannot report a clean exit"),
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!link.hosted());
        assert!(!link.reap_finished_host().unwrap());
        link.close().unwrap();
    }

    #[test]
    fn hosted_status_only_accepts_the_bound_owner() {
        let first_runtime = earph_test::socket_path();
        let second_runtime = earph_test::socket_path();
        let mut first = Link::open(&first_runtime, true).unwrap();
        let mut second = Link::open(&second_runtime, true).unwrap();
        let first_id = first.state().unwrap()["owner_id"].clone();
        let second_id = second.state().unwrap()["owner_id"].clone();
        assert_ne!(first_id, second_id);

        first.runtime = second_runtime.clone();
        let observation = first.state();
        first.runtime = first_runtime;
        first.close().unwrap();
        second.close().unwrap();

        assert_eq!(
            observation.unwrap_err().message,
            "the playback owner changed"
        );
    }
}
