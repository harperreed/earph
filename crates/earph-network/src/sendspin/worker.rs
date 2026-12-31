// ABOUTME: Serializes WebSocket messages and complete session write receipts.
// ABOUTME: Retains one socket and acknowledged service work until retirement.
use earph_sendspin::{
    message::ReceiveStamp,
    session::{TransportKind, TransportWrite},
};
use futures_util::Sink;
use std::{
    pin::Pin,
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Error, Message, error::ProtocolError},
};

struct PendingWrite {
    write: TransportWrite,
    started: bool,
}
impl PendingWrite {
    /// Once the session issues a record, even a failed socket start needs a receipt.
    fn begin_ready<S: AsyncRead + AsyncWrite + Unpin>(
        socket: &mut WebSocketStream<S>,
        session: &mut ClientSession,
        clock: &ClockDriver,
        write: TransportWrite,
    ) -> Result<Self, DriverError> {
        let mut pending = Self {
            write,
            started: false,
        };
        if let Err(error) = pending.start_ready(socket) {
            let _ = session.complete_write(
                pending.write.id,
                WriteResult::Uncertain,
                clock.domain.milliseconds(),
            );
            return Err(websocket_error(error));
        }
        Ok(pending)
    }
    fn poll<S: AsyncRead + AsyncWrite + Unpin>(
        &mut self,
        socket: &mut WebSocketStream<S>,
        cx: &mut Context<'_>,
        closed: bool,
    ) -> Poll<Result<(), Error>> {
        if closed {
            return Poll::Ready(Err(Error::AlreadyClosed));
        }
        if !self.started {
            std::task::ready!(Pin::new(&mut *socket).poll_ready(cx))?;
            self.start_ready(socket)?;
        }
        Pin::new(socket).poll_flush(cx)
    }
    fn start_ready<S: AsyncRead + AsyncWrite + Unpin>(
        &mut self,
        socket: &mut WebSocketStream<S>,
    ) -> Result<(), Error> {
        let bytes = std::mem::take(&mut self.write.bytes);
        let message = match self.write.kind {
            TransportKind::Binary => Message::Binary(bytes.into()),
            TransportKind::Text => Message::Text(
                String::from_utf8(bytes)
                    .map_err(|_| Error::AlreadyClosed)?
                    .into(),
            ),
        };
        Pin::new(&mut *socket).start_send(message)?;
        self.started = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use earph_sendspin::{pairing::RecordCatalog, session::*};
    use serde_json::json;
    use std::{
        future::poll_fn,
        task::{Poll, Waker},
    };
    use tokio::io::AsyncReadExt;
    use tokio_tungstenite::tungstenite::protocol::Role;

    fn session() -> ClientSession {
        ClientSession::new(
            SessionConfig {
                private: [5; 32],
                pairing_psk: [7; 32],
                connection_generation: 1,
                hello: json!({"name":"fixture","supported_roles":[]}),
                catalog: RecordCatalog::new(5).unwrap(),
                protected: vec![],
                limits: SessionLimits::default(),
            },
            0,
        )
        .unwrap()
    }
    #[test]
    fn buffered_write_cannot_acknowledge_session_before_complete_flush() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (transport, mut consumer) = tokio::io::duplex(1);
                let mut socket =
                    WebSocketStream::from_raw_socket(transport, Role::Client, None).await;
                let mut session = session();
                let mut pending = PendingWrite {
                    write: session.next_write(0).unwrap().unwrap(),
                    started: false,
                };
                let mut cx = Context::from_waker(Waker::noop());
                assert!(
                    pending.poll(&mut socket, &mut cx, false).is_pending(),
                    "buffered start_send is not complete flush"
                );
                assert!(pending.started);
                assert_eq!(session.phase(), SessionPhase::SendingInit);
                assert!(session.next_write(1).unwrap().is_none());
                assert_eq!(session.handshake_hash(), None);
                let drain = async move {
                    let mut bytes = Vec::new();
                    consumer.read_to_end(&mut bytes).await.unwrap();
                    bytes
                };
                let send = async {
                    poll_fn(|cx| pending.poll(&mut socket, cx, false))
                        .await
                        .unwrap();
                    session
                        .complete_write(pending.write.id, WriteResult::Complete, 2)
                        .unwrap();
                    assert_eq!(session.phase(), SessionPhase::AwaitServerInit);
                    assert!(
                        session
                            .complete_write(pending.write.id, WriteResult::Complete, 2)
                            .unwrap()
                            .is_empty()
                    );
                    drop(socket);
                };
                let (_, bytes) = futures_util::future::join(send, drain).await;
                assert!(bytes.len() > 1);
            });
    }
    #[test]
    fn observed_close_never_produces_a_complete_receipt() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (transport, _consumer) = tokio::io::duplex(1);
                let mut socket =
                    WebSocketStream::from_raw_socket(transport, Role::Client, None).await;
                let mut session = session();
                let mut pending = PendingWrite {
                    write: session.next_write(0).unwrap().unwrap(),
                    started: false,
                };
                let mut cx = Context::from_waker(Waker::noop());
                assert!(matches!(
                    pending.poll(&mut socket, &mut cx, true),
                    Poll::Ready(Err(_))
                ));
                assert!(
                    session
                        .complete_write(pending.write.id, WriteResult::Uncertain, 1)
                        .is_err()
                );
                assert_eq!(session.phase(), SessionPhase::Closed);
            });
    }
    #[test]
    fn actual_peer_close_preserves_uncertain_receipt_even_when_adapter_flush_succeeds() {
        use futures_util::StreamExt;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (transport, peer) = tokio::io::duplex(1);
                let mut peer = WebSocketStream::from_raw_socket(peer, Role::Server, None).await;
                let mut socket =
                    WebSocketStream::from_raw_socket(transport, Role::Client, None).await;
                let mut session = session();
                let mut pending = PendingWrite {
                    write: session.next_write(0).unwrap().unwrap(),
                    started: false,
                };
                assert!(
                    pending
                        .poll(&mut socket, &mut Context::from_waker(Waker::noop()), false)
                        .is_pending()
                );
                let remote = async move {
                    peer.close(None).await.unwrap();
                    assert!(matches!(peer.next().await, Some(Ok(Message::Text(_)))));
                    assert!(matches!(peer.next().await, Some(Ok(Message::Close(_)))));
                };
                let local = async {
                    assert!(matches!(socket.next().await, Some(Ok(Message::Close(_)))));
                    assert!(
                        pending
                            .poll(&mut socket, &mut Context::from_waker(Waker::noop()), true)
                            .is_ready()
                    );
                    assert!(
                        session
                            .complete_write(pending.write.id, WriteResult::Uncertain, 1)
                            .is_err()
                    );
                    assert_eq!(session.phase(), SessionPhase::Closed);
                    // The original issued bytes drain on this socket, followed by the queued reply.
                    flush_close_reply(&mut socket, Instant::now() + Duration::from_secs(1))
                        .await
                        .unwrap();
                    assert!(
                        session
                            .complete_write(pending.write.id, WriteResult::Complete, 2)
                            .unwrap()
                            .is_empty()
                    );
                    assert_eq!(session.phase(), SessionPhase::Closed);
                    drop(socket);
                };
                tokio::time::timeout(
                    Duration::from_secs(2),
                    futures_util::future::join(local, remote),
                )
                .await
                .unwrap();
            });
    }
    #[test]
    fn a_blocked_close_reply_expires_without_acknowledging_its_pending_write() {
        use futures_util::StreamExt;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (transport, peer) = tokio::io::duplex(1);
                let mut socket =
                    WebSocketStream::from_raw_socket(transport, Role::Client, None).await;
                let mut peer = WebSocketStream::from_raw_socket(peer, Role::Server, None).await;
                let mut session = session();
                let mut pending = PendingWrite {
                    write: session.next_write(0).unwrap().unwrap(),
                    started: false,
                };
                assert!(
                    pending
                        .poll(&mut socket, &mut Context::from_waker(Waker::noop()), false)
                        .is_pending()
                );
                let (release, gate) = tokio::sync::oneshot::channel();
                let remote = async move {
                    peer.close(None).await.unwrap();
                    gate.await.unwrap();
                };
                let local = async {
                    assert!(matches!(socket.next().await, Some(Ok(Message::Close(_)))));
                    assert!(
                        session
                            .complete_write(pending.write.id, WriteResult::Uncertain, 1)
                            .is_err()
                    );
                    assert_eq!(
                        flush_close_reply(&mut socket, Instant::now() + Duration::from_millis(20))
                            .await,
                        Err(DriverError::Deadline)
                    );
                    assert_eq!(session.phase(), SessionPhase::Closed);
                    assert!(
                        session
                            .complete_write(pending.write.id, WriteResult::Complete, 2)
                            .unwrap()
                            .is_empty()
                    );
                    release.send(()).unwrap();
                    drop(socket);
                };
                tokio::time::timeout(
                    Duration::from_secs(2),
                    futures_util::future::join(local, remote),
                )
                .await
                .unwrap();
            });
    }
}

