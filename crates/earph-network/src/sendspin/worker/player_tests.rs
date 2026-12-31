// ABOUTME: Exercises typed player admission through authenticated session producers.
// ABOUTME: Keeps fragmented writes, policy revocation, and bounded lease ownership observable.
use super::*;
#[cfg(test)]
mod player_tests {
    use super::*;
    use crate::sendspin::session_fixture as fixture;
    use serde_json::json;
    struct Services;
    impl SendspinServices for Services {
        fn playback_authorized(&self) -> bool {
            true
        }
        fn admission(&mut self, _: AdmissionProposal) -> Operation<Result<bool, DriverError>> {
            Box::pin(async { Ok(true) })
        }
        fn candidate(&mut self, _: AttemptId) -> Operation<Result<Candidate, DriverError>> {
            panic!("no pairing")
        }
        fn commit(
            &mut self,
            _: AttemptId,
            _: earph_sendspin::pairing::RecordUpdate,
        ) -> Operation<Result<(), CommitOutcome>> {
            panic!("no commit")
        }
    }
    use earph_sendspin::session::AdmissionProposal;
    pub(super) fn pump() -> (Pump, fixture::Peer) {
        pump_on(true)
    }
    /// Builds a pump whose session runs on the long-term record, or still on the pairing secret.
    pub(super) fn pump_on(record: bool) -> (Pump, fixture::Peer) {
        let catalog = earph_sendspin::pairing::RecordCatalog::from_committed(
            5,
            vec![earph_sendspin::pairing::PairingRecord {
                server_public: earph_sendspin::noise::static_public_key(&[11; 32]).unwrap(),
                psk: [90; 32],
                last_used_order: 1,
            }],
            vec![],
        )
        .unwrap();
        let (mut session, mut peer) = fixture::initial_from_with_record_limit(
            fixture::new_client_with_limits(
                catalog,
                earph_sendspin::session::SessionLimits {
                    messages: earph_sendspin::message::MessageLimits {
                        record_plaintext_bytes: 128,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ),
            128,
        );
        let events = peer
            .send_json(
                &mut session,
                "server/activate",
                json!({"activities":[],"active_roles":[]}),
                4,
            )
            .unwrap();
        session.admit(fixture::admission(&events), true, 5).unwrap();
        let (handshake, payload) = peer.rotation([90; 32], "lt", None);
        let mut reader = earph_sendspin::message::Reassembler::new(Default::default());
        if record {
            peer.send_json_fragmented(&mut session, "noise/handshake", payload, 6, 128)
                .unwrap();
            loop {
                let write = session.next_write(6).unwrap().unwrap();
                let plain = peer.read(&write.bytes);
                let reply = reader.push(&plain, fixture::stamp_ms(6)).unwrap();
                session
                    .complete_write(write.id, WriteResult::Complete, 6)
                    .unwrap();
                if let Some(reply) = reply {
                    peer.install(handshake, &serde_json::from_slice(&reply.body).unwrap());
                    break;
                }
            }
        }
        let mut shared =
            resource_tests::shared_with_limits(State::player_limits(DriverLimits::default()));
        let inner = Arc::get_mut(&mut shared).unwrap();
        let state = inner.state.get_mut().unwrap();
        (state.commands, state.events) =
            State::player_queues(inner.limits, crate::sendspin::roleless_session_limits()).unwrap();
        state.observation.player = Some(PlayerObservation::default());
        let clock = ClockDriver::new(ClockConfiguration {
            domain: crate::sendspin::MonotonicDomain::new(1).unwrap(),
            policy: earph_sendspin::timing::TimePolicy::new(1000, 100000, 20_000_000).unwrap(),
        });
        (
            Pump {
                display: Default::default(),
                artwork_state_pending: false,
                session,
                clock,
                services: Box::new(Services),
                shared,
                start: Instant::now(),
                admission: None,
                candidate: None,
                commit: None,
                profile: Profile::Player(PlayerSupport::new(1048576).unwrap(), true),
                player_stream_format: None,
                player_state: None,
                commands_offered: false,
                paired: false,
                unpaired: false,
            },
            peer,
        )
    }
    pub(super) fn activate(p: &mut Pump, peer: &mut fixture::Peer) {
        let events = peer
            .send_json(
                &mut p.session,
                "server/activate",
                json!({"activities":["playback"],"active_roles":["player@v1"]}),
                7,
            )
            .unwrap();
        let id = fixture::admission(&events);
        let events = p.session.admit(id, true, 8).unwrap();
        p.events(events).unwrap();
    }
    #[test]
    fn player_poll_does_not_adopt_an_activation_when_its_event_cannot_fit() {
        let (mut p, mut peer) = pump();
        let shared = p.shared.clone();
        for _ in 0..shared.limits.events {
            shared.publish(SessionEvent::Closed).unwrap();
        }
        let proposal = peer
            .send_json(
                &mut p.session,
                "server/activate",
                json!({"activities":["playback"],"active_roles":["player@v1"]}),
                7,
            )
            .unwrap();
        let events = p
            .session
            .admit(fixture::admission(&proposal), true, 8)
            .unwrap();
        assert!(matches!(p.events(events), Err(DriverError::Budget)));
        let observer = SendspinObserver { shared };
        let player = observer.observation().player.unwrap();
        assert_eq!(player.activation_generation, 0);
        assert!(!player.participating);
    }

    #[test]
    fn player_poll_refuses_a_prepared_activation_after_local_close() {
        let (mut p, mut peer) = pump();
        let proposal = peer
            .send_json(
                &mut p.session,
                "server/activate",
                json!({"activities":["playback"],"active_roles":["player@v1"]}),
                7,
            )
            .unwrap();
        let events = p
            .session
            .admit(fixture::admission(&proposal), true, 8)
            .unwrap();
        let handle = SendspinHandle {
            shared: p.shared.clone(),
        };
        handle.leave(Farewell::Shutdown);
        let observer = handle.observer();
        assert!(matches!(p.events(events), Err(DriverError::Cancelled)));
        assert!(!observer.observation().player.unwrap().participating);
        assert!(observer.next_event().is_none());
        assert!(matches!(
            observer.player_period().poll(),
            Err(DriverError::Busy)
        ));
    }

    #[test]
    fn player_state_requires_mapping_and_each_activation_requires_a_fresh_object() {
        let (mut p, mut peer) = pump();
        activate(&mut p, &mut peer);
        let o = p.shared.lock().observation.clone();
        let player = o.player.unwrap();
        assert!(player.participating);
        assert_eq!(player.activation_generation, 1);
        assert!(!player.state_sent);
        assert_eq!(p.player_mapping().err(), Some(DriverError::Clock));
        let events = peer
            .send_json(
                &mut p.session,
                "server/activate",
                json!({"activities":[],"active_roles":[]}),
                9,
            )
            .unwrap();
        let events = p
            .session
            .admit(fixture::admission(&events), true, 10)
            .unwrap();
        p.events(events).unwrap();
        assert!(!p.shared.lock().observation.player.unwrap().participating);
        assert_eq!(
            p.shared
                .lock()
                .observation
                .player
                .unwrap()
                .activation_generation,
            2
        );
    }
    #[test]
    fn unavailable_audio_retains_ordered_accounting_without_pcm_admission() {
        let (mut p, mut peer) = pump();
        let activation = peer
            .send_json(
                &mut p.session,
                "server/activate",
                json!({"activities":["playback"],"active_roles":["player@v1"]}),
                7,
            )
            .unwrap();
        let admission = fixture::admission(&activation);
        let start=peer.send_json_fragmented(&mut p.session,"stream/start",json!({"server_transmitted":6000,"player":{"codec":"pcm","sample_rate":48000,"channels":2,"bit_depth":16}}),9,31).unwrap();
        assert!(start.is_empty());
        let mut plain = vec![4];
        plain.extend_from_slice(&7000i64.to_be_bytes());
        plain.extend_from_slice(&0u32.to_be_bytes());
        plain.extend_from_slice(&[1, 0, 2, 0]);
        let cipher = peer.encrypt(&plain);
        let events = p
            .session
            .receive(TransportKind::Binary, &cipher, fixture::stamp_ms(10))
            .unwrap();
        assert!(events.is_empty());
        for (kind, payload) in [
            ("stream/clear", json!({"server_transmitted":8000})),
            (
                "stream/clear",
                json!({"server_transmitted":9000,"from_timestamp":7000}),
            ),
            ("stream/end", json!({})),
        ] {
            let events = peer.send_json(&mut p.session, kind, payload, 11).unwrap();
            assert!(events.is_empty());
        }
        let released = p.session.admit(admission, true, 12).unwrap();
        p.events(released).unwrap();
        let observer = SendspinObserver {
            shared: p.shared.clone(),
        };
        let binding = earph_sendspin::player::PlayerBinding::new(
            earph_sendspin::timing::Binding::new(peer.public, 4, 1),
            1,
            1,
        );
        let mut timeline = earph_sendspin::player::PlayerTimeline::new(binding, Default::default());
        timeline.set_participation(true, true).unwrap();
        let mut kinds = vec![];
        while let Some(lease) = observer.next_event() {
            if let Some(event) = lease.player_event() {
                timeline
                    .apply(event, binding, lease.player_available(), None)
                    .unwrap();
                if matches!(event, PlayerEvent::Audio { .. }) {
                    assert!(!lease.player_available());
                    assert_eq!(timeline.usage().wire_bytes, 17);
                    assert_eq!(timeline.usage().allocated_frames, 0);
                }
                kinds.push(match event {
                    PlayerEvent::Start { .. } => "start",
                    PlayerEvent::Clear { .. } => "clear",
                    PlayerEvent::End { .. } => "end",
                    PlayerEvent::Audio { .. } => "audio",
                });
            }
        }
        assert_eq!(kinds, ["start", "audio", "clear", "clear", "end"]);
        let cipher = peer.encrypt(&[4, 0]);
        let events = p
            .session
            .receive(TransportKind::Binary, &cipher, fixture::stamp_ms(13))
            .unwrap();
        assert_eq!(p.events(events), Err(DriverError::Protocol));
    }
    #[test]
    fn authenticated_pcm_reaches_the_player_while_an_album_is_still_decoding() {
        use crate::sendspin::artwork;
        let (mut p, mut peer) = pump();
        let (display, starts, release) = display::Receiver::gated();
        p.display = display;
        let proposal = peer
            .send_json(
                &mut p.session,
                "server/activate",
                json!({"activities":["playback"],"active_roles":["player@v1","artwork@v1"]}),
                7,
            )
            .unwrap();
        let id = fixture::admission(&proposal);
        p.events(proposal).unwrap();
        p.admission.take();
        let events = p.session.admit(id, true, 8).unwrap();
        p.events(events).unwrap();
        let start = peer.send_json_fragmented(&mut p.session, "stream/start",
            json!({"server_transmitted":6000,"player":{"codec":"pcm","sample_rate":48000,"channels":2,"bit_depth":16},
                   "artwork":artwork::channel_state()}), 9, 100).unwrap();
        p.events(start).unwrap();
        let send = |p: &mut Pump, peer: &mut fixture::Peer, plain: &[u8]| {
            let encrypted = peer.encrypt(plain);
            let events = p
                .session
                .receive(TransportKind::Binary, &encrypted, fixture::stamp_ms(10))
                .unwrap();
            p.events(events).unwrap();
        };
        let png = include_bytes!("../../../tests/fixtures/sendspin-album-256.png");
        send(
            &mut p,
            &mut peer,
            &[
                &[8, 2][..],
                &0_i64.to_be_bytes(),
                &(png.len() as u32).to_be_bytes(),
            ]
            .concat(),
        );
        for part in png.chunks(96) {
            send(&mut p, &mut peer, &[&[8, 0][..], part].concat());
        }
        p.sync_clock().unwrap();
        starts.recv_timeout(Duration::from_secs(5)).unwrap();
        let samples = [1, 0, 2, 0];
        send(
            &mut p,
            &mut peer,
            &[
                &[4][..],
                &7000_i64.to_be_bytes(),
                &0_u32.to_be_bytes(),
                &samples,
            ]
            .concat(),
        );
        let observer = SendspinObserver {
            shared: p.shared.clone(),
        };
        let mut received = Vec::new();
        while let Some(lease) = observer.next_event() {
            if let Some(PlayerEvent::Audio { frame, .. }) = lease.player_event() {
                received.extend_from_slice(frame.payload);
            }
        }
        assert_eq!(received, samples);
        release.send(()).unwrap();
    }

    #[test]
    fn inactive_role_discards_audio_without_inspecting_its_payload() {
        let (mut p, mut peer) = pump();
        let events = peer
            .send_json(
                &mut p.session,
                "server/activate",
                json!({"activities":[],"active_roles":[]}),
                7,
            )
            .unwrap();
        let events = p
            .session
            .admit(fixture::admission(&events), true, 8)
            .unwrap();
        p.events(events).unwrap();
        let cipher = peer.encrypt(&[4]);
        let events = p
            .session
            .receive(TransportKind::Binary, &cipher, fixture::stamp_ms(9))
            .unwrap();
        p.events(events).unwrap();
        let observer = SendspinObserver {
            shared: p.shared.clone(),
        };
        while let Some(event) = observer.next_event() {
            assert!(!matches!(event.event(),SessionEvent::Message(message) if message.id==4));
        }
    }
    #[test]
    fn concurrent_typed_consumers_allocate_nothing_and_retain_wire_credits() {
        let (mut p, mut peer) = pump();
        activate(&mut p, &mut peer);
        let observer = SendspinObserver {
            shared: p.shared.clone(),
        };
        while observer.next_event().is_some() {}
        for (kind, payload, now) in [
            (
                "stream/start",
                json!({"server_transmitted":9000,"player":{"codec":"pcm","sample_rate":48000,"channels":2,"bit_depth":16},"unknown":"x".repeat(8192)}),
                9,
            ),
            (
                "stream/clear",
                json!({"server_transmitted":10000,"unknown":"x".repeat(8192)}),
                10,
            ),
            ("stream/end", json!({"unknown":"x".repeat(8192)}), 11),
        ] {
            let events = peer
                .send_json_fragmented(&mut p.session, kind, payload, now, 128)
                .unwrap();
            p.events(events).unwrap();
            if kind == "stream/start" {
                let mut plain = vec![4];
                plain.extend_from_slice(&9500i64.to_be_bytes());
                plain.extend_from_slice(&0u32.to_be_bytes());
                plain.extend_from_slice(&[0x00, 0x80, 0xff, 0x7f]);
                let cipher = peer.encrypt(&plain);
                let events = p
                    .session
                    .receive(TransportKind::Binary, &cipher, fixture::stamp_ms(now))
                    .unwrap();
                p.events(events).unwrap();
            }
        }
        let mut leases = vec![];
        while let Some(lease) = observer.next_event() {
            leases.push(Arc::new(lease));
        }
        assert_eq!(leases.len(), 4);
        let before = observer.observation();
        assert_eq!(before.event_entries, 4);
        assert!(observer.player_metadata_capacity_bytes() > 0);
        let barrier = Arc::new(std::sync::Barrier::new(leases.len() + 1));
        let mut readers = vec![];
        for lease in &leases {
            let lease = lease.clone();
            let barrier = barrier.clone();
            readers.push(std::thread::spawn(move || {
                barrier.wait();
                crate::upnp::trace_allocations(|| {
                    let mut seen = 0;
                    for _ in 0..8 {
                        seen += match lease.player_event().unwrap() {
                            PlayerEvent::Start {
                                server_transmitted_us: 9000,
                                ..
                            } => 1,
                            PlayerEvent::Clear {
                                server_transmitted_us: 10000,
                                ..
                            } => 1,
                            PlayerEvent::End { .. } => 1,
                            PlayerEvent::Audio { frame, .. }
                                if frame.payload == [0x00, 0x80, 0xff, 0x7f] =>
                            {
                                1
                            }
                            _ => 0,
                        };
                    }
                    seen
                })
            }));
        }
        barrier.wait();
        let mut max_peak = 0;
        for reader in readers {
            let (seen, peak, frees, overflow) = reader.join().unwrap();
            assert_eq!(frees, 0);
            max_peak = max_peak.max(peak);
            assert_eq!(seen, 8);
            assert!(!overflow);
            assert_eq!(
                peak, 0,
                "typed consumers must not allocate another JSON Envelope"
            );
        }
        assert_eq!(observer.observation().event_bytes, before.event_bytes);
        assert_eq!(observer.observation().event_entries, 4);
        println!(
            "PLAYER_EVENT_ALLOCATION threads=4 transient_peak={max_peak} metadata_capacity={} retained_entries=4 retained_wire_bytes={}",
            observer.player_metadata_capacity_bytes(),
            before.event_bytes
        );
        drop(leases);
        assert_eq!(observer.observation().event_bytes, 0);
        assert_eq!(observer.observation().event_entries, 0);
    }
}

#[cfg(test)]
mod player_flush_tests {
    use super::player_tests::{activate, pump, pump_on};
    use super::*;
    use crate::sendspin::session_fixture as fixture;
    use earph_sendspin::player::Volume;
    use futures_util::StreamExt;
    use serde_json::json;
    fn mapping(p: &mut Pump, peer: &mut crate::sendspin::session_fixture::Peer) -> UsableMapping {
        std::thread::sleep(Duration::from_millis(10));
        for _ in 0..8 {
            let t1 = p.clock.domain.sample().unwrap();
            p.clock.advance(p.session.clock_context(), t1).unwrap();
            let token = p.clock.offered_at(t1).unwrap().unwrap();
            let write = p.session.time_probe_write(t1).unwrap().unwrap();
            p.clock.started(token, t1).unwrap();
            let payload = peer.read_json(&write.bytes);
            assert_eq!(payload["type"], "client/time");
            p.session
                .complete_write(write.id, WriteResult::Complete, t1.milliseconds())
                .unwrap();
            let t4 = p.clock.domain.sample().unwrap();
            let mut plain = vec![0];
            plain.extend(serde_json::to_vec(&json!({"type":"server/time","payload":{"client_transmitted":t1.microseconds(),"server_received":t1.microseconds()+1000,"server_transmitted":t1.microseconds()+1000}})).unwrap());
            let cipher = peer.encrypt(&plain);
            let events = p
                .session
                .receive(TransportKind::Binary, &cipher, t4)
                .unwrap();
            p.events(events).unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        p.shared
            .lock()
            .observation
            .clock
            .unwrap()
            .usable_mapping
            .unwrap()
    }
    #[test]
    fn a_busy_player_state_retries_without_consuming_command_credit() {
        let (mut pump, mut peer) = pump();
        activate(&mut pump, &mut peer);
        let mapping = mapping(&mut pump, &mut peer);
        let handle = SendspinHandle {
            shared: pump.shared.clone(),
        };
        let state = PlayerState::new(0, 100, 50).unwrap();
        let submit = || handle.try_player_state(1, mapping, state, true);
        let (done, completion) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let result = thread::scope(|scope| {
            let held = pump.shared.lock();
            scope.spawn(|| {
                ready.send(()).unwrap();
                done.send(submit()).unwrap();
            });
            started.recv().unwrap();
            let result = completion.recv_timeout(Duration::from_secs(1));
            drop(held);
            result
        });
        assert_eq!(result, Ok(Err(DriverError::Busy)));
        assert_eq!(pump.shared.lock().observation.command_entries, 0);
        let limit = pump.shared.limits.commands;
        let (extra, peak, frees, overflow) = crate::upnp::trace_allocations(|| {
            for _ in 0..limit {
                submit().unwrap();
            }
            submit()
        });
        assert_eq!(extra, Err(DriverError::Budget));
        assert!(!overflow);
        assert_eq!(
            (peak, frees),
            (0, 0),
            "publishing player state touched the heap"
        );
        let queued = pump.shared.lock();
        assert_eq!(queued.observation.command_entries, limit);
        assert!(matches!(
            queued.commands.front(),
            Some(Command::PlayerState(_))
        ));
    }

    #[test]
    fn fragmented_state_opens_audio_only_after_the_final_actual_flush() {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            let (mut p,mut peer)=pump();
            activate(&mut p,&mut peer);
            let mapping=mapping(&mut p,&mut peer);
            let update=StateUpdate{artwork:false,generation:1,mapping,state:PlayerState::new(0,100,50).unwrap(),available:true};
            p.send_player_state(update).unwrap();
            assert!(p.session.application_pending());
            let mut fragments=0;
            let mut state_reader=earph_sendspin::message::Reassembler::new(Default::default());
            let mut delivered=None;
            while let Some(write)=p.session.next_write(p.clock.domain.milliseconds()).unwrap() {
                fragments+=1;
                let (wire,consumer)=tokio::io::duplex(1);
                let mut socket=WebSocketStream::from_raw_socket(wire,tokio_tungstenite::tungstenite::protocol::Role::Client,None).await;
                let mut receiver=WebSocketStream::from_raw_socket(consumer,tokio_tungstenite::tungstenite::protocol::Role::Server,None).await;
                let mut pending=PendingWrite{write,started:false};
                assert!(pending.poll(&mut socket,&mut Context::from_waker(std::task::Waker::noop()),false).is_pending());
                assert!(!p.shared.lock().observation.player.unwrap().state_sent);
                let (sent,received)=futures_util::future::join(poll_fn(|cx| pending.poll(&mut socket,cx,false)),receiver.next()).await;
                sent.unwrap();
                let Some(Ok(Message::Binary(cipher)))=received else {panic!("state binary frame missing")};
                let plain=peer.read(&cipher);
                if let Some(message)=state_reader.push(&plain,p.clock.domain.sample().unwrap()).unwrap() {
                    delivered=Some(serde_json::from_slice::<serde_json::Value>(&message.body).unwrap());
                }
                p.session.complete_write(pending.write.id,WriteResult::Complete,p.clock.domain.milliseconds()).unwrap();
                p.player_state_written().unwrap();
                assert_eq!(p.shared.lock().observation.player.unwrap().state_sent,!p.session.application_pending());
            }
            assert!(fragments>1);
            assert!(p.shared.lock().observation.player.unwrap().available);
            assert_eq!(delivered.unwrap(),json!({"type":"client/state","payload":{"available":true,"player":{"output_delay_ms":0,"required_lead_time_ms":100,"min_buffer_ms":50,"supported_commands":[]}}}));
        });
    }
    async fn flush(write: TransportWrite) -> TransportWrite {
        let (wire, consumer) = tokio::io::duplex(1);
        let mut socket = WebSocketStream::from_raw_socket(
            wire,
            tokio_tungstenite::tungstenite::protocol::Role::Client,
            None,
        )
        .await;
        let mut receiver = WebSocketStream::from_raw_socket(
            consumer,
            tokio_tungstenite::tungstenite::protocol::Role::Server,
            None,
        )
        .await;
        let mut pending = PendingWrite {
            write,
            started: false,
        };
        assert!(
            pending
                .poll(
                    &mut socket,
                    &mut Context::from_waker(std::task::Waker::noop()),
                    false
                )
                .is_pending()
        );
        let (sent, received) = futures_util::future::join(
            poll_fn(|cx| pending.poll(&mut socket, cx, false)),
            receiver.next(),
        )
        .await;
        sent.unwrap();
        assert!(matches!(received, Some(Ok(Message::Binary(_)))));
        pending.write
    }
    #[test]
    fn rotation_reply_flush_cannot_acknowledge_an_unsent_player_state() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (mut p, mut peer) = pump();
                activate(&mut p, &mut peer);
                let mapping = mapping(&mut p, &mut peer);
                let update = StateUpdate {
                    artwork: false,
                    generation: 1,
                    mapping,
                    state: PlayerState::new(0, 100, 50).unwrap(),
                    available: true,
                };
                let expected = update.message().body;
                p.send_player_state(update).unwrap();
                let (handshake, payload) = peer.rotation([90; 32], "lt", None);
                let now = p.clock.domain.milliseconds();
                let events = peer
                    .send_json_fragmented(&mut p.session, "noise/handshake", payload, now, 128)
                    .unwrap();
                p.events(events).unwrap();
                let mut reader = earph_sendspin::message::Reassembler::new(Default::default());
                loop {
                    let write = p
                        .session
                        .next_write(p.clock.domain.milliseconds())
                        .unwrap()
                        .unwrap();
                    let plain = peer.read(&write.bytes);
                    let reply = reader
                        .push(&plain, p.clock.domain.sample().unwrap())
                        .unwrap();
                    let write = flush(write).await;
                    let events = p
                        .session
                        .complete_write(
                            write.id,
                            WriteResult::Complete,
                            p.clock.domain.milliseconds(),
                        )
                        .unwrap();
                    p.events(events).unwrap();
                    p.player_state_written().unwrap();
                    assert!(
                        !p.shared.lock().observation.player.unwrap().state_sent,
                        "rotation reply did not carry the player state"
                    );
                    assert!(!p.shared.lock().observation.player.unwrap().available);
                    if let Some(reply) = reply {
                        peer.install(handshake, &serde_json::from_slice(&reply.body).unwrap());
                        break;
                    }
                }
                let observer = SendspinObserver {
                    shared: p.shared.clone(),
                };
                let mut unsent = 0;
                while let Some(lease) = observer.next_event() {
                    if let SessionEvent::Unsent(message) = lease.event() {
                        assert_eq!(message.body, expected);
                        unsent += 1;
                    }
                }
                assert_eq!(unsent, 1);
                let now = p.clock.domain.milliseconds();
                let events = peer
                    .send_json(
                        &mut p.session,
                        "server/activate",
                        json!({"activities":["playback"],"active_roles":["player@v1"]}),
                        now,
                    )
                    .unwrap();
                let events = p
                    .session
                    .admit(
                        crate::sendspin::session_fixture::admission(&events),
                        true,
                        now,
                    )
                    .unwrap();
                p.events(events).unwrap();
                assert!(!p.shared.lock().observation.player.unwrap().state_sent);
                let mapping = p
                    .shared
                    .lock()
                    .observation
                    .clock
                    .unwrap()
                    .usable_mapping
                    .unwrap();
                p.send_player_state(StateUpdate {
                    generation: 2,
                    mapping,
                    ..update
                })
                .unwrap();
                while let Some(write) = p.session.next_write(p.clock.domain.milliseconds()).unwrap()
                {
                    let write = flush(write).await;
                    let events = p
                        .session
                        .complete_write(
                            write.id,
                            WriteResult::Complete,
                            p.clock.domain.milliseconds(),
                        )
                        .unwrap();
                    p.events(events).unwrap();
                    p.player_state_written().unwrap();
                }
                assert!(p.shared.lock().observation.player.unwrap().state_sent);
                assert!(p.shared.lock().observation.player.unwrap().available);
            });
    }
    #[test]
    fn a_queued_availability_survives_clock_refinement_on_its_connection() {
        let (mut pump, mut peer) = pump();
        activate(&mut pump, &mut peer);
        let first = mapping(&mut pump, &mut peer);
        let shared = pump.shared.clone();
        let handle = SendspinHandle {
            shared: shared.clone(),
        };
        let state = PlayerState::new(0, 100, 50).unwrap();
        handle.try_player_state(1, first, state, true).unwrap();

        // The fixture starts a fresh clock burst every 100 ms.
        std::thread::sleep(Duration::from_millis(100));
        let refined = mapping(&mut pump, &mut peer);
        assert_eq!(refined.binding(), first.binding());
        assert!(refined.mapping_revision() > first.mapping_revision());
        assert_eq!(
            handle.try_player_state(1, first, state, true),
            Err(DriverError::Clock)
        );

        let (Command::PlayerState(update), _credit) = shared.pop_command_if(|_| true).unwrap()
        else {
            panic!("expected the admitted availability declaration");
        };
        pump.send_player_state(update).unwrap();
        pump.check_pending_player_state().unwrap();
        assert!(!shared.lock().observation.player.unwrap().state_sent);
        while let Some(write) = pump
            .session
            .next_write(pump.clock.domain.milliseconds())
            .unwrap()
        {
            peer.read(&write.bytes);
            let events = pump
                .session
                .complete_write(
                    write.id,
                    WriteResult::Complete,
                    pump.clock.domain.milliseconds(),
                )
                .unwrap();
            pump.events(events).unwrap();
            pump.player_state_written().unwrap();
        }
        let player = shared.lock().observation.player.unwrap();
        assert!(player.state_sent && player.available);
    }

    #[test]
    fn an_expired_declaration_cannot_borrow_a_fresh_clock_estimate() {
        let (mut pump, mut peer) = pump();
        pump.clock = ClockDriver::new(ClockConfiguration {
            domain: pump.clock.domain.clone(),
            policy: earph_sendspin::timing::TimePolicy::new(1000, 100_000, 80_000).unwrap(),
        });
        activate(&mut pump, &mut peer);
        let first = mapping(&mut pump, &mut peer);
        let shared = pump.shared.clone();
        let handle = SendspinHandle {
            shared: shared.clone(),
        };
        handle
            .try_player_state(1, first, PlayerState::new(0, 100, 50).unwrap(), true)
            .unwrap();

        std::thread::sleep(Duration::from_millis(100));
        let refined = mapping(&mut pump, &mut peer);
        let now = pump.clock.domain.sample().unwrap().microseconds();
        assert!(first.expires_at_us() < now && now <= refined.expires_at_us());
        assert_eq!(refined.binding(), first.binding());
        let (Command::PlayerState(update), _credit) = shared.pop_command_if(|_| true).unwrap()
        else {
            panic!("expected the admitted availability declaration");
        };
        assert_eq!(pump.send_player_state(update), Err(DriverError::Clock));
        assert!(!pump.session.application_pending());
        assert!(!shared.lock().observation.player.unwrap().state_sent);
    }

    #[test]
    fn a_locally_cancelled_state_write_preserves_its_termination_reason() {
        let (mut pump, mut peer) = pump();
        activate(&mut pump, &mut peer);
        let mapping = mapping(&mut pump, &mut peer);
        let update = StateUpdate {
            artwork: false,
            generation: 1,
            mapping,
            state: PlayerState::new(0, 100, 50).unwrap(),
            available: true,
        };
        pump.send_player_state(update).unwrap();
        pump.shared.cancel();
        assert_eq!(
            pump.check_pending_player_state(),
            Err(DriverError::Cancelled)
        );
        assert_eq!(pump.send_player_state(update), Err(DriverError::Cancelled));
    }

    #[test]
    fn queued_state_cannot_survive_reactivation_or_native_revocation() {
        struct Revocable(Arc<std::sync::atomic::AtomicBool>);
        impl SendspinServices for Revocable {
            fn playback_authorized(&self) -> bool {
                self.0.load(std::sync::atomic::Ordering::Acquire)
            }
            fn admission(
                &mut self,
                _: earph_sendspin::session::AdmissionProposal,
            ) -> Operation<Result<bool, DriverError>> {
                Box::pin(async { Ok(true) })
            }
            fn candidate(&mut self, _: AttemptId) -> Operation<Result<Candidate, DriverError>> {
                panic!("no pairing")
            }
            fn commit(
                &mut self,
                _: AttemptId,
                _: earph_sendspin::pairing::RecordUpdate,
            ) -> Operation<Result<(), CommitOutcome>> {
                panic!("no commit")
            }
        }
        let (mut p, mut peer) = pump();
        activate(&mut p, &mut peer);
        let mapping = mapping(&mut p, &mut peer);
        let authority = Arc::new(std::sync::atomic::AtomicBool::new(true));
        p.services = Box::new(Revocable(authority.clone()));
        let update = StateUpdate {
            artwork: false,
            generation: 1,
            mapping,
            state: PlayerState::new(0, 100, 50).unwrap(),
            available: true,
        };
        p.send_player_state(update).unwrap();
        authority.store(false, std::sync::atomic::Ordering::Release);
        assert_eq!(p.check_pending_player_state(), Err(DriverError::Admission));
        authority.store(true, std::sync::atomic::Ordering::Release);
        let now = p.clock.domain.milliseconds();
        let events = peer
            .send_json(
                &mut p.session,
                "server/activate",
                json!({"activities":["playback"],"active_roles":["player@v1"]}),
                now,
            )
            .unwrap();
        let events = p
            .session
            .admit(
                crate::sendspin::session_fixture::admission(&events),
                true,
                now,
            )
            .unwrap();
        p.events(events).unwrap();
        assert_eq!(p.check_pending_player_state(), Err(DriverError::Admission));
        assert!(!p.shared.lock().observation.player.unwrap().state_sent);
    }
    #[test]
    fn cancellation_immediately_revokes_the_player_declaration() {
        let (mut p, mut peer) = pump();
        activate(&mut p, &mut peer);
        {
            let mut s = p.shared.lock();
            let player = s.observation.player.as_mut().unwrap();
            player.state_sent = true;
            player.available = true;
        }
        p.shared.cancel();
        let player = p.shared.lock().observation.player.unwrap();
        assert!(!player.participating);
        assert!(!player.state_sent);
        assert!(!player.available);
    }
    #[test]
    fn cancellation_releases_queued_audio_but_retained_lease_stays_charged() {
        let (p, _) = pump();
        let observer = SendspinObserver {
            shared: p.shared.clone(),
        };
        let audio = || {
            SessionEvent::Message(earph_sendspin::message::Complete {
                id: 4,
                body: vec![0; 16],
                arrival: p.clock.domain.sample().unwrap(),
            })
        };
        p.shared.publish(audio()).unwrap();
        let held = observer.next_event().unwrap();
        p.shared.publish(audio()).unwrap();
        assert_eq!(observer.observation().event_bytes, 32);
        p.shared.cancel();
        assert_eq!(observer.observation().event_bytes, 16);
        assert!(observer.next_event().is_none());
        drop(held);
        assert_eq!(observer.observation().event_bytes, 0);
        assert_eq!(observer.observation().event_entries, 0);
    }
    /// Sends an activation through the pump, as the transport loop does, and admits it.
    fn activate_through_pump(
        p: &mut Pump,
        peer: &mut fixture::Peer,
        roles: serde_json::Value,
        activities: serde_json::Value,
        now: u64,
    ) {
        let events = peer
            .send_json(
                &mut p.session,
                "server/activate",
                json!({"activities":activities,"active_roles":roles}),
                now,
            )
            .unwrap();
        let id = fixture::admission(&events);
        p.events(events).unwrap();
        p.admission = None;
        let events = p.session.admit(id, true, now + 1).unwrap();
        p.events(events).unwrap();
    }
    /// Returns the JSON messages that the consumer can read.
    fn consumer_kinds(p: &Pump) -> Vec<String> {
        let observer = SendspinObserver {
            shared: p.shared.clone(),
        };
        let mut kinds = vec![];
        while let Some(lease) = observer.next_event() {
            if let SessionEvent::Message(message) = lease.event() {
                let envelope = earph_sendspin::message::Envelope::parse(&message.body).unwrap();
                kinds.push(envelope.kind);
            }
        }
        kinds
    }
    /// The pinned server unpairs a player with `server/unpair` and expects a goodbye within 5 seconds.
    #[test]
    fn a_server_unpair_on_a_paired_connection_queues_the_goodbye_and_marks_the_end() {
        let (mut p, mut peer) = pump();
        activate_through_pump(
            &mut p,
            &mut peer,
            json!(["player@v1"]),
            json!(["playback"]),
            7,
        );
        assert!(p.paired, "the activation ran on the long-term record");
        assert!(!p.unpaired);
        // The pump stamps the goodbye on its own clock. That clock must pass this test's small times.
        std::thread::sleep(Duration::from_millis(20));
        let events = peer
            .send_json(&mut p.session, "server/unpair", json!({}), 9)
            .unwrap();
        p.events(events).unwrap();
        assert!(p.unpaired);
        assert_eq!(p.end_reason(DriverError::Cancelled), DriverError::Unpaired);
        assert_eq!(p.end_reason(DriverError::Expired), DriverError::Expired);
        assert!(
            consumer_kinds(&p).is_empty(),
            "the transport consumes the unpair"
        );
        let mut reader = earph_sendspin::message::Reassembler::new(Default::default());
        let now = p.clock.domain.milliseconds();
        let goodbye = loop {
            let write = p.session.next_write(now).unwrap().unwrap();
            let plain = peer.read(&write.bytes);
            p.session
                .complete_write(write.id, WriteResult::Complete, now)
                .unwrap();
            if let Some(message) = reader.push(&plain, fixture::stamp_ms(now)).unwrap() {
                break message;
            }
        };
        let goodbye: serde_json::Value = serde_json::from_slice(&goodbye.body).unwrap();
        assert_eq!(
            goodbye,
            json!({"type":"client/goodbye","payload":{"reason":"unpaired"}})
        );
        assert!(!p.session.application_pending());
    }
    /// Declares a player state and completes its writes, as a flushed socket does.
    fn declare(p: &mut Pump, mapping: UsableMapping, state: PlayerState) {
        let update = StateUpdate {
            artwork: false,
            generation: 1,
            mapping,
            state,
            available: true,
        };
        p.send_player_state(update).unwrap();
        let now = p.clock.domain.milliseconds();
        while let Some(write) = p.session.next_write(now).unwrap() {
            p.session
                .complete_write(write.id, WriteResult::Complete, now)
                .unwrap();
            p.player_state_written().unwrap();
        }
    }
    /// Passes one `server/command` for the player through the pump.
    fn command(
        p: &mut Pump,
        peer: &mut fixture::Peer,
        player: serde_json::Value,
    ) -> Result<(), DriverError> {
        let now = p.clock.domain.milliseconds();
        let events = peer
            .send_json(
                &mut p.session,
                "server/command",
                json!({"player":player}),
                now,
            )
            .unwrap();
        p.events(events)
    }
    /// Returns the typed command of the next `server/command` that the consumer reads.
    fn next_command(p: &Pump) -> Option<PlayerCommand> {
        let observer = SendspinObserver {
            shared: p.shared.clone(),
        };
        loop {
            let lease = observer
                .next_event()
                .expect("the consumer sees the command");
            if matches!(lease.event(), SessionEvent::Message(_)) {
                assert!(lease.player_event().is_none());
                return lease.player_command();
            }
            assert_eq!(lease.player_command(), None);
        }
    }
    /// The specification lets the server send only the commands of the latest state that it received.
    #[test]
    fn a_player_command_is_typed_only_after_the_sent_state_offered_it() {
        let (mut p, mut peer) = pump();
        activate(&mut p, &mut peer);
        let mapping = mapping(&mut p, &mut peer);
        let state = PlayerState::new(0, 100, 50).unwrap();
        // No state left yet, so the player offered nothing. The value stays unvalidated.
        command(&mut p, &mut peer, json!({"command":"volume","volume":300})).unwrap();
        assert_eq!(next_command(&p), None);
        declare(&mut p, mapping, state);
        command(&mut p, &mut peer, json!({"command":"mute","mute":true})).unwrap();
        assert_eq!(next_command(&p), None, "this state offered no command");
        declare(&mut p, mapping, state.with_volume(Volume::FULL, false));
        command(&mut p, &mut peer, json!({"command":"volume","volume":40})).unwrap();
        assert_eq!(
            next_command(&p),
            Some(PlayerCommand::Volume(Volume::new(40).unwrap()))
        );
        command(&mut p, &mut peer, json!({"command":"mute","mute":true})).unwrap();
        assert_eq!(next_command(&p), Some(PlayerCommand::Mute(true)));
        command(
            &mut p,
            &mut peer,
            json!({"command":"set_output_delay","output_delay_ms":7}),
        )
        .unwrap();
        assert_eq!(next_command(&p), None);
        // The specification makes a value outside its range a protocol error.
        let refused = command(&mut p, &mut peer, json!({"command":"volume","volume":101}));
        assert_eq!(refused, Err(DriverError::Protocol));
    }
    /// A changed volume needs a new state while the previous state may still wait for its flush.
    #[test]
    fn a_second_state_behind_an_unflushed_one_returns_unsent_and_keeps_the_connection() {
        let (mut p, mut peer) = pump();
        activate(&mut p, &mut peer);
        let mapping = mapping(&mut p, &mut peer);
        let update = |volume| StateUpdate {
            artwork: false,
            generation: 1,
            mapping,
            state: PlayerState::new(0, 100, 50)
                .unwrap()
                .with_volume(Volume::new(volume).unwrap(), false),
            available: true,
        };
        p.send_player_state(update(100)).unwrap();
        assert!(p.session.application_pending());
        p.send_player_state(update(40)).unwrap();
        let observer = SendspinObserver {
            shared: p.shared.clone(),
        };
        let mut unsent = vec![];
        while let Some(lease) = observer.next_event() {
            if let SessionEvent::Unsent(message) = lease.event() {
                unsent.push(message.body.clone());
            }
        }
        assert_eq!(unsent, [update(40).message().body]);
        assert!(p.player_state.is_some(), "the first state still waits");
    }
    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }
    /// A player that leaves for a local reason tells the server why, as the specification asks.
    #[test]
    fn a_local_close_sends_what_the_session_owes_and_then_its_goodbye() {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::protocol::Role;
        for (farewell, reason) in [
            (Farewell::UserRequest, "user_request"),
            (Farewell::Shutdown, "shutdown"),
        ] {
            let (mut p, mut peer) = pump();
            activate_through_pump(
                &mut p,
                &mut peer,
                json!(["player@v1"]),
                json!(["playback"]),
                7,
            );
            // The pump stamps the goodbye on its own clock. That clock must pass this test's small times.
            std::thread::sleep(Duration::from_millis(20));
            let records = runtime().block_on(async {
                let (transport, server) = tokio::io::duplex(65536);
                let mut socket =
                    WebSocketStream::from_raw_socket(transport, Role::Client, None).await;
                let mut pending = None;
                let deadline = Instant::now() + Duration::from_secs(2);
                goodbye(&mut p, &mut socket, &mut pending, farewell, deadline).await;
                assert!(pending.is_none(), "every write reached the socket");
                drop(socket);
                let server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
                server.collect::<Vec<_>>().await
            });
            let mut reader = earph_sendspin::message::Reassembler::new(Default::default());
            let mut messages = vec![];
            for record in records {
                let Ok(Message::Binary(record)) = record else {
                    continue;
                };
                let plain = peer.read(&record);
                if let Some(message) = reader.push(&plain, fixture::stamp_ms(30)).unwrap() {
                    messages
                        .push(serde_json::from_slice::<serde_json::Value>(&message.body).unwrap());
                }
            }
            assert_eq!(
                messages,
                [json!({"type":"client/goodbye","payload":{"reason":reason}})]
            );
            assert!(!p.session.application_pending());
        }
    }
    /// A server that takes no bytes must not hold a takeover or a shutdown.
    #[test]
    fn a_goodbye_that_cannot_leave_ends_at_its_deadline_and_leaves_its_write_uncertain() {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let (mut p, mut peer) = pump();
        activate_through_pump(
            &mut p,
            &mut peer,
            json!(["player@v1"]),
            json!(["playback"]),
            7,
        );
        std::thread::sleep(Duration::from_millis(20));
        runtime().block_on(async {
            // Nobody reads the other end, and it holds one byte.
            let (transport, _server) = tokio::io::duplex(1);
            let mut socket = WebSocketStream::from_raw_socket(transport, Role::Client, None).await;
            let mut pending = None;
            let asked = Instant::now();
            let deadline = asked + Duration::from_millis(50);
            goodbye(
                &mut p,
                &mut socket,
                &mut pending,
                Farewell::Shutdown,
                deadline,
            )
            .await;
            let took = asked.elapsed();
            assert!(
                took >= Duration::from_millis(50) && took < Duration::from_millis(500),
                "the goodbye took {took:?}"
            );
            assert!(pending.is_some(), "the caller reports the unfinished write");
        });
    }
    /// A session that cannot send yet says nothing and returns at once.
    #[test]
    fn a_session_that_cannot_send_leaves_without_a_goodbye() {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let (mut p, _peer) = pump();
        // No activation was admitted, so the session accepts no application message.
        runtime().block_on(async {
            let (transport, server) = tokio::io::duplex(65536);
            let mut socket = WebSocketStream::from_raw_socket(transport, Role::Client, None).await;
            let mut pending = None;
            let asked = Instant::now();
            let deadline = asked + Duration::from_secs(2);
            goodbye(
                &mut p,
                &mut socket,
                &mut pending,
                Farewell::Shutdown,
                deadline,
            )
            .await;
            assert!(asked.elapsed() < Duration::from_millis(500));
            assert!(pending.is_none());
            drop(socket);
            use futures_util::StreamExt;
            let server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
            let sent = server.collect::<Vec<_>>().await;
            assert!(
                !sent
                    .iter()
                    .any(|frame| matches!(frame, Ok(Message::Binary(_)))),
                "the session sent {sent:?}"
            );
        });
    }
    /// The Host and the playback worker both end a connection. The first stated reason stands.
    #[test]
    fn the_first_farewell_stands_and_a_cancelled_connection_takes_none() {
        let handle = SendspinHandle {
            shared: resource_tests::shared(),
        };
        handle.leave(Farewell::Shutdown);
        handle.leave(Farewell::UserRequest);
        let state = handle.shared.lock();
        assert!(state.cancelled);
        assert_eq!(state.farewell, Some(Farewell::Shutdown));
        drop(state);
        // A source that failed cancels without a reason. A later reason would then be untrue.
        let handle = SendspinHandle {
            shared: resource_tests::shared(),
        };
        handle.cancel();
        handle.leave(Farewell::UserRequest);
        assert_eq!(handle.shared.lock().farewell, None);
    }
    /// The specification tells an unpaired session to ignore `server/unpair`.
    #[test]
    fn a_server_unpair_on_a_connection_without_a_pairing_record_changes_nothing() {
        let (mut p, mut peer) = pump_on(false);
        activate_through_pump(&mut p, &mut peer, json!([]), json!([]), 8);
        assert!(!p.paired, "the pairing secret is no pairing record");
        let events = peer
            .send_json(&mut p.session, "server/unpair", json!({}), 10)
            .unwrap();
        p.events(events).unwrap();
        assert!(!p.unpaired);
        assert_eq!(consumer_kinds(&p), ["server/unpair"]);
        assert!(!p.session.application_pending());
    }
    /// Reads the next complete message that the client session wrote, as the server receives it.
    fn written(p: &mut Pump, peer: &mut fixture::Peer) -> serde_json::Value {
        let mut reader = earph_sendspin::message::Reassembler::new(Default::default());
        loop {
            let now = p.clock.domain.milliseconds();
            let write = p.session.next_write(now).unwrap().expect("a pending write");
            let plain = peer.read(&write.bytes);
            let message = reader.push(&plain, fixture::stamp_ms(now)).unwrap();
            let events = p
                .session
                .complete_write(write.id, WriteResult::Complete, now)
                .unwrap();
            p.events(events).unwrap();
            if let Some(message) = message {
                return serde_json::from_slice(&message.body).unwrap();
            }
        }
    }
    fn controller_state(p: &mut Pump, peer: &mut fixture::Peer, controller: serde_json::Value) {
        let now = p.clock.domain.milliseconds();
        // The pump's session takes records of at most 128 bytes.
        let payload = json!({"controller":controller});
        let events = peer
            .send_json_fragmented(&mut p.session, "server/state", payload, now, 128)
            .unwrap();
        p.events(events).unwrap();
    }
    /// The specification allows only commands from the latest controller state, and only while the role is active.
    #[test]
    fn controller_commands_follow_the_latest_offer_and_wait_for_the_write_slot() {
        use earph_sendspin::controller::{ControllerCommand, ControllerState};
        let (mut p, mut peer) = pump();
        // The pump stamps its own sends on the clock domain, past the fixed times of the setup.
        std::thread::sleep(Duration::from_millis(20));
        let now = p.clock.domain.milliseconds();
        let both = json!(["player@v1", "controller@v1"]);
        activate_through_pump(&mut p, &mut peer, both, json!(["playback"]), now);
        std::thread::sleep(Duration::from_millis(3));
        let observed = p.shared.lock().observation.clone();
        assert!(observed.player.unwrap().participating);
        assert_eq!(observed.controller, Some(ControllerState::default()));
        // The role is active, and no state has offered anything yet.
        assert_eq!(p.send_controller(ControllerCommand::Next), None);
        assert_eq!(p.shared.lock().observation.controller_dropped, 1);
        assert!(!p.session.application_pending());
        controller_state(
            &mut p,
            &mut peer,
            json!({"supported_commands":["next","seek","volume"],"seek_max_ms":1000,
                "volume":100,"muted":false,"repeat":"off","shuffle":false}),
        );
        assert!(
            consumer_kinds(&p).is_empty(),
            "Network keeps the controller state"
        );
        let offered = p.shared.lock().observation.controller.unwrap();
        assert_eq!(offered.names().collect::<Vec<_>>(), ["next", "seek"]);
        assert_eq!(p.send_controller(ControllerCommand::Next), None);
        // The session writes one application message at a time, so the second command waits.
        let seek = ControllerCommand::Seek { position_ms: 500 };
        assert_eq!(p.send_controller(seek), Some(seek));
        assert_eq!(
            written(&mut p, &mut peer),
            json!({"type":"client/command","payload":{"controller":{"command":"next"}}})
        );
        assert_eq!(p.send_controller(seek), None);
        assert_eq!(
            written(&mut p, &mut peer)["payload"]["controller"],
            json!({"command":"seek","position_ms":500})
        );
        assert_eq!(p.shared.lock().observation.controller_dropped, 1);
        // A newer state withdrew the command between the request and the send.
        controller_state(
            &mut p,
            &mut peer,
            json!({"supported_commands":[],"volume":100,"muted":false,"repeat":"off","shuffle":false}),
        );
        assert_eq!(p.send_controller(ControllerCommand::Next), None);
        assert_eq!(p.shared.lock().observation.controller_dropped, 2);
        assert!(!p.session.application_pending());
    }
    #[test]
    fn a_withdrawal_before_socket_readiness_cancels_the_waiting_write() {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let (mut p, mut peer) = pump();
        std::thread::sleep(Duration::from_millis(20));
        let now = p.clock.domain.milliseconds();
        let roles = json!(["player@v1", "controller@v1"]);
        activate_through_pump(&mut p, &mut peer, roles, json!(["playback"]), now);
        std::thread::sleep(Duration::from_millis(3));
        controller_state(&mut p, &mut peer, json!({"supported_commands":["next"]}));
        p.shared.admit_controller(ControllerCommand::Next).unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (transport, _remote) = tokio::io::duplex(1);
                let mut socket = WebSocketStream::from_raw_socket(
                    transport,
                    Role::Client,
                    Some(websocket_config()),
                )
                .await;
                Pin::new(&mut socket)
                    .start_send(Message::Pong(vec![1; 32].into()))
                    .unwrap();
                let mut cx = Context::from_waker(std::task::Waker::noop());
                assert!(p.poll_controller_write(&mut socket, &mut cx).is_pending());
                controller_state(&mut p, &mut peer, json!({"supported_commands":[]}));
                assert!(!p.session.application_pending());
                assert_eq!(p.shared.lock().observation.controller_dropped, 1);
                assert_eq!(p.shared.lock().observation.command_entries, 0);
                controller_state(&mut p, &mut peer, json!({"supported_commands":["next"]}));
                assert!(matches!(
                    p.poll_controller_write(&mut socket, &mut cx),
                    Poll::Ready(Ok(None))
                ));
            });
    }
    #[test]
    fn restoring_an_offer_does_not_replay_withdrawn_commands() {
        use ControllerCommand::{Next, Pause, Seek};
        let (mut p, mut peer) = pump();
        std::thread::sleep(Duration::from_millis(20));
        let now = p.clock.domain.milliseconds();
        let both = json!(["player@v1", "controller@v1"]);
        activate_through_pump(&mut p, &mut peer, both, json!(["playback"]), now);
        std::thread::sleep(Duration::from_millis(3));
        let all = json!({"supported_commands":["next","pause","seek"],"seek_max_ms":1000});
        controller_state(&mut p, &mut peer, all.clone());
        let boundary = Seek { position_ms: 500 };
        for command in [Next, boundary, Seek { position_ms: 501 }, Pause] {
            p.shared.admit_controller(command).unwrap();
        }
        controller_state(
            &mut p,
            &mut peer,
            json!({"supported_commands":["pause","seek"],"seek_max_ms":500}),
        );
        controller_state(&mut p, &mut peer, all);
        for expected in [
            json!({"command":"seek","position_ms":500}),
            json!({"command":"pause"}),
        ] {
            let (Command::Controller(command), credit) = p.shared.pop_command_if(|_| true).unwrap()
            else {
                panic!("expected a controller command");
            };
            drop(credit);
            assert_eq!(p.send_controller(command), None);
            assert_eq!(
                written(&mut p, &mut peer)["payload"]["controller"],
                expected
            );
        }
        assert!(p.shared.pop_command_if(|_| true).is_none());
        let state = p.shared.lock();
        assert_eq!(state.observation.controller_dropped, 2);
        assert_eq!(state.observation.command_entries, 0);
    }
    /// The controller role is optional. An unreadable state must never end a connection that plays.
    #[test]
    fn an_unreadable_controller_state_offers_nothing_and_keeps_the_playing_connection() {
        use earph_sendspin::controller::{ControllerCommand, ControllerState};
        let (mut p, mut peer) = pump();
        std::thread::sleep(Duration::from_millis(20));
        let now = p.clock.domain.milliseconds();
        let both = json!(["player@v1", "controller@v1"]);
        activate_through_pump(&mut p, &mut peer, both, json!(["playback"]), now);
        std::thread::sleep(Duration::from_millis(3));
        let now = p.clock.domain.milliseconds();
        let start = json!({"server_transmitted":6000,
            "player":{"codec":"pcm","sample_rate":48000,"channels":2,"bit_depth":16}});
        let events = peer
            .send_json_fragmented(&mut p.session, "stream/start", start, now, 128)
            .unwrap();
        p.events(events).unwrap();
        assert_eq!(p.player_stream_format, Some(StreamFormat::PCM));
        let offer = json!({"supported_commands":["pause"],"volume":100,"muted":false,
            "repeat":"off","shuffle":false});
        for (unreadable, malformed) in [
            // A wrong shape counts as a fault of the server.
            (json!({"supported_commands":"pause"}), 1),
            (json!(7), 2),
            // Older servers clear the state of a removed role with a null. That is no fault.
            (serde_json::Value::Null, 2),
        ] {
            controller_state(&mut p, &mut peer, offer.clone());
            assert_eq!(p.shared.admit_controller(ControllerCommand::Pause), Ok(()));
            controller_state(&mut p, &mut peer, unreadable);
            let observed = p.shared.lock().observation.clone();
            assert_eq!(observed.controller, Some(ControllerState::default()));
            assert_eq!(observed.controller_malformed, malformed);
            assert_eq!(observed.command_entries, 0);
            assert_eq!(observed.terminal, None);
            assert_eq!(
                p.shared.admit_controller(ControllerCommand::Pause),
                Err(DriverError::Admission)
            );
        }
        assert_eq!(p.player_stream_format, Some(StreamFormat::PCM));
        assert!(p.shared.lock().observation.player.unwrap().participating);
    }
    /// The Host admits a playback activation against the paired record of its server.
    /// An activation without playback has no such check, so it never carries commands.
    #[test]
    fn a_controller_role_without_the_playback_activity_takes_no_command() {
        use earph_sendspin::controller::ControllerCommand;
        let (mut p, mut peer) = pump();
        std::thread::sleep(Duration::from_millis(20));
        let now = p.clock.domain.milliseconds();
        activate_through_pump(&mut p, &mut peer, json!(["controller@v1"]), json!([]), now);
        std::thread::sleep(Duration::from_millis(3));
        assert_eq!(p.shared.lock().observation.controller, None);
        let offer = json!({"supported_commands":["pause"],"volume":100,"muted":false,
            "repeat":"off","shuffle":false});
        controller_state(&mut p, &mut peer, offer);
        assert_eq!(p.shared.lock().observation.controller, None);
        assert_eq!(
            p.shared.admit_controller(ControllerCommand::Pause),
            Err(DriverError::Admission)
        );
    }
    /// The server removes a role with an activation that omits it. Its state goes at once.
    #[test]
    fn a_removed_controller_role_discards_the_offer_and_admission_checks_the_offer() {
        use earph_sendspin::controller::ControllerCommand;
        let (mut p, mut peer) = pump();
        std::thread::sleep(Duration::from_millis(20));
        let now = p.clock.domain.milliseconds();
        let both = json!(["player@v1", "controller@v1"]);
        activate_through_pump(&mut p, &mut peer, both, json!(["playback"]), now);
        std::thread::sleep(Duration::from_millis(3));
        controller_state(
            &mut p,
            &mut peer,
            json!({"supported_commands":["pause"],"volume":100,"muted":false,"repeat":"off","shuffle":false}),
        );
        // The caller's admission reads the same offer, and refuses what the server did not list.
        assert_eq!(p.shared.admit_controller(ControllerCommand::Pause), Ok(()));
        assert_eq!(
            p.shared.admit_controller(ControllerCommand::Next),
            Err(DriverError::Admission)
        );
        assert_eq!(p.shared.lock().observation.command_entries, 1);
        let now = p.clock.domain.milliseconds();
        activate_through_pump(
            &mut p,
            &mut peer,
            json!(["player@v1"]),
            json!(["playback"]),
            now,
        );
        std::thread::sleep(Duration::from_millis(3));
        assert!(p.shared.lock().observation.player.unwrap().participating);
        assert_eq!(p.shared.lock().observation.controller, None);
        assert_eq!(
            p.shared.admit_controller(ControllerCommand::Pause),
            Err(DriverError::Admission)
        );
        // A state for a role that is not active changes nothing and stays an ordinary message.
        controller_state(
            &mut p,
            &mut peer,
            json!({"supported_commands":["pause"],"volume":100,"muted":false,"repeat":"off","shuffle":false}),
        );
        assert_eq!(p.shared.lock().observation.controller, None);
        assert_eq!(consumer_kinds(&p), ["server/state"]);
        assert!(p.shared.pop_command_if(|_| true).is_none());
        assert_eq!(p.shared.lock().observation.controller_dropped, 1);
        assert_eq!(p.shared.lock().observation.command_entries, 0);
        p.shared.cancel();
        assert_eq!(
            p.shared.admit_controller(ControllerCommand::Pause),
            Err(DriverError::Cancelled)
        );
    }
}
