// ABOUTME: Exercises the Ping deadline of the transport loop on a real socket.
// ABOUTME: Stalls the Network thread on its own state lock, as a stopped process stalls it.
use super::*;
use earph_core::ids::OwnerId;
use earph_sendspin::{
    pairing::{RecordCatalog, RecordUpdate},
    session::AdmissionProposal,
};
use std::{
    io::{Read, Write},
    net::{IpAddr, TcpListener, UdpSocket},
};

struct Services;
impl SendspinServices for Services {
    fn admission(&mut self, _: AdmissionProposal) -> Operation<Result<bool, DriverError>> {
        panic!("the peer never completes a handshake")
    }
    fn candidate(&mut self, _: AttemptId) -> Operation<Result<Candidate, DriverError>> {
        panic!("the peer never completes a handshake")
    }
    fn commit(&mut self, _: AttemptId, _: RecordUpdate) -> Operation<Result<(), CommitOutcome>> {
        panic!("the peer never completes a handshake")
    }
}
/// The permit refuses loopback, so the peer listens on the host's private address.
fn interface() -> IpAddr {
    let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
    socket.connect("192.0.2.1:9").unwrap();
    socket.local_addr().unwrap().ip()
}

/// A stopped process leaves the Pong unread in the socket while the reply allowance passes.
/// The loop must read that Pong before it judges the allowance.
#[test]
fn a_pong_that_waited_unread_through_a_stall_keeps_the_connection() {
    const REPLY: Duration = Duration::from_millis(100);
    let listener = TcpListener::bind((interface(), 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let permit = SendspinConnectPermit::new(
        OwnerId::new("fixture").unwrap(),
        1,
        1,
        Instant::now() + Duration::from_secs(10),
        &format!("ws://fixture.invalid:{}/sendspin", address.port()),
        vec![address.ip()],
    )
    .unwrap();
    let (pinged_tx, pinged_rx) = mpsc::channel();
    let (stalled_tx, stalled_rx) = mpsc::channel::<()>();
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let peer = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut socket = tokio_tungstenite::tungstenite::accept(stream).unwrap();
        assert!(socket.read().unwrap().is_text());
        // From here the peer writes raw frames, so it decides when its Pong leaves.
        let stream = socket.get_mut();
        let mut bytes = [0; 64];
        assert!(stream.read(&mut bytes).unwrap() >= 6);
        assert_eq!(bytes[0], 0x89, "the client sent a Ping");
        pinged_tx.send(()).unwrap();
        stalled_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        // The Network thread now waits for its state lock. Six of its ticks pass first.
        thread::sleep(Duration::from_millis(30));
        // An empty unmasked Pong. Later ones answer the later Pings.
        while done_rx.recv_timeout(Duration::from_millis(5)).is_err() {
            if stream.write_all(&[0x8A, 0x00]).is_err() {
                break;
            }
        }
    });
    let mut worker = SendspinWorker::default();
    let handle = worker
        .start(
            permit.clone(),
            &permit,
            SessionConfig {
                private: [5; 32],
                pairing_psk: [7; 32],
                connection_generation: 1,
                hello: serde_json::json!({"name":"fixture","supported_roles":[]}),
                catalog: RecordCatalog::new(5).unwrap(),
                protected: vec![],
                limits: crate::sendspin::roleless_session_limits(),
            },
            ClockConfiguration {
                domain: crate::sendspin::MonotonicDomain::new(1).unwrap(),
                policy: earph_sendspin::timing::TimePolicy::new(250_000, 9_000_000, 20_000_000)
                    .unwrap(),
            },
            Box::new(Services),
            DriverLimits {
                ping_ms: 20,
                pong_ms: REPLY.as_millis() as u64,
                ..DriverLimits::default()
            },
        )
        .unwrap();
    pinged_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    {
        // The loop takes this lock at the top of each iteration, before it judges any deadline.
        let stall = handle.shared.lock();
        stalled_tx.send(()).unwrap();
        thread::sleep(REPLY + Duration::from_millis(150));
        drop(stall);
    }
    // A loop that judged first has ended by now. A whole reply allowance passes as well.
    thread::sleep(REPLY + Duration::from_millis(50));
    let terminal = handle.observer().observation().terminal;
    // A peer whose client gave up has already ended. The assertion below reports that.
    let _ = done_tx.send(());
    assert_eq!(
        terminal, None,
        "the Pong arrived inside the reply allowance"
    );
    handle.cancel();
    worker.retire().unwrap();
    peer.join().unwrap();
}