use super::{
    ClockConfiguration, ClockObservation, DriverError, DriverLimits, Operation,
    SendspinConnectPermit, SendspinServices, clock::ClockDriver,
};
use super::{
    PlayerObservation,
    player::{PLAYER_ROLE, PlayerMetadata, Profile, StateUpdate, metadata_capacity_bytes},
};
use earph_sendspin::{
    controller::{self, ControllerCommand, ControllerState},
    pairing::{AttemptId, Candidate, CommitOutcome},
    session::{
        AdmissionId, ApplicationMessage, ClientSession, SessionConfig, SessionError, SessionEvent,
        SessionLimits, SessionPhase, WriteResult,
    },
};
use earph_sendspin::{
    player::{PlayerCommand, PlayerEvent, PlayerState, PlayerSupport, StreamFormat},
    timing::UsableMapping,
};
use futures_util::Stream;
use std::{
    collections::VecDeque,
    future::{Future, poll_fn},
    net::SocketAddr,
    sync::{
        Arc, Mutex, MutexGuard, TryLockError,
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tokio::net::TcpStream;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetirementState {
    Starting,
    Connected,
    Closing,
    AwaitCommit,
    Exited,
    Joined,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceKind {
    Admission,
    Candidate,
    Commit,
}
#[path = "display.rs"]
mod display;
pub use display::Display;

#[derive(Debug, Clone)]
pub struct Observation {
    pub connection_generation: u64,
    pub phase: SessionPhase,
    pub handshake_generation: u64,
    /// Unavailable: the reducer owns this deadline and exposes no getter.
    pub session_deadline_ms: Option<u64>,
    pub transport_deadline_ms: Option<u64>,
    pub service_deadline_ms: Option<u64>,
    pub retirement: RetirementState,
    pub terminal: Option<DriverError>,
    /// The status code of the peer's WebSocket Close. `None` without a Close or without a code.
    pub close_code: Option<u16>,
    /// The HTTP status that answered the WebSocket upgrade instead of 101.
    pub upgrade_status: Option<u16>,
    pub joined: bool,
    pub command_entries: usize,
    pub producer_bytes: usize,
    pub producer_high_water: usize,
    pub event_entries: usize,
    pub event_bytes: usize,
    pub event_high_water: usize,
    pub pending_write: bool,
    pub pending_admission: bool,
    pub pending_candidate: bool,
    pub pending_commit: bool,
    pub writes_completed: u64,
    pub recovery_required: bool,
    pub received_messages: u64,
    pub last_arrival: Option<ReceiveStamp>,
    pub clock: Option<ClockObservation>,
    pub player: Option<PlayerObservation>,
    /// What the server takes upstream now. `None` while the controller role is not active.
    /// An active role without a state yet offers nothing.
    pub controller: Option<ControllerState>,
    pub display: Display,
    artwork_active: bool,
    /// Admitted controller commands that never left: the offer changed, the role left, or the session refused them.
    pub controller_dropped: u64,
    /// Controller states that this client could not read. Each one left the empty offer.
    pub controller_malformed: u64,
}
struct QueuedEvent {
    event: SessionEvent,
    player: Option<PlayerObservation>,
    player_metadata: Option<PlayerMetadata>,
}
/// Why the player ends a connection on its own. The transport says so in `client/goodbye`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Farewell {
    /// The user stopped this source or gave the output to another source.
    UserRequest,
    /// The player process shuts down.
    Shutdown,
}
impl Farewell {
    /// The `reason` of the specification's `client/goodbye`.
    pub fn reason(self) -> &'static str {
        match self {
            Self::UserRequest => "user_request",
            Self::Shutdown => "shutdown",
        }
    }
}
/// A local close waits at most this long for its goodbye to leave. Admitted, not measured.
const GOODBYE_MS: u64 = 200;
struct State {
    observation: Observation,
    commands: VecDeque<Command>,
    events: VecDeque<QueuedEvent>,
    returned_events: mpsc::Receiver<SessionEvent>,
    cancelled: bool,
    /// The goodbye that the cancelled connection sends before it closes.
    farewell: Option<Farewell>,
}
impl State {
    // Only goodbye uses the generic producer. Display storage shares the same eight-MiB budget.
    fn player_limits(mut limits: DriverLimits) -> DriverLimits {
        limits.producer_bytes = limits.producer_bytes.min(64 * 1024);
        limits
    }
    // Reserve the current, scheduled and last published track text with their allocation overhead.
    const DISPLAY_BYTES: usize = super::artwork::MEMORY_BYTES + 4096;
    // The live player publishes state and consumes events during a render period.
    fn player_queues(
        limits: DriverLimits,
        session: SessionLimits,
    ) -> Result<(VecDeque<Command>, VecDeque<QueuedEvent>), DriverError> {
        let commands = VecDeque::with_capacity(limits.commands);
        let events = VecDeque::with_capacity(limits.events);
        // Admission caps the two queues at 16 commands and 32 events.
        // A consumer can also hold one metadata copy per outstanding lease.
        let storage = commands.capacity() * size_of::<Command>()
            + events.capacity() * size_of::<QueuedEvent>()
            + limits.events * size_of::<Option<PlayerMetadata>>()
            + Self::DISPLAY_BYTES;
        limits.validate_with_player_storage(session, storage)?;
        Ok((commands, events))
    }
    fn set_controller(&mut self, offer: Option<ControllerState>) {
        // A later offer must never revive a command withdrawn while the socket was busy.
        let before = self.commands.len();
        self.commands.retain(|command| match command {
            Command::Controller(request) => offer.is_some_and(|state| state.offers(*request)),
            _ => true,
        });
        let dropped = before - self.commands.len();
        self.observation.command_entries -= dropped;
        self.observation.controller_dropped = self
            .observation
            .controller_dropped
            .saturating_add(dropped as u64);
        self.observation.controller = offer;
    }
    fn revoke_player(&mut self) {
        self.set_controller(None);
        self.observation.display = Display::default();
        self.observation.artwork_active = false;
        if let Some(player) = &mut self.observation.player {
            player.participating = false;
            player.state_sent = false;
            player.available = false;
            let mut entries = 0;
            let mut bytes = 0;
            self.events.retain(|queued| {
                if matches!(&queued.event, SessionEvent::Message(message) if message.id == 4) {
                    entries += 1;
                    bytes += event_bytes(&queued.event);
                    false
                } else {
                    true
                }
            });
            self.observation.event_entries -= entries;
            self.observation.event_bytes -= bytes;
        }
    }
    fn discard_commands(&mut self) {
        let bytes = self
            .commands
            .iter()
            .map(|command| match command {
                Command::Send(message) => message.body.capacity(),
                Command::CancelPairing | Command::PlayerState(_) | Command::Controller(_) => 0,
            })
            .sum::<usize>();
        self.observation.producer_bytes -= bytes;
        self.observation.command_entries -= self.commands.len();
        self.commands.clear();
    }
}
struct ProducerAdmission<'a> {
    shared: &'a Shared,
    bytes: usize,
    queued: bool,
}
impl Drop for ProducerAdmission<'_> {
    fn drop(&mut self) {
        if !self.queued {
            let mut state = self.shared.lock();
            state.observation.producer_bytes -= self.bytes;
            state.observation.command_entries -= 1;
        }
    }
}
const CLOSE_WITHOUT_GOODBYE: u8 = 1;
const CLOSE_FOR_USER: u8 = 2;
const CLOSE_FOR_SHUTDOWN: u8 = 3;

