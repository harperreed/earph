// ABOUTME: Drives the player bridge against a private owner through its real pipes.
// ABOUTME: Checks file admission, guarded transport and quit on input closure.
mod common;
use common::process::ProcessOwner;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[test]
fn files_and_transport_use_the_attached_owner() {
    let mut owner = ProcessOwner::start();
    let mut child = Command::new(env!("CARGO_BIN_EXE_earph-player-bridge"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut request = |action: Value| {
        writeln!(input, "{action}").unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut snap =
        request(json!({"version":1,"kind":"attach","runtime":owner.runtime.to_str().unwrap()}));
    while snap["flags"]["queue_edit_available"] != true {
        assert!(Instant::now() < deadline, "{snap}");
        std::thread::sleep(Duration::from_millis(10));
        snap = request(Value::Null);
    }
    let wav = owner.runtime.join("silence.wav");
    std::fs::write(&wav, b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0data\x02\0\0\0\0\0").unwrap();
    snap = request(
        json!({"version":1,"kind":"queue_edit","basis_token":snap["queue_basis_token"],"command":{"method":"queue.append","path":wav}}),
    );
    while snap["queue"]["entries"][0]["path"] != wav.to_str().unwrap()
        || snap["flags"]["queue_edit_available"] != true
    {
        assert!(Instant::now() < deadline, "{snap}");
        std::thread::sleep(Duration::from_millis(10));
        snap = request(Value::Null);
    }
    snap = request(
        json!({"version":1,"kind":"play_local","basis_token":snap["basis_token"],"takeover":false,"entry_id":snap["queue"]["entries"][0]["id"]}),
    );
    assert!(
        snap["error"]
            .as_str()
            .unwrap()
            .contains("approve an output")
    );
    assert!(snap["state"]["session_id"].is_null());
    drop(input);
    assert!(child.wait().unwrap().success());
    assert!(owner.child.wait().unwrap().success());
}
