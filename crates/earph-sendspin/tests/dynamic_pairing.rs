// ABOUTME: Verifies the roleless one-time code session using a real Noise server.
// ABOUTME: Fences display and protected persistence to one operator-selected connection.
#[path = "support/session_bridge.rs"]
mod bridge;
#[path = "support/session_fixture.rs"]
mod fixture;
#[allow(dead_code)]
#[path = "support/pairing_fixture.rs"]
mod storage;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use earph_sendspin::{noise::SENTINEL, pairing::RecordCatalog, session::*};
use serde_json::json;

fn config() -> SessionConfig {
    SessionConfig {
        private: [9; 32],
        pairing_psk: [7; 32],
        connection_generation: 4,
        hello: json!({"name":"Earph setup","supported_roles":[]}),
        catalog: RecordCatalog::new(5).unwrap(),
        protected: vec![],
        limits: SessionLimits::default(),
    }
}

fn activate(client: &mut ClientSession, peer: &mut fixture::Peer, now: u64) -> Vec<SessionEvent> {
    peer.send_json(client,"server/activate",json!({"activities":["pairing"],"active_roles":[],"pairing":{"method":"dynamic_pairing_code","format":"digits"}}), now).unwrap()
}

#[test]
fn setup_alone_advertises_digits_and_only_after_the_commitment_was_sent() {
    let (mut client, mut peer, hello) = fixture::initial_with_credential(
        ClientSession::new_code_setup(config(), 0, 60_000).unwrap(),
        65519,
        SENTINEL,
        "sn",
    );
    assert_eq!(
        hello["payload"]["supported_pair_methods"]["dynamic_pairing_code"],
        json!({"formats":["digits"],"out_channels":["display"]})
    );
    let admitted = activate(&mut client, &mut peer, 4);
    let effects = client
        .admit(fixture::admission(&admitted), true, 5)
        .unwrap();
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, SessionEvent::ShowPairingCode(..)))
    );
    let init = client.next_write(6).unwrap().unwrap();
    let first = peer.read_json(&init.bytes);
    assert_eq!(first["type"], "client/pair-init");
    assert_eq!(first["payload"]["pairing_index"], 1);
    assert_eq!(
        URL_SAFE_NO_PAD
            .decode(first["payload"]["commit_B"].as_str().unwrap())
            .unwrap()
            .len(),
        32
    );
    client
        .complete_write(init.id, WriteResult::Complete, 6)
        .unwrap();
    let events = peer
        .send_json(
            &mut client,
            "server/pair-init",
            json!({"nonce_A":URL_SAFE_NO_PAD.encode([31;32])}),
            7,
        )
        .unwrap();
    let [SessionEvent::ShowPairingCode(id, digits, expires)] = &events[..] else {
        panic!("no scoped pairing display")
    };
    assert!(digits.as_bytes().iter().all(u8::is_ascii_digit));
    assert_eq!(*expires, 60_000);
    let ended = client.cancel_pairing(8).unwrap();
    assert!(
        ended
            .iter()
            .any(|e| matches!(e,SessionEvent::ClearPairingCode(old) if old==id))
    );
}

#[test]
fn permanent_token_cannot_enroll_a_server_in_code_setup() {
    let mut client = ClientSession::new_code_setup(config(), 0, 300_000).unwrap();
    assert!(fixture::begin_handshake(&mut client, [7; 32], "pr").is_err());
    assert_eq!(client.phase(), SessionPhase::Closed);
    assert!(client.next_write(2).unwrap().is_none());
    let (mut client, mut peer, hello) = fixture::initial_with_credential(
        ClientSession::new_code_setup(config(), 0, 300_000).unwrap(),
        65519,
        SENTINEL,
        "sn",
    );
    assert_eq!(
        hello["payload"]["supported_pair_methods"]["pairing_psk"],
        json!({})
    );
    let events = peer
        .send_json(
            &mut client,
            "server/activate",
            json!({"activities":["pairing"],"pairing":{"method":"pairing_psk"}}),
            4,
        )
        .unwrap();
    assert!(events.is_empty());
    let refusal = client.next_write(5).unwrap().unwrap();
    assert_eq!(
        peer.read_json(&refusal.bytes)["payload"]["reason"],
        "method_not_supported"
    );
    assert!(client.catalog().records().is_empty());
}