struct Shared {
    requested_close: AtomicU8,
    return_event: mpsc::SyncSender<SessionEvent>,
    state: Mutex<State>,
    limits: DriverLimits,
    domain: super::MonotonicDomain,
}
impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !state.cancelled {
            let close = self.requested_close.load(Ordering::Acquire);
            if close != 0 {
                state.cancelled = true;
                state.farewell = match close {
                    CLOSE_FOR_USER => Some(Farewell::UserRequest),
                    CLOSE_FOR_SHUTDOWN => Some(Farewell::Shutdown),
                    _ => None,
                };
                state.revoke_player();
            }
        }
        // Only the network and control paths take this blocking lock.
        while let Ok(event) = state.returned_events.try_recv() {
            state.observation.event_entries -= 1;
            state.observation.event_bytes -= event_bytes(&event);
        }
        state
    }
    fn try_lock(&self) -> Result<MutexGuard<'_, State>, DriverError> {
        match self.state.try_lock() {
            Ok(state) => Ok(state),
            Err(TryLockError::Poisoned(error)) => Ok(error.into_inner()),
            Err(TryLockError::WouldBlock) => Err(DriverError::Busy),
        }
    }
    fn request_close(&self, close: u8) {
        // The first caller owns the reason, including cancellation without a goodbye.
        let _ =
            self.requested_close
                .compare_exchange(0, close, Ordering::Release, Ordering::Relaxed);
    }
    fn cancel(&self) {
        self.request_close(CLOSE_WITHOUT_GOODBYE);
    }
    fn leave(&self, farewell: Farewell) {
        self.request_close(match farewell {
            Farewell::UserRequest => CLOSE_FOR_USER,
            Farewell::Shutdown => CLOSE_FOR_SHUTDOWN,
        });
    }
    fn lease(self: &Arc<Self>, queued: QueuedEvent) -> EventLease {
        EventLease {
            event: queued.event,
            shared: self.clone(),
            player: queued.player,
            player_metadata: queued.player_metadata,
        }
    }
    fn terminal(&self, error: DriverError) {
        let mut s = self.lock();
        s.observation.terminal.get_or_insert(error);
        s.revoke_player();
    }
    fn admit_producer(&self, bytes: usize) -> Result<ProducerAdmission<'_>, DriverError> {
        let mut state = self.lock();
        if state.cancelled || state.observation.terminal.is_some() {
            return Err(DriverError::Cancelled);
        }
        let total = state
            .observation
            .producer_bytes
            .checked_add(bytes)
            .ok_or(DriverError::Budget)?;
        if state.observation.command_entries >= self.limits.commands
            || total > self.limits.producer_bytes
        {
            return Err(DriverError::Budget);
        }
        state.observation.producer_bytes = total;
        state.observation.command_entries += 1;
        state.observation.producer_high_water = state.observation.producer_high_water.max(total);
        Ok(ProducerAdmission {
            shared: self,
            bytes,
            queued: false,
        })
    }
    fn pop_command_if(
        &self,
        ready: impl FnOnce(&Command) -> bool,
    ) -> Option<(Command, ProducerAdmission<'_>)> {
        let mut state = self.lock();
        if !ready(state.commands.front()?) {
            return None;
        }
        let command = state.commands.pop_front()?;
        let bytes = match &command {
            Command::Send(message) => message.body.capacity(),
            Command::CancelPairing | Command::PlayerState(_) | Command::Controller(_) => 0,
        };
        Some((
            command,
            ProducerAdmission {
                shared: self,
                bytes,
                queued: false,
            },
        ))
    }
    /// Queues one controller command. The server's latest state must offer it.
    fn admit_controller(&self, command: ControllerCommand) -> Result<(), DriverError> {
        let mut s = self.lock();
        if s.cancelled || s.observation.terminal.is_some() {
            return Err(DriverError::Cancelled);
        }
        if !s
            .observation
            .controller
            .is_some_and(|state| state.offers(command))
        {
            return Err(DriverError::Admission);
        }
        if s.observation.command_entries >= self.limits.commands {
            return Err(DriverError::Budget);
        }
        s.commands.push_back(Command::Controller(command));
        s.observation.command_entries += 1;
        Ok(())
    }
    fn arrival(&self, arrival: ReceiveStamp) -> Result<(), DriverError> {
        let mut s = self.lock();
        s.observation.received_messages = s
            .observation
            .received_messages
            .checked_add(1)
            .ok_or(DriverError::Budget)?;
        s.observation.last_arrival = Some(arrival);
        Ok(())
    }
    fn publish(&self, event: SessionEvent) -> Result<(), DriverError> {
        self.publish_player(event, None)
    }
    fn publish_player(
        &self,
        event: SessionEvent,
        player_metadata: Option<PlayerMetadata>,
    ) -> Result<(), DriverError> {
        let mut state = self.lock();
        let player = state.observation.player;
        self.enqueue(
            &mut state,
            QueuedEvent {
                event,
                player,
                player_metadata,
            },
        )
    }
    fn enqueue(&self, s: &mut State, queued: QueuedEvent) -> Result<(), DriverError> {
        let bytes = event_bytes(&queued.event);
        let n = s
            .observation
            .event_bytes
            .checked_add(bytes)
            .ok_or(DriverError::Budget)?;
        if s.observation.event_entries >= self.limits.events || n > self.limits.event_bytes {
            return Err(DriverError::Budget);
        }
        s.observation.event_bytes = n;
        s.observation.event_entries += 1;
        s.observation.event_high_water = s.observation.event_high_water.max(n);
        s.events.push_back(queued);
        Ok(())
    }
}
/// True for a `server/unpair`: the server dropped its pairing record for this client.
fn unpairs(message: &earph_sendspin::message::Complete) -> bool {
    message.id == 0
        && earph_sendspin::message::Envelope::parse(&message.body)
            .is_ok_and(|envelope| envelope.kind == "server/unpair")
}
fn event_bytes(e: &SessionEvent) -> usize {
    match e {
        SessionEvent::Unsent(m) => m.body.capacity(),
        SessionEvent::Message(m) => m.body.capacity(),
        SessionEvent::Activated(n) => n
            .roles
            .iter()
            .chain(&n.removed_roles)
            .chain(&n.activities)
            .map(String::capacity)
            .sum(),
        _ => 0,
    }
}
/// Keeps its payload charged until a network or control caller collects the returned event.
/// The live player owns an observer across each render period, so returning a lease cannot free its payload there.
/// After retirement, the last owner also destroys the connection and any remaining events.
pub struct EventLease {
    event: SessionEvent,
    shared: Arc<Shared>,
    player: Option<PlayerObservation>,
    player_metadata: Option<PlayerMetadata>,
}
impl EventLease {
    pub fn event(&self) -> &SessionEvent {
        &self.event
    }
    /// Decode while retaining this lease, so its payload stays charged to Network.
    pub fn player_event(&self) -> Option<PlayerEvent<'_>> {
        let SessionEvent::Message(message) = &self.event else {
            return None;
        };
        self.player_metadata
            .and_then(|metadata| metadata.borrow(message))
    }
    /// The volume or mute command of this `server/command`, typed once the sent player state offered it.
    pub fn player_command(&self) -> Option<PlayerCommand> {
        self.player_metadata.and_then(PlayerMetadata::command)
    }
    pub fn player_activation_generation(&self) -> Option<u64> {
        self.player.map(|p| p.activation_generation)
    }
    /// Captured delivery fact only. Engine must recheck current authority and output readiness.
    /// When false, retain timeline accounting through `apply(..., accept_audio=false, ...)`.
    pub fn player_available(&self) -> bool {
        self.player
            .is_some_and(|p| p.participating && p.state_sent && p.available)
    }
}
impl std::fmt::Debug for EventLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EventLease([REDACTED])")
    }
}
impl Drop for EventLease {
    fn drop(&mut self) {
        // Each admitted event owns one return slot. Shared keeps its receiver alive.
        let event = std::mem::replace(&mut self.event, SessionEvent::Closed);
        self.shared
            .return_event
            .try_send(event)
            .expect("a charged event always has a return slot");
    }
}
#[derive(Debug)]
pub struct ProducerRejected {
    pub error: DriverError,
    pub message: ApplicationMessage,
}
enum Command {
    Send(ApplicationMessage),
    CancelPairing,
    PlayerState(StateUpdate),
    Controller(ControllerCommand),
}
struct Job {
    shared: Arc<Shared>,
    thread: JoinHandle<()>,
    done: mpsc::Receiver<()>,
}
#[derive(Default)]
pub struct SendspinWorker {
    active: Option<Job>,
    recovery_required: bool,
    /// Whether the next player connection declares the controller role.
    controller: bool,
}
pub struct SendspinHandle {
    shared: Arc<Shared>,
}
#[derive(Clone)]
pub struct SendspinObserver {
    shared: Arc<Shared>,
}
impl SendspinWorker {
    pub fn start(
        &mut self,
        permit: SendspinConnectPermit,
        current: &SendspinConnectPermit,
        config: SessionConfig,
        clock: ClockConfiguration,
        services: Box<dyn SendspinServices>,
        limits: DriverLimits,
    ) -> Result<SendspinHandle, DriverError> {
        self.start_profile(
            permit,
            current,
            config,
            clock,
            services,
            limits,
            Profile::Core,
        )
    }
    /// Opens a roleless connection for one operator-requested dynamic pairing attempt.
    pub fn start_code_setup(
        &mut self,
        permit: SendspinConnectPermit,
        current: &SendspinConnectPermit,
        config: SessionConfig,
        clock: ClockConfiguration,
        services: Box<dyn SendspinServices>,
        limits: DriverLimits,
    ) -> Result<SendspinHandle, DriverError> {
        self.start_profile(
            permit,
            current,
            config,
            clock,
            services,
            limits,
            Profile::CodeSetup,
        )
    }
    /// Makes the next player connection declare the controller role beside the player role.
    /// Without this call the paired playback session receives no upstream transport controls.
    pub fn with_controller(mut self, declared: bool) -> Self {
        self.controller = declared;
        self
    }
    /// Engine must prepare its bounded player implementation before offering this profile.
    #[allow(clippy::too_many_arguments)]
    pub fn start_player(
        &mut self,
        permit: SendspinConnectPermit,
        current: &SendspinConnectPermit,
        config: SessionConfig,
        clock: ClockConfiguration,
        services: Box<dyn SendspinServices>,
        limits: DriverLimits,
        support: PlayerSupport,
    ) -> Result<SendspinHandle, DriverError> {
        self.start_profile(
            permit,
            current,
            config,
            clock,
            services,
            limits,
            Profile::Player(support, self.controller),
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn start_profile(
        &mut self,
        permit: SendspinConnectPermit,
        current: &SendspinConnectPermit,
        mut config: SessionConfig,
        clock: ClockConfiguration,
        services: Box<dyn SendspinServices>,
        limits: DriverLimits,
        profile: Profile,
    ) -> Result<SendspinHandle, DriverError> {
        if self.active.is_some() {
            return Err(DriverError::Busy);
        }
        if self.recovery_required {
            return Err(DriverError::StorageUncertain);
        }
        if &permit != current || config.connection_generation != permit.connection {
            return Err(DriverError::Admission);
        }
        if permit.expires <= Instant::now() {
            return Err(DriverError::Expired);
        }
        limits.validate(config.limits)?;
        let limits = if matches!(profile, Profile::Player(..)) {
            State::player_limits(limits)
        } else {
            limits
        };
        let (commands, events) = if matches!(profile, Profile::Player(..)) {
            State::player_queues(limits, config.limits)?
        } else {
            (VecDeque::new(), VecDeque::new())
        };
        if let Profile::Player(support, _) = profile {
            if support.buffer_capacity() > limits.event_bytes {
                return Err(DriverError::Budget);
            }
            if !services.playback_authorized() {
                return Err(DriverError::Admission);
            }
        }
        profile.hello(&mut config.hello)?;
        if config.catalog.capacity() != 5
            || config.catalog.records().len() > 5
            || config.catalog.superseded_ids().len() > 5
            || config.protected.len() > 5
        {
            return Err(DriverError::Budget);
        }
        config.catalog = config.catalog.clone();
        config.protected = config.protected.into_boxed_slice().into_vec();
        let now = clock.domain.milliseconds();
        let session = if matches!(profile, Profile::CodeSetup) {
            let remaining = permit.expires.saturating_duration_since(Instant::now());
            let milliseconds =
                u64::try_from(remaining.as_millis()).map_err(|_| DriverError::Deadline)?;
            ClientSession::new_code_setup(config, now, now.saturating_add(milliseconds))
        } else {
            ClientSession::new(config, now)
        }
        .map_err(session_error)?;
        let (return_event, returned_events) = mpsc::sync_channel(limits.events);
        let shared = Arc::new(Shared {
            requested_close: AtomicU8::new(0),
            return_event,
            limits,
            domain: clock.domain.clone(),
            state: Mutex::new(State {
                commands,
                events,
                returned_events,
                cancelled: false,
                farewell: None,
                observation: Observation {
                    connection_generation: permit.connection,
                    phase: session.phase(),
                    handshake_generation: session.handshake_generation(),
                    session_deadline_ms: None,
                    transport_deadline_ms: None,
                    service_deadline_ms: None,
                    retirement: RetirementState::Starting,
                    terminal: None,
                    close_code: None,
                    upgrade_status: None,
                    joined: false,
                    command_entries: 0,
                    producer_bytes: 0,
                    producer_high_water: 0,
                    event_entries: 0,
                    event_bytes: 0,
                    event_high_water: 0,
                    pending_write: false,
                    pending_admission: false,
                    pending_candidate: false,
                    pending_commit: false,
                    writes_completed: 0,
                    recovery_required: false,
                    received_messages: 0,
                    last_arrival: None,
                    clock: None,
                    player: matches!(profile, Profile::Player(..)).then(PlayerObservation::default),
                    controller: None,
                    display: Display::default(),
                    artwork_active: false,
                    controller_dropped: 0,
                    controller_malformed: 0,
                },
            }),
        });
        let owned = shared.clone();
        let (done_tx, done) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("earph-sendspin-network".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|_| DriverError::Internal)?;
                    runtime.block_on(run(
                        permit,
                        session,
                        ClockDriver::new(clock),
                        services,
                        owned.clone(),
                        profile,
                    ))
                }));
                if !matches!(result, Ok(Ok(()))) {
                    owned.terminal(match result {
                        Ok(Err(e)) => e,
                        _ => DriverError::Internal,
                    });
                }
                let mut s = owned.lock();
                if s.observation.pending_commit {
                    s.observation.recovery_required = true;
                }
                s.observation.retirement = RetirementState::Exited;
                s.observation.phase = SessionPhase::Closed;
                s.discard_commands();
                drop(s);
                let _ = done_tx.send(());
            })
            .map_err(|_| DriverError::Internal)?;
        self.active = Some(Job {
            shared: shared.clone(),
            thread,
            done,
        });
        Ok(SendspinHandle { shared })
    }
    /// One bounded wait; an incomplete owner stays Busy until a later successful join.
    pub fn retire(&mut self) -> Result<(), DriverError> {
        let Some(job) = &self.active else {
            return Ok(());
        };
        job.shared.cancel();
        match job
            .done
            .recv_timeout(Duration::from_millis(job.shared.limits.retire_ms))
        {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => return Err(DriverError::CleanupTimeout),
        }
        let job = self.active.take().expect("owned job");
        job.thread.join().map_err(|_| DriverError::Internal)?;
        let mut s = job.shared.lock();
        s.observation.joined = true;
        s.observation.retirement = RetirementState::Joined;
        self.recovery_required |= s.observation.recovery_required;
        if s.observation.pending_commit {
            return Err(DriverError::StorageUncertain);
        }
        Ok(())
    }
    /// Cancels the connection for a local reason. The transport sends that reason as `client/goodbye`
    /// before it closes, within a small bound. Call `retire` afterwards, as after any cancel.
    pub fn leave(&mut self, farewell: Farewell) {
        if let Some(job) = &self.active {
            job.shared.leave(farewell);
        }
    }
    /// Sends one transport command to the server that owns the queue.
    /// `Admission` means that the server's latest controller state does not offer it.
    /// The protocol has no reply, so success says only that the command waits for the socket.
    pub fn control(&self, command: ControllerCommand) -> Result<(), DriverError> {
        let job = self.active.as_ref().ok_or(DriverError::Cancelled)?;
        job.shared.admit_controller(command)
    }
    /// Call only after fresh caller-owned storage recovery resolves the previous uncertain document.
    pub fn acknowledge_recovery(&mut self) -> Result<(), DriverError> {
        if self.active.is_some() {
            return Err(DriverError::Busy);
        }
        self.recovery_required = false;
        Ok(())
    }
}
impl Drop for SendspinWorker {
    fn drop(&mut self) {
        if let Some(job) = self.active.take() {
            job.shared.cancel();
            let _ = job.thread.join();
            let mut s = job.shared.lock();
            s.observation.joined = true;
            s.observation.retirement = RetirementState::Joined;
        }
    }
}
impl SendspinHandle {
    pub fn observer(&self) -> SendspinObserver {
        SendspinObserver {
            shared: self.shared.clone(),
        }
    }
    pub fn cancel(&self) {
        self.shared.cancel();
    }
    /// Cancels the connection for a local reason, and says that reason to the server first.
    /// The goodbye is best effort and bounded. It never holds this caller.
    pub fn leave(&self, farewell: Farewell) {
        self.shared.leave(farewell);
    }
    /// Availability is Engine's declaration; this method verifies only current transport facts.
    pub fn try_player_state(
        &self,
        activation_generation: u64,
        mapping: UsableMapping,
        state: PlayerState,
        available: bool,
    ) -> Result<(), DriverError> {
        let mut s = self.shared.try_lock()?;
        if self.shared.requested_close.load(Ordering::Acquire) != 0
            || s.observation.terminal.is_some()
        {
            return Err(DriverError::Cancelled);
        }
        check_player_state(&s, activation_generation, mapping)?;
        let now = self.shared.domain.sample()?.microseconds();
        mapping
            .map_client_time(now, now, mapping.binding())
            .map_err(|_| DriverError::Clock)?;
        if s.observation.command_entries >= self.shared.limits.commands {
            return Err(DriverError::Budget);
        }
        let artwork = s.observation.artwork_active;
        s.commands.push_back(Command::PlayerState(StateUpdate {
            artwork,
            generation: activation_generation,
            mapping,
            state,
            available,
        }));
        s.observation.command_entries += 1;
        Ok(())
    }
    /// Only core goodbyes use generic JSON admission.
    pub fn try_send(&self, message: ApplicationMessage) -> Result<(), ProducerRejected> {
        let mut admission = match self.shared.admit_producer(message.body.capacity()) {
            Ok(admission) => admission,
            Err(error) => return Err(ProducerRejected { error, message }),
        };
        // Reservations bound all concurrent input bodies and their transient decoded payload copies.
        // Parsing owns no state lock, so cancellation and commit completion remain independent.
        let valid = message.id == 0
            && earph_sendspin::message::Envelope::parse(&message.body)
                .is_ok_and(|e| matches!(e.kind.as_str(), "client/goodbye"));
        let mut s = self.shared.lock();
        let error = if s.cancelled || s.observation.terminal.is_some() {
            Some(DriverError::Cancelled)
        } else if !valid {
            Some(DriverError::Protocol)
        } else {
            None
        };
        if let Some(error) = error {
            return Err(ProducerRejected { error, message });
        }
        s.commands.push_back(Command::Send(message));
        admission.queued = true;
        Ok(())
    }
    pub fn cancel_pairing(&self) -> Result<(), DriverError> {
        let mut s = self.shared.lock();
        if s.cancelled || s.observation.terminal.is_some() {
            return Err(DriverError::Cancelled);
        }
        if s.observation.command_entries >= self.shared.limits.commands {
            return Err(DriverError::Budget);
        }
        s.commands.push_back(Command::CancelPairing);
        s.observation.command_entries += 1;
        Ok(())
    }
}
impl Drop for SendspinHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}
/// One ordered player input, or the clock and participation observed after the queue drained.
pub enum PlayerPoll {
    Event(EventLease),
    Ready {
        mapping: Option<UsableMapping>,
        player: Option<PlayerObservation>,
    },
}
/// One renderer tick can consume at most the connection's admitted event count.
pub struct PlayerPeriod {
    shared: Arc<Shared>,
    remaining: usize,
}
impl PlayerPeriod {
    /// Busy leaves the next event queued. Only an empty queue grants a render snapshot.
    pub fn poll(&mut self) -> Result<PlayerPoll, DriverError> {
        let mut state = self.shared.try_lock()?;
        if let Some(error) = state.observation.terminal {
            return Err(error);
        }
        if self.shared.requested_close.load(Ordering::Acquire) != 0 {
            // The transport owns the final cause. Wait for it without rendering old audio.
            return Err(DriverError::Busy);
        }
        if state.events.is_empty() {
            return Ok(PlayerPoll::Ready {
                mapping: state
                    .observation
                    .clock
                    .and_then(|clock| clock.usable_mapping),
                player: state.observation.player,
            });
        }
        if self.remaining == 0 {
            return Err(DriverError::Busy);
        }
        self.remaining -= 1;
        let queued = state.events.pop_front().expect("checked nonempty");
        drop(state);
        Ok(PlayerPoll::Event(self.shared.lease(queued)))
    }
}
impl SendspinObserver {
    /// Configured aggregate transport payload ceiling, including producer, event and protocol storage.
    pub fn transport_payload_limit(&self) -> usize {
        self.shared.limits.total_payload_bytes
    }
    pub fn player_period(&self) -> PlayerPeriod {
        PlayerPeriod {
            shared: self.shared.clone(),
            remaining: self.shared.limits.events,
        }
    }
    pub fn observation(&self) -> Observation {
        self.shared.lock().observation.clone()
    }
    pub fn next_event(&self) -> Option<EventLease> {
        let queued = self.shared.lock().events.pop_front()?;
        Some(self.shared.lease(queued))
    }
    /// Fixed reserved cache storage, including all possible consumer-held metadata copies.
    pub fn player_metadata_capacity_bytes(&self) -> usize {
        let state = self.shared.lock();
        if state.observation.player.is_none() {
            return 0;
        }
        metadata_capacity_bytes(state.events.capacity(), self.shared.limits.events)
            .expect("bounded admitted event slots")
    }
}
fn check_player_state(
    state: &State,
    generation: u64,
    mapping: UsableMapping,
) -> Result<(), DriverError> {
    if let Some(reason) = state.observation.terminal {
        return Err(reason);
    }
    // Local cancellation revokes participation under the same lock.
    if state.cancelled {
        return Err(DriverError::Cancelled);
    }
    let observation = &state.observation;
    let player = observation.player.ok_or(DriverError::Admission)?;
    if !player.participating || player.activation_generation != generation {
        return Err(DriverError::Admission);
    }
    let clock = observation.clock.ok_or(DriverError::Clock)?;
    let current = clock.usable_mapping.ok_or(DriverError::Clock)?;
    if clock.snapshot.count < 1
        || current.binding() != mapping.binding()
        || current.mapping_revision() != mapping.mapping_revision()
    {
        return Err(DriverError::Clock);
    }
    Ok(())
}
fn session_error(e: SessionError) -> DriverError {
    match e {
        SessionError::Authentication => DriverError::Authentication,
        SessionError::Budget | SessionError::Counter => DriverError::Budget,
        SessionError::Deadline => DriverError::Deadline,
        SessionError::Storage => DriverError::Service,
        _ => DriverError::Protocol,
    }
}
fn websocket_error(e: Error) -> DriverError {
    match e {
        Error::Capacity(_) | Error::WriteBufferFull(_) => DriverError::Budget,
        // The socket failed or ended before any Close frame. The peer broke no rule.
        Error::Io(_)
        | Error::ConnectionClosed
        | Error::AlreadyClosed
        | Error::Protocol(ProtocolError::ResetWithoutClosingHandshake) => DriverError::Lost,
        _ => DriverError::Protocol,
    }
}
/// Keeps the HTTP status of a refused upgrade for the observation.
/// 401 and 403 refuse this client, which sends no HTTP credential that a later attempt could change.
/// Every other answer may come from a server that restarts.
fn upgrade_error(shared: &Shared, error: Error) -> DriverError {
    let Error::Http(response) = error else {
        return DriverError::Upgrade;
    };
    let status = response.status().as_u16();
    shared.lock().observation.upgrade_status = Some(status);
    if matches!(status, 401 | 403) {
        DriverError::UpgradeRefused
    } else {
        DriverError::Upgrade
    }
}
fn millis(start: Instant, deadline: Instant) -> u64 {
    u64::try_from(deadline.saturating_duration_since(start).as_millis()).unwrap_or(u64::MAX)
}
fn control(shared: &Shared, expires: Instant) -> Result<(), DriverError> {
    if shared.requested_close.load(Ordering::Acquire) != 0 {
        return Err(DriverError::Cancelled);
    }
    if Instant::now() >= expires {
        return Err(DriverError::Expired);
    }
    Ok(())
}
async fn controlled<F: Future>(
    future: F,
    deadline: Instant,
    expires: Instant,
    shared: &Shared,
) -> Result<F::Output, DriverError> {
    let mut future = std::pin::pin!(future);
    loop {
        control(shared, expires)?;
        if Instant::now() >= deadline {
            return Err(DriverError::Deadline);
        }
        let timer = tokio::time::sleep(Duration::from_millis(5));
        let mut timer = std::pin::pin!(timer);
        if let Some(result) = poll_fn(|cx| {
            if let Poll::Ready(v) = future.as_mut().poll(cx) {
                return Poll::Ready(Some(v));
            }
            if timer.as_mut().poll(cx).is_ready() {
                return Poll::Ready(None);
            }
            Poll::Pending
        })
        .await
        {
            return Ok(result);
        }
    }
}
fn websocket_config() -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .read_buffer_size(4096)
        .write_buffer_size(0)
        .max_write_buffer_size(131072)
        .max_message_size(Some(100000))
        .max_frame_size(Some(100000))
}
async fn flush_close_reply<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    deadline: Instant,
) -> Result<(), DriverError> {
    tokio::time::timeout_at(
        deadline.into(),
        poll_fn(|cx| Pin::new(&mut *socket).poll_flush(cx)),
    )
    .await
    .map_err(|_| DriverError::Deadline)?
    .map_err(websocket_error)
}
/// Sends `client/goodbye` before a local close: first what the session already owes the socket, then the goodbye.
/// Best effort. A session that cannot send, a socket that takes no bytes, and a spent deadline all end without it.
/// A write that did not finish stays in `pending`, and the caller reports it as uncertain.
async fn goodbye<S: AsyncRead + AsyncWrite + Unpin>(
    p: &mut Pump,
    socket: &mut WebSocketStream<S>,
    pending: &mut Option<(PendingWrite, Instant)>,
    farewell: Farewell,
    deadline: Instant,
) {
    let mut said = false;
    loop {
        let now = p.clock.domain.milliseconds();
        if pending.is_none() {
            match p.session.next_write(now) {
                Ok(Some(write)) => {
                    let write = PendingWrite {
                        write,
                        started: false,
                    };
                    *pending = Some((write, deadline));
                }
                Ok(None) if !said => {
                    said = true;
                    let message = ApplicationMessage::json(
                        "client/goodbye",
                        serde_json::json!({"reason":farewell.reason()}),
                    );
                    if p.session.send(message, now).is_err() {
                        return;
                    }
                    continue;
                }
                _ => return,
            }
        }
        let Some((write, _)) = pending.as_mut() else {
            return;
        };
        let flush = poll_fn(|cx| write.poll(socket, cx, false));
        if !matches!(
            tokio::time::timeout_at(deadline.into(), flush).await,
            Ok(Ok(()))
        ) {
            return;
        }
        let id = write.write.id;
        *pending = None;
        if p.session
            .complete_write(id, WriteResult::Complete, now)
            .is_err()
        {
            return;
        }
    }
}
struct Service<T, I> {
    id: I,
    future: Operation<T>,
    deadline: Instant,
}
struct Pump {
    display: display::Receiver,
    artwork_state_pending: bool,
    clock: ClockDriver,
    session: ClientSession,
    services: Box<dyn SendspinServices>,
    shared: Arc<Shared>,
    start: Instant,
    admission: Option<Service<Result<bool, DriverError>, AdmissionId>>,
    candidate: Option<Service<Result<Candidate, DriverError>, AttemptId>>,
    commit: Option<Service<Result<(), CommitOutcome>, AttemptId>>,
    profile: Profile,
    player_stream_format: Option<StreamFormat>,
    player_state: Option<StateUpdate>,
    /// Whether the player state that reached the socket offers the volume and mute commands.
    commands_offered: bool,
    /// Whether the latest proposed activation ran on a long-term pairing record.
    paired: bool,
    /// The server sent `server/unpair`. The connection ends once the goodbye left.
    unpaired: bool,
}
impl Pump {
    fn events(&mut self, events: Vec<SessionEvent>) -> Result<(), DriverError> {
        // Acknowledged storage takes ownership before ordinary event admission can fail.
        let mut ordinary = Vec::new();
        for event in events {
            match event {
                SessionEvent::CommitRecord(id, update) => {
                    if self.commit.is_some() {
                        return Err(DriverError::Service);
                    }
                    if update.replacement.capacity() != 5
                        || update.replacement.records().len() > 5
                        || update.replacement.superseded_ids().len() > 5
                    {
                        return Err(DriverError::Budget);
                    }
                    self.shared.lock().observation.pending_commit = true;
                    let future = self.services.commit(id, update);
                    self.commit = Some(Service {
                        id,
                        future,
                        deadline: Instant::now()
                            + Duration::from_millis(self.shared.limits.service_ms),
                    });
                }
                e => ordinary.push(e),
            }
        }
        let context = self.session.clock_context();
        let mut visible = Vec::new();
        for event in ordinary {
            if let SessionEvent::Message(message) = &event
                && self.clock.consume(context, message)?
            {
                continue;
            }
            visible.push(event);
        }
        self.sync_clock()?;
        for event in visible {
            match event {
                SessionEvent::Admission(proposal) => {
                    if !self
                        .profile
                        .permits(proposal.roles(), proposal.activities())
                    {
                        return Err(DriverError::Admission);
                    }
                    if self.admission.is_some() {
                        return Err(DriverError::Service);
                    }
                    self.paired = proposal.paired_identity().is_some();
                    let id = proposal.id();
                    let future = self.services.admission(proposal);
                    self.admission = Some(Service {
                        id,
                        future,
                        deadline: Instant::now()
                            + Duration::from_millis(self.shared.limits.service_ms),
                    });
                }
                SessionEvent::RequestCandidate(id) => {
                    if self.candidate.is_some() {
                        return Err(DriverError::Service);
                    }
                    let future = self.services.candidate(id);
                    self.candidate = Some(Service {
                        id,
                        future,
                        deadline: Instant::now()
                            + Duration::from_millis(self.shared.limits.service_ms),
                    });
                }
                SessionEvent::Closed => return Err(DriverError::Protocol),
                SessionEvent::Unsent(message) => {
                    // A controller command has no producer to return to. Count it instead.
                    if message.id == 0
                        && earph_sendspin::message::Envelope::parse(&message.body)
                            .is_ok_and(|envelope| envelope.kind == "client/command")
                    {
                        self.drop_controller();
                        continue;
                    }
                    if self.player_state.is_some_and(|update| {
                        message.id == 0 && update.message().body == message.body
                    }) {
                        self.player_state = None;
                    }
                    self.shared.publish(SessionEvent::Unsent(message))?;
                }
                SessionEvent::Activated(notice) => {
                    let mut state = self.shared.lock();
                    if state.cancelled || state.observation.terminal.is_some() {
                        return Err(DriverError::Cancelled);
                    }
                    let playback = notice.activities == ["playback"];
                    let participating =
                        playback && notice.roles.iter().any(|role| role == PLAYER_ROLE);
                    let mut player = state.observation.player;
                    if let Some(player) = &mut player {
                        player.activation_generation = player
                            .activation_generation
                            .checked_add(1)
                            .ok_or(DriverError::Budget)?;
                        player.participating = participating;
                        player.state_sent = false;
                        player.available = false;
                    }
                    // Only authenticated playback activations carry the controller's offered commands.
                    let controller =
                        playback && notice.roles.iter().any(|role| role == controller::ROLE);
                    let metadata = playback
                        && self.paired
                        && notice
                            .roles
                            .iter()
                            .any(|role| role == earph_sendspin::metadata::ROLE);
                    let artwork = playback
                        && self.paired
                        && notice
                            .roles
                            .iter()
                            .any(|role| role == earph_sendspin::player::ARTWORK_ROLE);
                    self.display.activate(metadata, artwork);
                    self.artwork_state_pending = artwork && !participating;
                    state.observation.artwork_active = artwork;
                    let now = self.clock.domain.sample()?;
                    let server_now = state
                        .observation
                        .clock
                        .and_then(|c| c.snapshot.estimate)
                        .and_then(|e| e.server_time_at(now.microseconds()).ok());
                    state.observation.display = self.display.advance(server_now);
                    self.shared.enqueue(
                        &mut state,
                        QueuedEvent {
                            event: SessionEvent::Activated(notice),
                            player,
                            player_metadata: None,
                        },
                    )?;
                    state.observation.player = player;
                    if controller {
                        state.observation.controller.get_or_insert_default();
                    } else {
                        state.set_controller(None);
                    }
                    if player.is_some() && !participating {
                        self.player_stream_format = None;
                    }
                    self.commands_offered = false;
                }
                SessionEvent::Message(message) => {
                    let mut metadata = None;
                    // A session without a pairing record ignores the unpair, as the specification says.
                    if matches!(self.profile, Profile::Player(..))
                        && self.paired
                        && unpairs(&message)
                    {
                        self.unpair();
                        continue;
                    }
                    let display_message = if matches!(self.profile, Profile::Player(..))
                        && matches!(message.id, 0 | 8..=11)
                    {
                        let now = self
                            .shared
                            .lock()
                            .observation
                            .clock
                            .and_then(|clock| clock.snapshot.estimate)
                            .and_then(|estimate| {
                                estimate.server_time_at(message.arrival.microseconds()).ok()
                            });
                        self.display.receive(&message, now)?
                    } else {
                        false
                    };
                    // Network keeps the controller state. The Host reads it from the observation.
                    if self.shared.lock().observation.controller.is_some()
                        && let Some(state) = ControllerState::decode(&message)
                    {
                        // The role is optional, so an unreadable state never ends the connection.
                        // It leaves the empty offer, and the count shows it.
                        let mut shared = self.shared.lock();
                        if state.is_err() {
                            shared.observation.controller_malformed =
                                shared.observation.controller_malformed.saturating_add(1);
                        }
                        shared.set_controller(Some(state.unwrap_or_default()));
                        continue;
                    }
                    if display_message {
                        continue;
                    }
                    if let Profile::Player(support, _) = self.profile {
                        let player = self.shared.lock().observation.player.unwrap();
                        if message.id == 4 && !player.participating {
                            continue;
                        }
                        if let Some(event) = PlayerEvent::decode_for_stream(
                            &message,
                            player.participating,
                            self.player_stream_format.unwrap_or(StreamFormat::PCM),
                        )
                        .map_err(|_| DriverError::Protocol)?
                        {
                            metadata = Some(PlayerMetadata::from(event));
                            match event {
                                PlayerEvent::Start { format, .. } => {
                                    if !support.supports(format) {
                                        return Err(DriverError::Protocol);
                                    }
                                    self.player_stream_format = Some(format);
                                }
                                PlayerEvent::End { .. } => self.player_stream_format = None,
                                PlayerEvent::Audio { .. } => {
                                    if self.player_stream_format.is_none() {
                                        return Err(DriverError::Protocol);
                                    }
                                    if player.state_sent && player.available {
                                        self.player_mapping()?;
                                    }
                                }
                                PlayerEvent::Clear { .. } => {}
                            }
                        } else if player.participating && self.commands_offered {
                            // The server may send only what the state that it received offers.
                            // Before that state left, a command stays unvalidated and untyped.
                            metadata = PlayerCommand::decode(&message)
                                .map_err(|_| DriverError::Protocol)?
                                .map(PlayerMetadata::Command);
                        }
                    }
                    self.shared
                        .publish_player(SessionEvent::Message(message), metadata)?;
                }
                event => self.shared.publish(event)?,
            }
        }
        Ok(())
    }
    fn drop_controller(&self) {
        let dropped = &mut self.shared.lock().observation.controller_dropped;
        *dropped = dropped.saturating_add(1);
    }
    /// Sends one admitted controller command. Returns it while the session still writes an earlier message.
    /// The specification allows a command only from the latest state, so a withdrawn command is dropped.
    fn send_controller(&mut self, command: ControllerCommand) -> Option<ControllerCommand> {
        let offered = self.shared.lock().observation.controller;
        let sent = offered.is_some_and(|state| state.offers(command))
            && match self
                .session
                .send(command.message(), self.clock.domain.milliseconds())
            {
                Ok(()) => true,
                Err(rejected) if rejected.error == SessionError::Busy => return Some(command),
                Err(_) => false,
            };
        if !sent {
            self.drop_controller();
        }
        None
    }
    /// Keep the command revocable until the socket and the session can start its first record.
    fn poll_controller_write<S: AsyncRead + AsyncWrite + Unpin>(
        &mut self,
        socket: &mut WebSocketStream<S>,
        cx: &mut Context<'_>,
    ) -> Poll<Result<Option<PendingWrite>, DriverError>> {
        if !self.session.probe_write_ready()
            || !matches!(
                self.shared.lock().commands.front(),
                Some(Command::Controller(_))
            )
        {
            return Poll::Ready(Ok(None));
        }
        std::task::ready!(Pin::new(&mut *socket).poll_ready(cx)).map_err(websocket_error)?;
        let shared = self.shared.clone();
        let Some((Command::Controller(command), mut credit)) =
            shared.pop_command_if(|c| matches!(c, Command::Controller(_)))
        else {
            return Poll::Ready(Ok(None));
        };
        if let Some(waiting) = self.send_controller(command) {
            shared
                .lock()
                .commands
                .push_front(Command::Controller(waiting));
            credit.queued = true;
            return Poll::Ready(Ok(None));
        }
        let Some(write) = self
            .session
            .next_write(self.clock.domain.milliseconds())
            .map_err(session_error)?
        else {
            return Poll::Ready(Ok(None));
        };
        Poll::Ready(
            PendingWrite::begin_ready(socket, &mut self.session, &self.clock, write).map(Some),
        )
    }
    fn end_reason(&self, terminal: DriverError) -> DriverError {
        // The peer's authenticated unpair also wins when a local cancel interrupts its goodbye.
        if self.unpaired && terminal != DriverError::Expired {
            DriverError::Unpaired
        } else {
            terminal
        }
    }
    /// Records that the server dropped this player's pairing, and queues the goodbye that it expects.
    /// The goodbye is best effort: a session that cannot send now ends without it.
    fn unpair(&mut self) {
        self.unpaired = true;
        let goodbye =
            ApplicationMessage::json("client/goodbye", serde_json::json!({"reason":"unpaired"}));
        let _ = self.session.send(goodbye, self.clock.domain.milliseconds());
    }
    fn sync_clock(&mut self) -> Result<(), DriverError> {
        let now = self.clock.domain.sample()?;
        let observation = self.clock.advance(self.session.clock_context(), now)?;
        if matches!(
            self.session.phase(),
            SessionPhase::Quiet | SessionPhase::AwaitNewActivation
        ) {
            self.display.activate(false, false);
            self.artwork_state_pending = false;
            self.shared.lock().observation.artwork_active = false;
        }
        if self.artwork_state_pending && self.session.probe_write_ready() {
            let config =
                serde_json::json!({"available":false,"artwork":super::artwork::channel_state()});
            self.session
                .send(
                    ApplicationMessage::json("client/state", config),
                    self.clock.domain.milliseconds(),
                )
                .map_err(|rejected| session_error(rejected.error))?;
            self.artwork_state_pending = false;
        }
        let server_now = observation
            .and_then(|c| c.snapshot.estimate)
            .and_then(|e| e.server_time_at(now.microseconds()).ok());
        let display = self.display.tick(server_now);
        {
            let mut state = self.shared.lock();
            state.observation.clock = observation;
            if !state.cancelled && state.observation.terminal.is_none() {
                state.observation.display = display;
            }
        }
        let player = self.shared.lock().observation.player;
        if let Some(player) = player {
            if !self.services.playback_authorized() {
                return Err(DriverError::Admission);
            }
            if player.state_sent || self.player_state.is_some() {
                self.player_mapping()?;
            }
        }
        Ok(())
    }
    fn player_mapping(&self) -> Result<UsableMapping, DriverError> {
        if !self.services.playback_authorized() {
            return Err(DriverError::Admission);
        }
        let o = self.shared.lock().observation.clone();
        let mapping = o
            .clock
            .and_then(|c| c.usable_mapping)
            .ok_or(DriverError::Clock)?;
        let now = self.clock.domain.sample()?.microseconds();
        mapping
            .map_client_time(now, now, mapping.binding())
            .map_err(|_| DriverError::Clock)?;
        Ok(mapping)
    }
    /// A queued availability message has no timestamp. A newer estimate for the
    /// same connection can carry it while the original estimate is still usable.
    fn declaration_mapping(&self, submitted: UsableMapping) -> Result<UsableMapping, DriverError> {
        let current = self.player_mapping()?;
        if submitted.mapping_revision() > current.mapping_revision() {
            return Err(DriverError::Clock);
        }
        let now = self.clock.domain.sample()?.microseconds();
        submitted
            .map_client_time(now, now, current.binding())
            .map_err(|_| DriverError::Clock)?;
        Ok(current)
    }
    fn send_player_state(&mut self, update: StateUpdate) -> Result<(), DriverError> {
        let current = self.declaration_mapping(update.mapping)?;
        check_player_state(&self.shared.lock(), update.generation, current)?;
        // An earlier state still waits for its flush. The producer declares again after it.
        if self.player_state.is_some() || !self.session.probe_write_ready() {
            return self.shared.publish(SessionEvent::Unsent(update.message()));
        }
        match self
            .session
            .send(update.message(), self.clock.domain.milliseconds())
        {
            Ok(()) => {
                self.player_state = Some(update);
                Ok(())
            }
            Err(rejected) => self.shared.publish(SessionEvent::Unsent(rejected.message)),
        }
    }
    fn check_pending_player_state(&self) -> Result<(), DriverError> {
        if let Some(update) = self.player_state {
            let current = self.declaration_mapping(update.mapping)?;
            check_player_state(&self.shared.lock(), update.generation, current)?;
        }
        Ok(())
    }
    fn player_state_written(&mut self) -> Result<(), DriverError> {
        if !self.session.application_pending()
            && let Some(update) = self.player_state.take()
        {
            let current = self.declaration_mapping(update.mapping)?;
            let mut s = self.shared.lock();
            check_player_state(&s, update.generation, current)?;
            let player = s
                .observation
                .player
                .as_mut()
                .ok_or(DriverError::Admission)?;
            player.state_sent = true;
            player.available = update.available;
            self.commands_offered = update.state.offers_commands();
        }
        Ok(())
    }
    fn update(&self, pending: bool, transport_deadline: Option<Instant>) {
        let mut s = self.shared.lock();
        let o = &mut s.observation;
        o.phase = self.session.phase();
        o.handshake_generation = self.session.handshake_generation();
        o.pending_write = pending;
        o.pending_admission = self.admission.is_some();
        o.pending_candidate = self.candidate.is_some();
        o.pending_commit = self.commit.is_some();
        o.transport_deadline_ms = transport_deadline.map(|d| millis(self.start, d));
        o.service_deadline_ms = self
            .admission
            .as_ref()
            .map(|s| s.deadline)
            .into_iter()
            .chain(self.candidate.as_ref().map(|s| s.deadline))
            .chain(self.commit.as_ref().map(|s| s.deadline))
            .min()
            .map(|d| millis(self.start, d));
    }
}
enum Step {
    Tick,
    /// No frame arrived within the reply allowance of a Ping.
    Silent,
    Read(
        Option<Result<Message, Error>>,
        Result<ReceiveStamp, DriverError>,
    ),
    Started(Result<PendingWrite, DriverError>),
    Written(Result<(), Error>),
    Admission(AdmissionId, Result<bool, DriverError>),
    Candidate(AttemptId, Result<Candidate, DriverError>),
    Commit(AttemptId, Result<(), CommitOutcome>),
}
async fn run(
    permit: SendspinConnectPermit,
    session: ClientSession,
    clock: ClockDriver,
    services: Box<dyn SendspinServices>,
    shared: Arc<Shared>,
    profile: Profile,
) -> Result<(), DriverError> {
    let start = Instant::now();
    let l = shared.limits;
    let connect_deadline = start + Duration::from_millis(l.connect_ms);
    let mut stream = None;
    shared.lock().observation.transport_deadline_ms = Some(millis(start, connect_deadline));
    for address in &permit.pins {
        control(&shared, permit.expires)?;
        let result = controlled(
            TcpStream::connect(SocketAddr::new(*address, permit.port)),
            connect_deadline,
            permit.expires,
            &shared,
        )
        .await?;
        if let Ok(s) = result {
            stream = Some(s);
            break;
        }
    }
    let stream = stream.ok_or(DriverError::Connect)?;
    let upgrade_deadline = Instant::now() + Duration::from_millis(l.upgrade_ms);
    shared.lock().observation.transport_deadline_ms = Some(millis(start, upgrade_deadline));
    let (socket, _) = controlled(
        tokio_tungstenite::client_async_with_config(
            permit.endpoint.as_str(),
            stream,
            Some(websocket_config()),
        ),
        upgrade_deadline,
        permit.expires,
        &shared,
    )
    .await?
    .map_err(|error| upgrade_error(&shared, error))?;
    control(&shared, permit.expires)?;
    let mut socket = socket;
    shared.lock().observation.retirement = RetirementState::Connected;
    let mut p = Pump {
        display: Default::default(),
        artwork_state_pending: false,
        clock,
        session,
        services,
        shared: shared.clone(),
        start,
        admission: None,
        candidate: None,
        commit: None,
        profile,
        player_stream_format: None,
        player_state: None,
        commands_offered: false,
        paired: false,
        unpaired: false,
    };
    let mut pending: Option<(PendingWrite, Instant)> = None;
    let mut ping_due = Instant::now() + Duration::from_millis(l.ping_ms);
    let mut pong_due = None;
    // True once the runtime parked while the reply allowance of the pending Ping was spent.
    let mut reply_overdue = false;
    let mut control_flush = false;
    let mut terminal = loop {
        if let Err(e) = control(&shared, permit.expires) {
            break e;
        }
        // The goodbye left, or the session never took it. The write deadline bounds this wait.
        if p.unpaired && pending.is_none() && !p.session.application_pending() {
            break DriverError::Unpaired;
        }
        let now = Instant::now();
        if pending.as_ref().is_some_and(|(_, d)| now >= *d)
            || p.admission.as_ref().is_some_and(|s| now >= s.deadline)
            || p.candidate.as_ref().is_some_and(|s| now >= s.deadline)
            || p.commit.as_ref().is_some_and(|s| now >= s.deadline)
        {
            break DriverError::Deadline;
        }
        if let Err(error) = p
            .session
            .tick(p.clock.domain.milliseconds())
            .map_err(session_error)
            .and_then(|events| p.events(events))
        {
            break error;
        }
        if pending.is_none() {
            match p.session.next_write(p.clock.domain.milliseconds()) {
                Ok(Some(write)) => {
                    pending = Some((
                        PendingWrite {
                            write,
                            started: false,
                        },
                        Instant::now() + Duration::from_millis(l.write_ms),
                    ))
                }
                Ok(None) => {}
                Err(e) => break session_error(e),
            }
        }
        let transport_deadline = pending
            .as_ref()
            .map(|(_, d)| *d)
            .into_iter()
            .chain(pong_due)
            .chain(Some(permit.expires))
            .min();
        p.update(pending.is_some(), transport_deadline);
        if let Some((c, credit)) = shared.pop_command_if(|c| !matches!(c, Command::Controller(_))) {
            // Session validation shares the same input and parse-copy allowance as pending enqueues.
            let result = match c {
                Command::Send(m) => match p.session.send(m, p.clock.domain.milliseconds()) {
                    Ok(()) => Ok(()),
                    Err(e) => shared.publish(SessionEvent::Unsent(e.message)),
                },
                Command::CancelPairing => p
                    .session
                    .cancel_pairing(p.clock.domain.milliseconds())
                    .map_err(session_error)
                    .and_then(|e| p.events(e)),
                Command::PlayerState(update) => p.send_player_state(update),
                Command::Controller(_) => unreachable!("controller waits for socket readiness"),
            };
            drop(credit);
            if let Err(e) = result {
                break e;
            }
        }
        if let Err(error) = p.sync_clock() {
            break error;
        }
        if let Err(error) = p.check_pending_player_state() {
            break error;
        }
        let timer = tokio::time::sleep(Duration::from_millis(5));
        let mut timer = std::pin::pin!(timer);
        let step = poll_fn(|cx| {
            if let Some(s) = &mut p.commit
                && let Poll::Ready(v) = s.future.as_mut().poll(cx)
            {
                return Poll::Ready(Step::Commit(s.id, v));
            }
            if let Some(s) = &mut p.admission
                && let Poll::Ready(v) = s.future.as_mut().poll(cx)
            {
                return Poll::Ready(Step::Admission(s.id, v));
            }
            if let Some(s) = &mut p.candidate
                && let Poll::Ready(v) = s.future.as_mut().poll(cx)
            {
                return Poll::Ready(Step::Candidate(s.id, v));
            }
            // Observe closure before accepting this adapter's ConnectionClosed-to-Ok flush mapping.
            if let Poll::Ready(v) = Pin::new(&mut socket).poll_next(cx) {
                return Poll::Ready(Step::Read(v, p.clock.domain.sample()));
            }
            // The reply allowance is judged only here, after the socket had nothing to read,
            // and only once the runtime parked with the allowance spent.
            // A thread that stalled past the allowance thus reads a waiting answer first.
            let overdue = pong_due.is_some_and(|due| Instant::now() >= due);
            if overdue && reply_overdue {
                return Poll::Ready(Step::Silent);
            }
            if let Some((w, _)) = &mut pending {
                if let Poll::Ready(v) = w.poll(&mut socket, cx, false) {
                    return Poll::Ready(Step::Written(v));
                }
            } else {
                match poll_clock_write(&mut socket, cx, &mut p.session, &mut p.clock) {
                    Poll::Ready(Ok(Some(write))) => {
                        return Poll::Ready(Step::Started(Ok(write)));
                    }
                    Poll::Ready(Err(error)) => return Poll::Ready(Step::Started(Err(error))),
                    _ => {}
                }
                match p.poll_controller_write(&mut socket, cx) {
                    Poll::Ready(Ok(Some(write))) => return Poll::Ready(Step::Started(Ok(write))),
                    Poll::Ready(Err(error)) => return Poll::Ready(Step::Started(Err(error))),
                    _ => {}
                }
                if !control_flush && pong_due.is_none() && Instant::now() >= ping_due {
                    match Pin::new(&mut socket).poll_ready(cx) {
                        Poll::Ready(Ok(())) => {
                            if let Err(e) = Pin::new(&mut socket)
                                .start_send(Message::Ping(b"earph".to_vec().into()))
                            {
                                return Poll::Ready(Step::Written(Err(e)));
                            }
                            control_flush = true;
                            pong_due = Some(Instant::now() + Duration::from_millis(l.pong_ms));
                            ping_due = Instant::now() + Duration::from_millis(l.ping_ms);
                        }
                        Poll::Ready(Err(e)) => return Poll::Ready(Step::Written(Err(e))),
                        Poll::Pending => {}
                    }
                }
                if control_flush && let Poll::Ready(v) = Pin::new(&mut socket).poll_flush(cx) {
                    control_flush = false;
                    if let Err(e) = v {
                        return Poll::Ready(Step::Written(Err(e)));
                    }
                }
            }
            if timer.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Step::Tick);
            }
            // The runtime parks now. Its reactor learns of bytes that arrived during a stall,
            // and the socket shows them on the next poll.
            reply_overdue = overdue;
            Poll::Pending
        })
        .await;
        let result = match step {
            Step::Tick => Ok(()),
            Step::Silent => Err(DriverError::Deadline),
            Step::Started(result) => match result {
                Ok(write) => {
                    pending = Some((write, Instant::now() + Duration::from_millis(l.write_ms)));
                    Ok(())
                }
                Err(error) => Err(error),
            },
            Step::Written(result) => match result {
                Ok(()) => {
                    if let Some((w, _)) = pending.take() {
                        let next_count =
                            { shared.lock().observation.writes_completed.checked_add(1) };
                        if let Some(count) = next_count {
                            let events = p
                                .session
                                .complete_write(
                                    w.write.id,
                                    WriteResult::Complete,
                                    p.clock.domain.milliseconds(),
                                )
                                .map_err(session_error);
                            shared.lock().observation.writes_completed = count;
                            events
                                .and_then(|e| p.events(e))
                                .and_then(|()| p.player_state_written())
                        } else {
                            let _ = p.session.complete_write(
                                w.write.id,
                                WriteResult::Uncertain,
                                p.clock.domain.milliseconds(),
                            );
                            Err(DriverError::Budget)
                        }
                    } else {
                        Ok(())
                    }
                }
                Err(e) => Err(websocket_error(e)),
            },
            Step::Read(Some(Ok(message)), arrival) => arrival.and_then(|stamp| {
                // Every frame proves that the peer lives, so it answers a pending Ping as a Pong does.
                // A peer that streams or answers clock probes is never lost for a late Pong.
                pong_due = None;
                let recorded = if matches!(&message, Message::Text(_) | Message::Binary(_)) {
                    shared.arrival(stamp)
                } else {
                    Ok(())
                };
                recorded.and_then(|_| match message {
                    Message::Text(text) => p
                        .session
                        .receive(TransportKind::Text, text.as_bytes(), stamp)
                        .map_err(session_error)
                        .and_then(|e| p.events(e)),
                    Message::Binary(bytes) => {
                        if bytes.len() > 65535 {
                            Err(DriverError::Budget)
                        } else {
                            p.session
                                .receive(TransportKind::Binary, &bytes, stamp)
                                .map_err(session_error)
                                .and_then(|e| p.events(e))
                        }
                    }
                    Message::Ping(_) => {
                        control_flush = true;
                        Ok(())
                    }
                    Message::Pong(_) => Ok(()),
                    Message::Close(frame) => {
                        shared.lock().observation.close_code =
                            frame.map(|frame| u16::from(frame.code));
                        Err(DriverError::PeerClosed)
                    }
                    Message::Frame(_) => Err(DriverError::Protocol),
                })
            }),
            Step::Read(Some(Err(e)), _) => Err(websocket_error(e)),
            // The stream ended before any Close frame.
            Step::Read(None, _) => Err(DriverError::Lost),
            Step::Admission(id, result) => {
                p.admission = None;
                result
                    .and_then(|accepted| {
                        p.session
                            .admit(id, accepted, p.clock.domain.milliseconds())
                            .map_err(session_error)
                    })
                    .and_then(|e| p.events(e))
            }
            Step::Candidate(id, result) => {
                p.candidate = None;
                result
                    .and_then(|candidate| {
                        p.session
                            .candidate(id, candidate, p.clock.domain.milliseconds())
                            .map_err(session_error)
                    })
                    .and_then(|e| p.events(e))
            }
            Step::Commit(id, result) => {
                p.commit = None;
                let events = match result {
                    Ok(()) => p
                        .session
                        .commit_succeeded(id, p.clock.domain.milliseconds()),
                    Err(outcome) => {
                        if outcome == CommitOutcome::Uncertain {
                            shared.lock().observation.recovery_required = true;
                        }
                        p.session
                            .commit_failed(id, outcome, p.clock.domain.milliseconds())
                    }
                };
                events.map_err(session_error).and_then(|e| p.events(e))
            }
        };
        if let Err(e) = result {
            break e;
        }
    };
    terminal = p.end_reason(terminal);
    if terminal == DriverError::PeerClosed {
        shared.cancel();
    } else {
        shared.terminal(terminal);
    }
    let farewell = shared.lock().farewell;
    // The Host revokes its admission as it leaves, and the loop can meet that revocation before the cancel.
    if matches!(terminal, DriverError::Cancelled | DriverError::Admission)
        && let Some(farewell) = farewell
    {
        let deadline = Instant::now() + Duration::from_millis(GOODBYE_MS);
        shared.lock().observation.transport_deadline_ms = Some(millis(start, deadline));
        goodbye(&mut p, &mut socket, &mut pending, farewell, deadline).await;
    }
    let uncertain = pending.is_some();
    if let Some((w, _)) = pending.take() {
        let _ = p.session.complete_write(
            w.write.id,
            WriteResult::Uncertain,
            p.clock.domain.milliseconds(),
        );
    }
    if let Ok(now) = p.clock.domain.sample()
        && let Ok(observation) = p.clock.retire(now)
    {
        shared.lock().observation.clock = observation;
    }
    p.session.close();
    p.admission = None;
    p.candidate = None;
    shared.lock().observation.retirement = if p.commit.is_some() {
        RetirementState::AwaitCommit
    } else {
        RetirementState::Closing
    };
    p.update(false, None);
    if terminal == DriverError::PeerClosed {
        let deadline = Instant::now() + Duration::from_millis(l.close_ms);
        shared.lock().observation.transport_deadline_ms = Some(millis(start, deadline));
        // This only drains existing frames and the queued Close. It creates no session receipt.
        if let Err(error) = flush_close_reply(&mut socket, deadline).await {
            terminal = error;
        }
        shared.terminal(terminal);
    } else if !uncertain
        && matches!(
            terminal,
            DriverError::Cancelled | DriverError::Expired | DriverError::Unpaired
        )
    {
        let deadline = Instant::now() + Duration::from_millis(l.close_ms);
        shared.lock().observation.transport_deadline_ms = Some(millis(start, deadline));
        let _ = tokio::time::timeout_at(deadline.into(), socket.close(None)).await;
    }
    // Drop the sole socket before waiting for acknowledged durable work. No reconnect or retransmit exists.
    drop(socket);
    if let Some(mut commit) = p.commit.take() {
        // The service deadline closes transport, but cannot cancel or retry an acknowledged storage operation.
        let result = commit.future.as_mut().await;
        let callback = match result {
            Ok(()) => p
                .session
                .commit_succeeded(commit.id, p.clock.domain.milliseconds()),
            Err(outcome) => {
                if outcome == CommitOutcome::Uncertain {
                    shared.lock().observation.recovery_required = true;
                }
                p.session
                    .commit_failed(commit.id, outcome, p.clock.domain.milliseconds())
            }
        };
        let _ = callback;
    }
    p.update(false, None);
    Ok(())
}

