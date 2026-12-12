// ABOUTME: Hosts the real engine in owned test resources without starting any source.
// ABOUTME: Preserves runtime files and explicitly shuts down only the test-owned owner.
#![allow(dead_code)]
pub mod process;
pub mod proxy;
pub mod widgets;
use earph_core::{
    control::Command,
    ids::{OwnerId, RequestId, ZoneId},
};
use earph_desktop::{
    DeliveryFailure, OwnerClient, Presentation, Reply, ReplyStatus, Request, StateView,
    gui::GuiController,
};
use std::{
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        fd::{AsFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::PathBuf,
    process::{Child, Command as ProcessCommand, ExitStatus, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub fn unique() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "ed-{:x}-{:x}-{:x}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}
pub fn query(payload: Command) -> Request {
    Request::query(
        RequestId::new(unique()).unwrap(),
        ZoneId::new("main").unwrap(),
        payload,
    )
    .unwrap()
}

pub fn uncertain_receipts(gui: &GuiController) -> Vec<String> {
    gui.receipts()
        .filter(|receipt| receipt.presentation == Presentation::Uncertain)
        .map(|receipt| {
            let envelope = receipt.request.envelope();
            let payload = serde_json::to_value(&envelope.payload).expect("serialized command");
            let method = payload["method"].as_str().expect("command method");
            let outcome = match receipt.outcome {
                Some(Err(DeliveryFailure::Local { code, .. })) => format!("Local {code}"),
                Some(Err(DeliveryFailure::Protocol(error))) => format!("Protocol {}", error.detail),
                Some(Ok(Reply::OwnerError(reply))) => format!("OwnerError {:?}", reply.error.code),
                Some(Ok(Reply::Receipt(reply))) => format!("Receipt {:?}", reply.status),
                None => "No completion".to_owned(),
            };
            format!("{method} {} {outcome}", envelope.request_id.as_str())
        })
        .collect()
}

const OWNER_TIMEOUT: Duration = Duration::from_secs(8);
const CHILD_RUNTIME: &str = "EARPH_DESKTOP_TEST_BARE_OWNER_RUNTIME";

// libtest includes this module under different paths in integration and library tests.
#[test]
#[ignore = "private bare owner process"]
fn serve_bare_owner() {
    let Some(runtime) = std::env::var_os(CHILD_RUNTIME) else {
        return;
    };
    let ready = UnixStream::from(io::stdin().as_fd().try_clone_to_owned().unwrap());
    let mut parent = ready.try_clone().unwrap();
    thread::spawn(move || {
        // The parent keeps its end open until it reaps us. EOF means it disappeared.
        let _ = parent.read_exact(&mut [0]);
        std::process::exit(1);
    });
    let owner = earph_engine::EngineOwner::bind(runtime.as_ref());
    let identity = owner
        .as_ref()
        .map(|owner| owner.snapshot().owner_id.expect("bound owner identity"))
        .map_err(ToString::to_string);
    serde_json::to_writer(&ready, &identity).unwrap();
    ready.shutdown(Shutdown::Write).unwrap();
    if let Ok(owner) = owner {
        owner.serve().unwrap();
    }
}

struct OwnerProcess {
    child: Child,
    connection: UnixStream,
}

impl OwnerProcess {
    fn wait(&mut self) -> io::Result<ExitStatus> {
        let deadline = Instant::now() + OWNER_TIMEOUT;
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "bare owner did not exit",
                ));
            }
            thread::sleep(Duration::from_millis(2));
        }
    }
}

impl Drop for OwnerProcess {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            return;
        }
        if let Err(error) = self.child.kill().and_then(|()| self.wait()) {
            let _ = writeln!(
                io::stderr(),
                "cannot retire bare owner {}: {error}",
                self.child.id()
            );
        }
    }
}

pub struct Owner {
    pub runtime: PathBuf,
    identity: OwnerId,
    process: Option<OwnerProcess>,
}
impl Owner {
    pub fn start() -> Self {
        Self::at(earph_test::socket_path())
    }
    pub fn at(runtime: PathBuf) -> Self {
        let (_, entry) = concat!(module_path!(), "::serve_bare_owner")
            .split_once("::")
            .unwrap();
        let (ready, child_ready) = UnixStream::pair().unwrap();
        ready.set_read_timeout(Some(OWNER_TIMEOUT)).unwrap();
        let child = ProcessCommand::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", entry, "--nocapture"])
            .env(CHILD_RUNTIME, &runtime)
            .stdin(OwnedFd::from(child_ready))
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let process = OwnerProcess {
            child,
            connection: ready,
        };
        let identity: Result<OwnerId, String> =
            serde_json::from_reader(&process.connection).expect("bare owner startup reply");
        Self {
            runtime,
            identity: identity.expect("bare owner bind"),
            process: Some(process),
        }
    }
    pub fn client(&self) -> OwnerClient {
        OwnerClient::attach(self.runtime.to_str().unwrap().to_owned()).unwrap()
    }
    #[track_caller]
    pub fn state(&self) -> StateView {
        let Reply::Receipt(receipt) = self.client().request(&query(Command::State)).unwrap() else {
            panic!("state receipt")
        };
        receipt.state().unwrap().clone()
    }
    pub fn stop(&mut self) {
        let Some(mut child) = self.process.take() else {
            return;
        };
        let state = self.state();
        assert_eq!(
            state.owner_id.as_ref(),
            Some(&self.identity),
            "bare owner changed before shutdown"
        );
        let command = Request::mutation(
            RequestId::new(unique()).unwrap(),
            &state,
            Command::OwnerShutdown,
        )
        .unwrap();
        let reply = self
            .client()
            .request(&command)
            .expect("bare owner shutdown reply");
        match reply {
            Reply::Receipt(receipt) => assert!(
                matches!(receipt.status, ReplyStatus::Applied | ReplyStatus::Accepted),
                "bare owner shutdown {:?}: {:?}",
                receipt.status,
                receipt.error
            ),
            Reply::OwnerError(reply) => panic!("bare owner shutdown: {:?}", reply.error),
        }
        let status = child.wait().expect("bare owner shutdown");
        assert!(status.success(), "bare owner exited with {status}");
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        if !thread::panicking() {
            self.stop();
        }
    }
}

pub fn profile_payload() -> Command {
    let port = serde_json::json!({"domain":"pcm","sample_rate_hz":48000,"channels":"stereo","precision":"signed16","max_quantum_frames":64});
    serde_json::from_value(serde_json::json!({"method":"profiles.create","id":"desktop-profile",
        "draft":{"name":"Owned desktop intent","source_policy":"local_file","fidelity":"compatible_conversion",
        "output":{"backend":"alsa","route":"system","device_id":"offline","manual_setup":"headphones"},
        "volume":{"mode":"software","software_cap_millidecibels":-20000,"hardware_cap_millidecibels":null},
        "latency":{"mode":"balanced","max_resident_bytes":268435456,"max_preparation_bytes":268435456,"max_latency_frames":null},"corrections":[]},
        "graph":{"graph":{"schema_version":1,"output":"out","nodes":[{"id":"in","kind":{"kind":"input"},"format":port},{"id":"out","kind":{"kind":"output"},"format":port}],"edges":[{"from":"in","to":"out","from_port":0,"to_port":0}]},"processing":{"kind":"integer_bypass"}}})).unwrap()
}