#[test]
fn absolute_expiry_clears_the_display_and_requires_a_new_local_setup() {
    let (mut client, mut peer, _) = fixture::initial_with_credential(
        ClientSession::new_code_setup(config(), 0, 180_000).unwrap(),
        65519,
        SENTINEL,
        "sn",
    );
    let events = activate(&mut client, &mut peer, 4);
    client.admit(fixture::admission(&events), true, 5).unwrap();
    let init = client.next_write(10).unwrap().unwrap();
    peer.read_json(&init.bytes);
    client
        .complete_write(init.id, WriteResult::Complete, 10)
        .unwrap();
    let events = peer
        .send_json(
            &mut client,
            "server/pair-init",
            json!({"nonce_A":URL_SAFE_NO_PAD.encode([53;32])}),
            11,
        )
        .unwrap();
    let [SessionEvent::ShowPairingCode(id, _, 120_000)] = &events[..] else {
        panic!("wrong window")
    };
    assert!(client.tick(119_999).unwrap().is_empty());
    let expired = client.tick(120_000).unwrap();
    assert!(matches!(&expired[..],[SessionEvent::ClearPairingCode(old)] if old==id));
    let abort = client.next_write(120_001).unwrap().unwrap();
    assert_eq!(
        peer.read_json(&abort.bytes)["payload"]["reason"],
        "attempt_timeout"
    );
    client
        .complete_write(abort.id, WriteResult::Complete, 120_001)
        .unwrap();
    assert!(activate(&mut client, &mut peer, 120_002).is_empty());
    let refusal = client.next_write(120_002).unwrap().unwrap();
    assert_eq!(
        peer.read_json(&refusal.bytes)["payload"]["reason"],
        "method_not_supported"
    );
    assert!(client.catalog().records().is_empty());
}