#[cfg(test)]
mod resource_tests {
    use super::*;
    pub(super) fn shared() -> Arc<Shared> {
        shared_with_limits(DriverLimits {
            events: 1,
            event_bytes: 4,
            ..DriverLimits::default()
        })
    }
    pub(super) fn shared_with_limits(limits: DriverLimits) -> Arc<Shared> {
        let (return_event, returned_events) = mpsc::sync_channel(limits.events);
        Arc::new(Shared {
            requested_close: AtomicU8::new(0),
            return_event,
            domain: super::super::MonotonicDomain::new(1).unwrap(),
            limits,
            state: Mutex::new(State {
                commands: VecDeque::new(),
                events: VecDeque::new(),
                returned_events,
                cancelled: false,
                farewell: None,
                observation: Observation {
                    connection_generation: 1,
                    phase: SessionPhase::Active,
                    handshake_generation: 1,
                    session_deadline_ms: None,
                    transport_deadline_ms: None,
                    service_deadline_ms: None,
                    retirement: RetirementState::Connected,
                    terminal: None,
                    close_code: None,
                    upgrade_status: None,
                    joined: false,
                    command_entries: 0,
                    producer_bytes: 0,
                    producer_high_water: 0,
                    event_entries: 0,
                    event_bytes: 0,
                    event_high_water: 0,
                    pending_write: false,
                    pending_admission: false,
                    pending_candidate: false,
                    pending_commit: false,
                    writes_completed: 0,
                    recovery_required: false,
                    received_messages: 0,
                    last_arrival: None,
                    clock: None,
                    player: None,
                    controller: None,
                    display: Display::default(),
                    artwork_active: false,
                    controller_dropped: 0,
                    controller_malformed: 0,
                },
            }),
        })
    }
    fn event() -> SessionEvent {
        SessionEvent::Unsent(ApplicationMessage {
            id: 0,
            body: vec![42; 4],
        })
    }
    #[test]
    fn producer_admission_rejects_small_oversized_malformed_and_blocked_input_first() {
        let mut owned = shared();
        Arc::get_mut(&mut owned).unwrap().limits.producer_bytes = 32;
        let handle = SendspinHandle { shared: owned };
        for body in [
            br#"{"type":"client/goodbye","payload":{"client_transmitted":1}}"#.to_vec(),
            vec![b'{'; 64],
        ] {
            let original = body.clone();
            let rejected = handle
                .try_send(ApplicationMessage { id: 0, body })
                .unwrap_err();
            assert_eq!(rejected.error, DriverError::Budget);
            assert_eq!(rejected.message.body, original);
        }
        let mut owned = shared();
        Arc::get_mut(&mut owned).unwrap().limits.commands = 1;
        let handle = SendspinHandle { shared: owned };
        handle
            .try_send(ApplicationMessage::json(
                "client/goodbye",
                serde_json::json!({"client_transmitted":1}),
            ))
            .unwrap();
        let rejected = handle
            .try_send(ApplicationMessage {
                id: 0,
                body: vec![b'{'],
            })
            .unwrap_err();
        assert_eq!(rejected.error, DriverError::Budget);
        assert_eq!(rejected.message.body, b"{");
        handle.cancel();
        let rejected = handle
            .try_send(ApplicationMessage {
                id: 0,
                body: vec![b'{'],
            })
            .unwrap_err();
        assert_eq!(rejected.error, DriverError::Cancelled);
        assert_eq!(rejected.message.body, b"{");
    }
    #[test]
    fn malformed_admitted_input_returns_its_credit_before_the_next_producer() {
        let handle = SendspinHandle { shared: shared() };
        assert_eq!(
            handle
                .try_send(ApplicationMessage {
                    id: 0,
                    body: vec![b'{']
                })
                .unwrap_err()
                .error,
            DriverError::Protocol
        );
        assert_eq!(handle.observer().observation().producer_bytes, 0);
        assert_eq!(handle.observer().observation().command_entries, 0);
        handle
            .try_send(ApplicationMessage::json(
                "client/goodbye",
                serde_json::json!({"client_transmitted":1}),
            ))
            .unwrap();
        assert_eq!(handle.observer().observation().command_entries, 1);
    }
    #[test]
    fn pending_producer_credit_survives_queue_cleanup_and_allows_cancellation() {
        let handle = SendspinHandle { shared: shared() };
        let admission = handle.shared.admit_producer(8).unwrap();
        handle
            .try_send(ApplicationMessage::json(
                "client/goodbye",
                serde_json::json!({"client_transmitted":1}),
            ))
            .unwrap();
        handle.shared.lock().discard_commands();
        assert_eq!(handle.observer().observation().producer_bytes, 8);
        assert_eq!(handle.observer().observation().command_entries, 1);
        handle.cancel();
        drop(admission);
        assert_eq!(handle.observer().observation().producer_bytes, 0);
        assert_eq!(handle.observer().observation().command_entries, 0);
    }
    #[test]
    fn concurrent_small_producers_share_entry_and_byte_admission() {
        let mut owned = shared();
        let limits = &mut Arc::get_mut(&mut owned).unwrap().limits;
        limits.commands = 2;
        limits.producer_bytes = 128;
        let handle = SendspinHandle { shared: owned };
        let admitted = std::thread::scope(|scope| {
            let jobs = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        handle
                            .try_send(ApplicationMessage {
                                id: 0,
                                body:
                                    br#"{"type":"client/goodbye","payload":{"client_transmitted":1}}"#
                                        .to_vec(),
                            })
                            .is_ok()
                    })
                })
                .collect::<Vec<_>>();
            jobs.into_iter()
                .map(|job| usize::from(job.join().unwrap()))
                .sum::<usize>()
        });
        assert_eq!(admitted, 2);
        assert_eq!(handle.observer().observation().command_entries, 2);
        assert!(handle.observer().observation().producer_bytes <= 128);
        handle.shared.lock().discard_commands();
        assert_eq!(handle.observer().observation().producer_bytes, 0);
    }
    #[test]
    fn dequeued_input_keeps_its_validation_credit_until_transfer() {
        let mut owned = shared();
        Arc::get_mut(&mut owned).unwrap().limits.producer_bytes = 64;
        let handle = SendspinHandle { shared: owned };
        handle
            .try_send(ApplicationMessage {
                id: 0,
                body: br#"{"type":"client/goodbye","payload":{"client_transmitted":1}}"#.to_vec(),
            })
            .unwrap();
        let (command, credit) = handle.shared.pop_command_if(|_| true).unwrap();
        assert_eq!(handle.observer().observation().command_entries, 1);
        assert_eq!(
            handle
                .try_send(ApplicationMessage {
                    id: 0,
                    body: vec![b'{'; 16]
                })
                .unwrap_err()
                .error,
            DriverError::Budget
        );
        drop(command);
        drop(credit);
        assert_eq!(handle.observer().observation().producer_bytes, 0);
        assert_eq!(handle.observer().observation().command_entries, 0);
    }
    #[test]
    fn caller_stamped_time_returns_without_queue_admission() {
        let handle = SendspinHandle { shared: shared() };
        let message =
            ApplicationMessage::json("client/time", serde_json::json!({"client_transmitted":123}));
        let expected = message.body.clone();
        let rejected = handle.try_send(message).unwrap_err();
        assert_eq!(rejected.error, DriverError::Protocol);
        assert_eq!(rejected.message.body, expected);
        assert_eq!(handle.observer().observation().command_entries, 0);
    }
    #[test]
    fn unsupported_core_messages_return_without_queue_admission() {
        let handle = SendspinHandle { shared: shared() };
        for kind in ["client/ping", "client/state", "client/command"] {
            let rejected = handle
                .try_send(ApplicationMessage::json(kind, serde_json::json!({})))
                .unwrap_err();
            assert_eq!(rejected.error, DriverError::Protocol);
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&rejected.message.body).unwrap()["type"],
                kind
            );
            assert_eq!(handle.observer().observation().command_entries, 0);
        }
    }
    #[test]
    fn player_queue_admission_charges_each_reserved_slot() {
        let limits = State::player_limits(DriverLimits::default());
        let session = crate::sendspin::roleless_session_limits();
        let (mut low, mut high) = (1, limits.total_payload_bytes);
        while low < high {
            let middle = low + (high - low) / 2;
            if (DriverLimits {
                total_payload_bytes: middle,
                ..limits
            })
            .validate(session)
            .is_ok()
            {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        let (commands, events) = State::player_queues(limits, session).unwrap();
        let required = low
            + commands.capacity() * size_of::<Command>()
            + events.capacity() * size_of::<QueuedEvent>()
            + limits.events * size_of::<Option<PlayerMetadata>>()
            + State::DISPLAY_BYTES;
        for (allowance, admitted) in [(required - 1, false), (required, true)] {
            let limits = DriverLimits {
                total_payload_bytes: allowance,
                ..limits
            };
            assert_eq!(
                State::player_queues(limits, session).is_ok(),
                admitted,
                "allowance {allowance}"
            );
        }
    }

    #[test]
    fn consumer_lease_retains_aggregate_byte_and_entry_credit() {
        let shared = shared();
        let observer = SendspinObserver {
            shared: shared.clone(),
        };
        shared.publish(event()).unwrap();
        let lease = observer.next_event().unwrap();
        assert_eq!(observer.observation().event_entries, 1);
        assert_eq!(observer.observation().event_bytes, 4);
        assert_eq!(shared.publish(event()), Err(DriverError::Budget));
        assert!(format!("{lease:?}").contains("REDACTED"));
        drop(lease);
        assert_eq!(observer.observation().event_bytes, 0);
        shared.publish(event()).unwrap();
        drop(observer.next_event().unwrap());
        assert_eq!(observer.observation().event_entries, 0);
        assert_eq!(observer.observation().event_high_water, 4);
    }
    #[test]
    fn player_poll_needs_no_heap_for_a_ready_event_or_a_held_producer() {
        let shared = shared();
        let observer = SendspinObserver {
            shared: shared.clone(),
        };
        shared.publish(event()).unwrap();
        let (_, peak, frees, overflow) = crate::upnp::trace_allocations(|| {
            let mut period = observer.player_period();
            let Ok(PlayerPoll::Event(lease)) = period.poll() else {
                panic!("expected an event")
            };
            assert!(matches!(period.poll(), Ok(PlayerPoll::Ready { .. })));
            let held = shared.lock();
            assert!(matches!(period.poll(), Err(DriverError::Busy)));
            drop(lease);
            drop(held);
        });
        assert_eq!(peak, 0);
        assert_eq!(frees, 0, "the playback thread freed an event");
        assert!(!overflow);
        let (observation, _, frees, _) = crate::upnp::trace_allocations(|| observer.observation());
        assert_eq!((observation.event_entries, observation.event_bytes), (0, 0));
        assert_eq!(frees, 1, "the network must release the returned body");
    }
    #[test]
    fn player_period_leaves_new_arrivals_in_order_after_its_budget() {
        let shared = shared();
        let observer = SendspinObserver {
            shared: shared.clone(),
        };
        let mut period = observer.player_period();
        for byte in [1u8, 2] {
            shared
                .publish(SessionEvent::Unsent(ApplicationMessage {
                    id: 0,
                    body: vec![byte],
                }))
                .unwrap();
            if byte == 2 {
                assert!(matches!(period.poll(), Err(DriverError::Busy)));
                period = observer.player_period();
            }
            let Ok(PlayerPoll::Event(lease)) = period.poll() else {
                panic!("missing queued event")
            };
            let SessionEvent::Unsent(message) = lease.event() else {
                panic!("unexpected event")
            };
            assert_eq!(message.body, [byte]);
        }
        assert!(matches!(period.poll(), Ok(PlayerPoll::Ready { .. })));
        shared.publish(event()).unwrap();
        shared.cancel();
        assert!(matches!(period.poll(), Err(DriverError::Busy)));
        shared.terminal(DriverError::Unpaired);
        assert!(matches!(period.poll(), Err(DriverError::Unpaired)));
        assert!(observer.next_event().is_some());
    }

    #[test]
    fn player_poll_yields_and_local_close_returns_before_the_producer_releases() {
        let shared = shared();
        let handle = SendspinHandle {
            shared: shared.clone(),
        };
        let held = shared.lock();
        let (started, running) = mpsc::channel();
        let (sent, result) = mpsc::channel();
        let consumer = thread::spawn(move || {
            started.send(()).unwrap();
            handle.leave(Farewell::Shutdown);
            drop(handle);
            sent.send(()).unwrap();
        });
        running.recv().unwrap();
        let yielded = result.recv_timeout(Duration::from_millis(500)).is_ok();
        drop(held);
        consumer.join().unwrap();
        assert!(yielded, "source close waited for the network producer");
        let state = shared.lock();
        assert!(state.cancelled);
        assert_eq!(state.farewell, Some(Farewell::Shutdown));
    }
    #[test]
    fn player_poll_yields_while_the_producer_holds_an_admitted_event() {
        let shared = shared();
        let observer = SendspinObserver {
            shared: shared.clone(),
        };
        shared.publish(event()).unwrap();
        let held = shared.lock();
        let (started, running) = mpsc::channel();
        let (sent, result) = mpsc::channel();
        let polling = observer.clone();
        let consumer = thread::spawn(move || {
            started.send(()).unwrap();
            sent.send(matches!(
                polling.player_period().poll(),
                Err(DriverError::Busy)
            ))
            .unwrap();
        });
        running.recv().unwrap();
        let yielded = result.recv_timeout(Duration::from_millis(500)) == Ok(true);
        drop(held);
        consumer.join().unwrap();
        assert!(yielded, "player period waited on the network producer");
        let Ok(PlayerPoll::Event(lease)) = observer.player_period().poll() else {
            panic!("lost queued event")
        };
        assert!(matches!(lease.event(), SessionEvent::Unsent(_)));
        assert!(matches!(
            observer.player_period().poll(),
            Ok(PlayerPoll::Ready { .. })
        ));
        assert_eq!(observer.observation().event_entries, 1);
        drop(lease);
        assert_eq!(observer.observation().event_entries, 0);
    }
    #[test]
    fn returning_a_consumed_event_does_not_wait_for_the_network_state_lock() {
        let shared = shared();
        let observer = SendspinObserver {
            shared: shared.clone(),
        };
        shared.publish(event()).unwrap();
        let lease = observer.next_event().unwrap();
        let held = shared.lock();
        let (ready, started) = mpsc::channel();
        let (returned, finished) = mpsc::channel();
        let consumer = thread::spawn(move || {
            ready.send(()).unwrap();
            drop(lease);
            returned.send(()).unwrap();
        });
        started.recv().unwrap();
        let released = finished.recv_timeout(Duration::from_secs(1)).is_ok();
        drop(held);
        consumer.join().unwrap();
        assert!(released, "returning an event waited for the producer lock");
        let observed = observer.observation();
        assert_eq!((observed.event_entries, observed.event_bytes), (0, 0));
        shared.publish(event()).unwrap();
    }

    #[test]
    fn a_lease_remains_readable_after_the_network_owner_joins() {
        let shared = shared();
        let connection = Arc::downgrade(&shared);
        let observer = SendspinObserver {
            shared: shared.clone(),
        };
        let producer = shared.clone();
        let (finished, done) = mpsc::channel();
        let (issued, outstanding) = mpsc::channel();
        let thread = thread::spawn(move || {
            producer.publish(event()).unwrap();
            issued.send(observer.next_event().unwrap()).unwrap();
            finished.send(()).unwrap();
        });
        let mut worker = SendspinWorker {
            active: Some(Job {
                shared,
                thread,
                done,
            }),
            ..Default::default()
        };
        let lease = outstanding.recv().unwrap();
        worker.retire().unwrap();
        let SessionEvent::Unsent(message) = lease.event() else {
            panic!("expected the queued payload");
        };
        assert_eq!(message.body, [42; 4]);
        drop(lease);
        assert!(connection.upgrade().is_none());
    }

    #[test]
    fn multiple_event_returns_keep_entry_and_byte_credit_together() {
        let shared = shared_with_limits(DriverLimits {
            events: 3,
            event_bytes: 12,
            ..DriverLimits::default()
        });
        let observer = SendspinObserver {
            shared: shared.clone(),
        };
        let mut held = Vec::new();
        for size in [0, 5, 7] {
            shared
                .publish(SessionEvent::Unsent(ApplicationMessage {
                    id: 0,
                    body: vec![0; size],
                }))
                .unwrap();
            held.push(observer.next_event().unwrap());
        }
        let outstanding = || {
            let observed = observer.observation();
            (observed.event_entries, observed.event_bytes)
        };
        assert_eq!(outstanding(), (3, 12));
        drop(held.pop());
        drop(held.remove(0));
        assert_eq!(outstanding(), (1, 5));
        drop(held);
        assert_eq!(outstanding(), (0, 0));
        assert_eq!(observer.observation().event_high_water, 12);
    }

    #[test]
    fn a_large_producer_capacity_cannot_evade_aggregate_accounting() {
        let shared = shared();
        let handle = SendspinHandle { shared };
        let mut body = Vec::with_capacity(1048577);
        body.extend_from_slice(br#"{"type":"client/goodbye","payload":{}}"#);
        let rejected = handle
            .try_send(ApplicationMessage { id: 0, body })
            .unwrap_err();
        assert_eq!(rejected.error, DriverError::Budget);
        assert!(rejected.message.body.capacity() > 1048576);
    }
    #[test]
    fn arrival_counter_exhaustion_cannot_wrap_or_replace_the_last_sample() {
        let shared = shared();
        shared.lock().observation.received_messages = u64::MAX;
        shared.lock().observation.last_arrival = Some(ReceiveStamp::new(17).unwrap());
        assert_eq!(
            shared.arrival(ReceiveStamp::new(19).unwrap()),
            Err(DriverError::Budget)
        );
        assert_eq!(
            shared.lock().observation.last_arrival,
            Some(ReceiveStamp::new(17).unwrap())
        );
    }
}

#[cfg(test)]
#[path = "../../tests/support/sendspin_flush.rs"]
mod flush_tests;

/// The socket accepts readiness before T1 sampling, serialization, or Noise nonce consumption.
fn poll_clock_write<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    cx: &mut Context<'_>,
    session: &mut ClientSession,
    clock: &mut ClockDriver,
) -> Poll<Result<Option<PendingWrite>, DriverError>> {
    if !clock.has_offer() || !session.probe_write_ready() {
        return Poll::Ready(Ok(None));
    }
    std::task::ready!(Pin::new(&mut *socket).poll_ready(cx)).map_err(websocket_error)?;
    let t1 = clock.domain.sample()?;
    let Some(token) = clock.offered_at(t1)? else {
        return Poll::Ready(Ok(None));
    };
    let Some(write) = session.time_probe_write(t1).map_err(session_error)? else {
        return Poll::Ready(Ok(None));
    };
    let pending = PendingWrite::begin_ready(socket, session, clock, write)?;
    if let Err(error) = clock.started(token, t1) {
        let _ = session.complete_write(
            pending.write.id,
            WriteResult::Uncertain,
            clock.domain.milliseconds(),
        );
        return Poll::Ready(Err(error));
    }
    Poll::Ready(Ok(Some(pending)))
}

#[cfg(test)]
#[path = "../../tests/support/sendspin_clock_writer.rs"]
mod clock_writer_tests;

#[cfg(test)]
#[path = "worker/player_tests.rs"]
mod player_transport_tests;

#[cfg(test)]
#[path = "worker/liveness_tests.rs"]
mod liveness_tests;
