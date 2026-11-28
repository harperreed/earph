// ABOUTME: Checks the dynamic digits client's public state transitions and native randomness.
// ABOUTME: Exercises the pinned Python server's CPace, confirmation and sealed fields.
use earph_sendspin::dynamic_code::{CodeCommitment, CodeError};

#[test]
fn new_attempts_use_independent_commitments_and_reject_invalid_context_and_shares() {
    assert!(matches!(
        CodeCommitment::new([1; 32], 0),
        Err(CodeError::InvalidContext)
    ));
    let first = CodeCommitment::new([1; 32], 1).unwrap();
    let second = CodeCommitment::new([1; 32], 1).unwrap();
    assert_ne!(first.commitment(), second.commitment());
    let code = first.open([2; 32]);
    assert!(code.digits().iter().all(u8::is_ascii_digit));
    assert!(matches!(
        code.respond(0, [9; 32]),
        Err(CodeError::InvalidContext)
    ));
    assert!(matches!(
        code.respond(1, [0; 32]),
        Err(CodeError::InvalidShare)
    ));
}

#[test]
#[ignore = "requires EARPH_SENDSPIN_PEER pointing to the pinned aiosendspin 10.2.1 Python launcher"]
fn actual_server_authenticates_the_right_code_and_refuses_wrong_or_cancelled_attempts() {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, Command, Stdio};

    struct Peer(Child);
    impl Drop for Peer {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let launcher = std::env::var_os("EARPH_SENDSPIN_PEER").unwrap();
    for (correct, cancelled) in [(true, false), (false, false), (true, true)] {
        let mut peer = Peer(
            Command::new(&launcher)
                .arg(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/support/dynamic_code_peer.py"
                ))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut input = peer.0.stdin.take().unwrap();
        let mut output = BufReader::new(peer.0.stdout.take().unwrap());
        let mut send = |value: Value| {
            writeln!(&mut input, "{value}").unwrap();
            input.flush().unwrap();
        };
        let mut receive = || -> Value {
            let mut line = String::new();
            assert!(
                output.read_line(&mut line).unwrap() > 0,
                "Python peer exited"
            );
            serde_json::from_str(&line).unwrap()
        };
        let handshake = std::array::from_fn(|i| i as u8);
        let committed = CodeCommitment::new(handshake, 3).unwrap();
        send(json!({"commitment":committed.commitment(),"correct":correct,"cancelled":cancelled}));
        let attempt = committed.open(serde_json::from_value(receive()["nonce_a"].take()).unwrap());
        send(json!({"digits":std::str::from_utf8(attempt.digits()).unwrap()}));
        let ya = receive();
        assert_eq!(ya["type"], "server/pair-auth");
        let share = URL_SAFE_NO_PAD
            .decode(ya["payload"]["pake_msg_1"].as_str().unwrap())
            .unwrap();
        let share: [u8; 32] = share.try_into().unwrap();
        let pending = attempt.respond(1, share).unwrap();
        send(
            json!({"type":"client/pair-auth","payload":{"pake_msg_2":URL_SAFE_NO_PAD.encode(pending.client_share())}}),
        );
        let tag = receive();
        assert_eq!(tag["type"], "server/pair-confirm");
        let tag = URL_SAFE_NO_PAD
            .decode(tag["payload"]["server_kc"].as_str().unwrap())
            .unwrap();
        let tag: [u8; 64] = tag.try_into().unwrap();
        let verified = if cancelled {
            drop(pending);
            drop(attempt);
            let replacement = CodeCommitment::new(handshake, 4).unwrap().open([2; 32]);
            replacement.respond(1, share).unwrap().verify(tag)
        } else {
            pending.verify(tag)
        };
        if correct && !cancelled {
            let result = verified.unwrap();
            send(
                json!({"client_kc":URL_SAFE_NO_PAD.encode(result.client_tag),
                "wrapped_nonce":URL_SAFE_NO_PAD.encode(result.wrapped_nonce),
                "wrapped_psk":URL_SAFE_NO_PAD.encode(result.wrapped_psk)}),
            );
            let observed: [u8; 32] =
                serde_json::from_value(receive()["psk_digest"].take()).unwrap();
            assert_eq!(
                observed.as_slice(),
                Sha256::digest(&result.long_term_psk[..]).as_slice()
            );
        } else {
            assert!(matches!(verified, Err(CodeError::ConfirmationFailed)));
            send(json!({"aborted":true}));
        }
        assert!(peer.0.wait().unwrap().success());
    }
}

/// draft-irtf-cfrg-cpace-21, Appendix B.1.1–B.1.5 (CPace25519).
#[test]
fn linked_cpace_matches_the_published_responder_vector() {
    use syncspin_core::pairing::pake;

    fn vector<const N: usize>(hex: &str) -> [u8; N] {
        assert_eq!(hex.len(), N * 2);
        std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
    }
    let sid = vector::<16>("7e4b4791d6a8ef019b936c79fb7f2c57");
    let generator = pake::generator(b"Password", b"\x0bA_initiator\x0bB_responder", &sid);
    assert_eq!(
        generator,
        vector("d04bf6d41f6a289632a2e929fa29bebd51092512a7829fdde7d314b62f05a73f")
    );
    let scalar = vector("848b0779ff415f0af4ea14df9dd1d3c29ac41d836c7808896c4eba19c51ac40a");
    let ya = vector("1d13c89278cdadd826f6d8d7f887701430f8380ddc17611cdd6dc989ce0c9f32");
    let yb = pake::public_share(&scalar, &generator).unwrap();
    assert_eq!(
        yb,
        vector("248cccf6d5cdc3646f0ad593f9e6cef4e69d4945f8372e623512ecea32185623")
    );
    let shared = pake::scalar_mult_vfy(&scalar, &ya).unwrap();
    assert_eq!(
        shared,
        vector("5b067effbdc0b2a0e1d907b21ebb25cfedb96a852179a847c37e43ee71322c6b")
    );
    let transcript = pake::transcript_ir(&ya, b"ADa", &yb, b"ADb");
    assert_eq!(
        pake::intermediate_session_key(&sid, &shared, &transcript),
        vector(concat!(
            "6e19b875f7a561d6b3ca3dbb9ef42ac55de3e717881018204b8922b4d5e53bb2",
            "aa82c300bea7b65d2b671da71922ddf6472301b79bc270adfa8bf413285f2263"
        ))
    );
}