/// The reference server reads the code from a private pipe, as an operator would type it.
#[test]
#[ignore = "requires EARPH_SENDSPIN_PEER pointing to the pinned aiosendspin 10.2.1 Python launcher"]
fn reference_server_confirms_code_then_proves_the_committed_key_on_the_new_channel() {
    use sha2::{Digest, Sha256};
    for correct in [false, true] {
        let (mut client, mut peer, _) = fixture::initial_with_credential(
            ClientSession::new_code_setup(config(), 0, 60_000).unwrap(),
            65519,
            SENTINEL,
            "sn",
        );
        let mut server = bridge::Bridge::with_script(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/dynamic_code_peer.py"
        ));
        let admission = activate(&mut client, &mut peer, 4);
        client
            .admit(fixture::admission(&admission), true, 5)
            .unwrap();
        let write = client.next_write(5).unwrap().unwrap();
        let init = peer.read_json(&write.bytes);
        let commit = URL_SAFE_NO_PAD
            .decode(init["payload"]["commit_B"].as_str().unwrap())
            .unwrap();
        server.send(
            json!({"correct":correct,"commitment":commit,"handshake":peer.hash,"index":init["payload"]["pairing_index"]}),
        );
        client
            .complete_write(write.id, WriteResult::Complete, 5)
            .unwrap();
        let nonce: Vec<u8> = serde_json::from_value(server.read()["nonce_a"].take()).unwrap();
        let show = peer
            .send_json(
                &mut client,
                "server/pair-init",
                json!({"nonce_A":URL_SAFE_NO_PAD.encode(nonce)}),
                6,
            )
            .unwrap();
        let [SessionEvent::ShowPairingCode(id, digits, 60_000)] = &show[..] else {
            panic!("expected a code")
        };
        let id = *id;
        server.send(json!({"digits":std::str::from_utf8(digits.as_bytes()).unwrap()}));
        drop(show);
        let mut auth = server.read();
        assert_eq!(auth["type"], "server/pair-auth");
        peer.send_json(&mut client, "server/pair-auth", auth["payload"].take(), 7)
            .unwrap();
        let write = client.next_write(7).unwrap().unwrap();
        server.send(peer.read_json(&write.bytes));
        client
            .complete_write(write.id, WriteResult::Complete, 7)
            .unwrap();
        let mut proof = server.read();
        assert_eq!(proof["type"], "server/pair-confirm");
        let effects = peer
            .send_json(
                &mut client,
                "server/pair-confirm",
                proof["payload"].take(),
                8,
            )
            .unwrap();
        assert!(matches!(&effects[..],[SessionEvent::ClearPairingCode(old)] if *old==id));
        let write = client.next_write(8).unwrap().unwrap();
        let confirm = peer.read_json(&write.bytes);
        let after_write = client
            .complete_write(write.id, WriteResult::Complete, 8)
            .unwrap();
        if !correct {
            assert!(
                matches!(&after_write[..], [SessionEvent::PairingCodeAborted(old)] if *old==id)
            );
            assert_eq!(client.phase(), SessionPhase::Active);
            assert_eq!(confirm["type"], "pair/abort");
            assert_eq!(confirm["payload"]["reason"], "pairing_code_mismatch");
            server.send(json!({"aborted":true}));
            server.finish();
            assert!(activate(&mut client, &mut peer, 9).is_empty());
            assert!(client.catalog().records().is_empty());
            continue;
        }
        assert!(after_write.is_empty());
        assert_eq!(confirm["type"], "client/pair-confirm");
        let finalize = client.next_write(9).unwrap().unwrap();
        let final_msg = peer.read_json(&finalize.bytes);
        assert_eq!(final_msg["type"], "client/pair-finalize");
        let keys = final_msg["payload"].as_object().unwrap();
        assert!(keys.len() == 1 && keys.contains_key("wrapped_psk"));
        assert!(
            matches!(&client.cancel_pairing(9).unwrap()[..],[SessionEvent::Finishing(old)] if *old==id)
        );
        server.send(
            json!({"client_kc":confirm["payload"]["client_kc"],"wrapped_nonce":confirm["payload"]["wrapped_nonce_B"],"wrapped_psk":final_msg["payload"]["wrapped_psk"]}),
        );
        let digest: Vec<u8> = serde_json::from_value(server.read()["psk_digest"].take()).unwrap();
        server.finish();
        client
            .complete_write(finalize.id, WriteResult::Complete, 9)
            .unwrap();
        assert!(client.catalog().records().is_empty());
        let persist = peer
            .send_json(&mut client, "server/pair-finalize", json!({}), 10)
            .unwrap();
        let [SessionEvent::CommitRecord(applied, update)] = &persist[..] else {
            panic!("missing durable commit")
        };
        assert_eq!(*applied, id);
        let [record] = update.replacement.records() else {
            panic!("unexpected number of records")
        };
        assert!(record.server_public == peer.public);
        assert!(Sha256::digest(record.psk).as_slice() == digest);
        assert!(client.catalog().records().is_empty());
        assert!(
            matches!(&client.cancel_pairing(10).unwrap()[..],[SessionEvent::Finishing(old)] if *old==id)
        );
        let store = storage::FixtureStore::allocate("one-time-code");
        store.commit(update);
        assert_eq!(
            storage::FixtureStore::open(store.directory()).read(),
            update.replacement
        );
        client.commit_succeeded(id, 11).unwrap();
        assert_eq!(client.catalog().records().len(), 1);
        let (new_keys, payload) = peer.rotation(record.psk, "lt", None);
        peer.send_json(&mut client, "noise/handshake", payload, 12)
            .unwrap();
        let write = client.next_write(12).unwrap().unwrap();
        let reply = peer.read_json(&write.bytes);
        assert_eq!(reply["type"], "noise/handshake");
        peer.install(new_keys, &reply);
        client
            .complete_write(write.id, WriteResult::Complete, 12)
            .unwrap();
        let admission = peer
            .send_json(
                &mut client,
                "server/activate",
                json!({"activities":[],"active_roles":[]}),
                13,
            )
            .unwrap();
        let [SessionEvent::Admission(proposal)] = &admission[..] else {
            panic!("missing long-term activation")
        };
        let binding = proposal.paired_identity().unwrap();
        assert!(
            binding.server_public() == peer.public && binding.credential_id() == record.psk_id()
        );
        let effects = client.admit(proposal.id(), true, 13).unwrap();
        assert!(matches!(&effects[..], [SessionEvent::Activated(_)]));
    }
}

#[test]
fn application_cannot_issue_code_frames_outside_the_session_reducer() {
    for kind in [
        "client/pair-auth",
        "client/pair-confirm",
        "client/pair-retry",
        "client/pair-pending",
    ] {
        let (mut client, mut peer) = fixture::initial();
        let proposed = peer
            .send_json(&mut client, "server/activate", json!({"activities":[]}), 4)
            .unwrap();
        client
            .admit(fixture::admission(&proposed), true, 5)
            .unwrap();
        let rejection = client
            .send(ApplicationMessage::json(kind, json!({})), 6)
            .unwrap_err();
        assert_eq!(rejection.error, SessionError::Protocol);
        assert!(client.next_write(6).unwrap().is_none());
    }
}

#[test]
fn setup_refuses_player_roles_and_playback_activity() {
    let mut invalid = config();
    invalid.hello["supported_roles"] = json!(["player@v1"]);
    assert!(ClientSession::new_code_setup(invalid, 0, 500).is_err());
    assert!(ClientSession::new_code_setup(config(), 5, 5).is_err());
    let (mut client, mut peer, _) = fixture::initial_with_credential(
        ClientSession::new_code_setup(config(), 0, 500).unwrap(),
        65519,
        SENTINEL,
        "sn",
    );
    let responses = peer
        .send_json(
            &mut client,
            "server/activate",
            json!({"activities":["playback"],"active_roles":[]}),
            4,
        )
        .unwrap();
    assert!(responses.is_empty());
    let goodbye = client.next_write(4).unwrap().unwrap();
    assert_eq!(peer.read_json(&goodbye.bytes)["type"], "client/goodbye");
}

#[test]
fn server_cancellation_and_withdrawal_end_a_displayed_code_on_an_open_socket() {
    for kind in ["pair/abort", "server/activate"] {
        let (mut client, mut peer, _) = fixture::initial_with_credential(
            ClientSession::new_code_setup(config(), 0, 60_000).unwrap(),
            65519,
            SENTINEL,
            "sn",
        );
        let proposed = activate(&mut client, &mut peer, 4);
        client
            .admit(fixture::admission(&proposed), true, 5)
            .unwrap();
        let write = client.next_write(5).unwrap().unwrap();
        peer.read_json(&write.bytes);
        client
            .complete_write(write.id, WriteResult::Complete, 5)
            .unwrap();
        let show = peer
            .send_json(
                &mut client,
                "server/pair-init",
                json!({"nonce_A":URL_SAFE_NO_PAD.encode([11;32])}),
                6,
            )
            .unwrap();
        let [SessionEvent::ShowPairingCode(id, _, _)] = &show[..] else {
            panic!("missing code")
        };
        let payload = if kind == "pair/abort" {
            json!({"reason":"user_cancelled"})
        } else {
            json!({"activities":[],"active_roles":[]})
        };
        let events = peer.send_json(&mut client, kind, payload, 7).unwrap();
        assert!(
            events
                .iter()
                .any(|e| matches!(e,SessionEvent::ClearPairingCode(old) if old==id))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e,SessionEvent::PairingCodeAborted(old) if old==id))
        );
        assert!(client.next_write(7).unwrap().is_none());
        assert!(client.catalog().records().is_empty());
    }
}

#[test]
fn rotation_retires_an_unsent_local_abort_without_waiting_for_the_old_channel() {
    let (mut client, mut peer, _) = fixture::initial_with_credential(
        ClientSession::new_code_setup(config(), 0, 60_000).unwrap(),
        65519,
        SENTINEL,
        "sn",
    );
    let proposed = activate(&mut client, &mut peer, 4);
    client
        .admit(fixture::admission(&proposed), true, 5)
        .unwrap();
    client.cancel_pairing(6).unwrap();
    let (_, rotation) = peer.rotation(SENTINEL, "sn", None);
    let effects = peer
        .send_json(&mut client, "noise/handshake", rotation, 7)
        .unwrap();
    assert!(matches!(
        &effects[..],
        [SessionEvent::PairingCodeAborted(_)]
    ));
    let reply = client.next_write(7).unwrap().unwrap();
    assert_eq!(peer.read_json(&reply.bytes)["type"], "noise/handshake");
}
