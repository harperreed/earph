// ABOUTME: Qualifies both real network adapters using the standalone owner, SOAP, authenticated Sendspin, and captured PCM.
// ABOUTME: Run the explicit qualification mode on an isolated private network using generated FLAC and file-over-null output.
use super::*;
use earph_network::upnp::Service;
use std::{
    io::Write,
    net::{Ipv4Addr, SocketAddrV4, TcpStream},
    path::Path,
    sync::mpsc,
};

const HTTP_FRAMES: usize = 196608;

fn http_samples() -> Vec<u8> {
    let mut bits = 239_u32;
    (0..HTTP_FRAMES)
        .flat_map(|_| {
            bits = bits.wrapping_mul(1664525).wrapping_add(1013904223);
            let sample = (1000 + ((bits >> 12) % 20000) as u16).to_le_bytes();
            [sample[0], sample[1], sample[0], sample[1]]
        })
        .collect()
}

pub(super) fn media(arguments: &[String]) {
    let [output] = arguments else {
        panic!("handoff-media RAW_PCM_PATH");
    };
    fs::write(output, http_samples()).unwrap();
}

fn soap(address: SocketAddrV4, service: Service, method: &str, arguments: &str) {
    let response = soap_reply(address, service, method, arguments);
    assert!(response.starts_with("HTTP/1.1 200"), "{method}: {response}");
}

fn soap_reply(address: SocketAddrV4, service: Service, method: &str, arguments: &str) -> String {
    let ns = service.namespace();
    let body = format!(
        r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:{method} xmlns:u="{ns}"><InstanceID>0</InstanceID>{arguments}</u:{method}></s:Body></s:Envelope>"#
    );
    let mut socket = TcpStream::connect_timeout(&address.into(), DEADLINE).unwrap();
    socket.set_read_timeout(Some(DEADLINE)).unwrap();
    write!(socket, "POST /upnp/{}/control HTTP/1.1\r\nHost: {address}\r\nContent-Type: text/xml; charset=utf-8\r\nSOAPACTION: \"{ns}#{method}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",service.slug(),body.len()).unwrap();
    let mut response = String::new();
    socket.read_to_string(&mut response).unwrap();
    response
}

/// Keeps the final part of an actual HTTP response available for delivery after a takeover.
struct Media {
    uri: String,
    tail: mpsc::Receiver<(TcpStream, Vec<u8>)>,
    thread: JoinHandle<()>,
}
impl Media {
    fn start(ip: Ipv4Addr, body: Vec<u8>, hold: bool) -> Self {
        let listener = TcpListener::bind((ip, 0)).unwrap();
        let uri = format!("http://{}/tagged.flac", listener.local_addr().unwrap());
        let (send, tail) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(DEADLINE)).unwrap();
            stream.set_write_timeout(Some(DEADLINE)).unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                assert!(header.len() < 8192);
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                header.push(byte[0]);
            }
            assert!(header.starts_with(b"GET /tagged.flac "));
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: audio/flac\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
            let split = if hold { body.len() / 2 } else { body.len() };
            stream.write_all(&body[..split]).unwrap();
            send.send((stream, body[split..].to_vec())).unwrap();
        });
        Self { uri, tail, thread }
    }
    fn finish(self) -> (usize, bool) {
        let (mut stream, bytes) = self.tail.recv_timeout(DEADLINE).unwrap();
        self.thread.join().unwrap();
        match stream.write_all(&bytes) {
            Ok(()) => (bytes.len(), true),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                ) =>
            {
                (bytes.len(), false)
            }
            Err(error) => panic!("failed to deliver HTTP tail: {error}"),
        }
    }
}

fn authorize(bench: &Bench, ip: Ipv4Addr, uri: &str) -> SocketAddrV4 {
    let origin = uri.strip_suffix("/tagged.flac").unwrap();
    bench.apply(json!({"method":"sources.grants.replace","expected_generation":0,"lifetime_ms":60000,"grants":{"origins":[{"origin":origin,"pins":[ip],"roots_der":[]}]}}));
    let state = bench.state();
    let format = json!({"domain":"pcm","sample_rate_hz":48000,"channels":"stereo","precision":"float64","max_quantum_frames":512});
    let graph = json!({"schema_version":1,"output":"out","nodes":[{"id":"in","kind":{"kind":"input"},"format":format},{"id":"out","kind":{"kind":"output"},"format":format}],"edges":[{"from":"in","to":"out","from_port":0,"to_port":0}]});
    bench.apply(json!({"method":"renderer.grants.replace","expected_generation":0,"lifetime_ms":60000,"grants":{"controllers":[{"id":"private-controller","peers":[ip],"rights":["stage","transport","rendering_control","takeover"],"playback":{"intent":{"graph":graph,"processing":{"kind":"float64","quantization":"round_ties_away_saturate_no_dither"}},"output":state["output"],"expected_device_epoch":state["device_epoch"]}}]}}));
    let renderer = bench.query("renderer.get");
    assert_eq!(renderer["enabled"], true);
    renderer["listener"]["address"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

fn stage(bench: &Bench, renderer: SocketAddrV4, uri: &str) {
    let before = bench.state();
    let body =
        format!("<CurrentURI>{uri}</CurrentURI><CurrentURIMetaData>handoff</CurrentURIMetaData>");
    soap(renderer, Service::AvTransport, "SetAVTransportURI", &body);
    let after = bench.state();
    for key in ["owner_id", "session_id", "source", "epochs"] {
        assert_eq!(before[key], after[key], "metadata changed {key}");
    }
}

fn play_http(bench: &Bench, renderer: SocketAddrV4) -> Value {
    soap(renderer, Service::AvTransport, "Play", "<Speed>1</Speed>");
    bench.wait("SOAP Play owns the HTTP session", |b| {
        b.state()["source"] == "http_flac"
    });
    bench.state()
}

fn unmute_http(bench: &Bench, renderer: SocketAddrV4, dir: &Path) {
    let deadline = Instant::now() + DEADLINE;
    while !bench.state()["network_playback"]["processing"].is_object() {
        if Instant::now() >= deadline {
            for method in [
                "state.get",
                "graph.inspect",
                "renderer.get",
                "sources.get",
                "sources.sendspin.get",
            ] {
                write_json(dir, method, &bench.query(method));
            }
            write_json(
                dir,
                "events",
                &bench.query_with(json!({"method":"events.get","cursor":null})),
            );
            panic!("renderer processing never became ready; see the recorded owner replies");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    soap(
        renderer,
        Service::RenderingControl,
        "SetMute",
        "<Channel>Master</Channel><DesiredMute>0</DesiredMute>",
    );
}

fn write_json(dir: &Path, name: &str, value: &Value) {
    fs::write(
        dir.join(format!("{name}.json")),
        serde_json::to_vec_pretty(value).unwrap(),
    )
    .unwrap();
}

fn check_fence(bench: &Bench, old: &Value, new: &Value) {
    assert_eq!(old["owner_id"], new["owner_id"]);
    assert_ne!(old["session_id"], new["session_id"]);
    assert!(
        new["epochs"]["session"].as_u64().unwrap() > old["epochs"]["session"].as_u64().unwrap()
    );
    let result = bench.command(
        json!({"method":"sessions.stop"}),
        Some(old["session_id"].as_str().unwrap()),
    );
    assert_eq!(result["error"]["code"], "STALE_SESSION", "{result}");
    assert_eq!(bench.state()["session_id"], new["session_id"]);
}

/// Compare the symmetric-channel source and the complementary-channel source independently.
fn compare(capture: &[u8], direction: &str) -> Value {
    let (symmetric_key, complementary_key) = match direction {
        "http-first" | "sendspin-first" => ("http_frames", "sendspin_frames"),
        "http-to-local" | "local-to-http" => ("http_frames", "local_frames"),
        "local-to-sendspin" | "sendspin-to-local" => ("local_frames", "sendspin_frames"),
        _ => unreachable!(),
    };
    let symmetric_first = matches!(
        direction,
        "http-first" | "http-to-local" | "local-to-sendspin"
    );
    let kinds = classify(capture);
    let symmetric = frames_of(capture, &kinds, Frame::Local);
    let stream = frames_of(capture, &kinds, Frame::Stream);
    let mut original = http_samples();
    if symmetric_key == "local_frames" {
        original.truncate(PATTERN_FRAMES * 4);
    }
    assert!(!symmetric.is_empty());
    if symmetric_first {
        assert!(
            symmetric.len() < original.len() && original.starts_with(&symmetric),
            "symmetric source prefix mismatch: {} bytes",
            symmetric.len()
        );
    } else {
        assert!(
            symmetric == original,
            "symmetric output mismatch: {} bytes",
            symmetric.len()
        );
    }
    let wave = pattern();
    if direction == "local-to-http" {
        assert!(
            !stream.is_empty() && stream.len() < wave.len() && wave.starts_with(&stream),
            "outgoing WAV prefix mismatch"
        );
    } else {
        assert!(
            stream == wave,
            "tagged output mismatch: {} bytes",
            stream.len()
        );
    }
    assert!(!kinds.contains(&Frame::Retired));
    let (old, new) = if symmetric_first {
        (Frame::Local, Frame::Stream)
    } else {
        (Frame::Stream, Frame::Local)
    };
    let first_new = kinds.iter().position(|kind| *kind == new).unwrap();
    assert!(!kinds[first_new..].contains(&old));
    json!({"captured_frames":kinds.len(),(symmetric_key):symmetric.len()/4,(complementary_key):stream.len()/4,"first_replacement_frame":first_new,"retired_tags":0,"old_frames_after_fresh":0,"different_samples_in_compared_frames":0})
}

fn start_http_output(bench: &Bench, renderer: SocketAddrV4, uri: &str, dir: &Path) {
    stage(bench, renderer, uri);
    play_http(bench, renderer);
    unmute_http(bench, renderer, dir);
    bench.wait("HTTP frames reached the output", |b| {
        b.state()["network_playback"]["source_position_frames"]
            .as_u64()
            .unwrap_or(0)
            >= 4096
    });
}

fn retire_file(gate: &Gate, path: &Path) -> Value {
    // Replace the far tail on the same inode while the outgoing native write is still held.
    // The WAV header and file length stay exact. The tag cannot match either source.
    use std::os::unix::fs::FileExt;
    const TAG_START_FRAME: usize = 36000;
    let tag = retired_pattern((PATTERN_FRAMES - TAG_START_FRAME) as u16);
    let held = gate.held_bytes();
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .write_all_at(&tag, (44 + 4 * TAG_START_FRAME) as u64)
        .unwrap();
    json!({"old_output_bytes_held_at_takeover":held,"retired_file_tail_start_frame":TAG_START_FRAME,"retired_file_frames_written_after_takeover":tag.len()/4})
}

fn retire_peer(mut peer: peer::PlayerPeer, due: i64, tag: &[u8]) -> Value {
    use tokio_tungstenite::tungstenite::{Error as PeerError, error::ProtocolError};
    let accepted = match peer.try_send_chunk(due + 25_000, tag) {
        Ok(()) => true,
        Err(
            PeerError::ConnectionClosed
            | PeerError::AlreadyClosed
            | PeerError::Protocol(ProtocolError::SendAfterClosing),
        ) => false,
        Err(PeerError::Io(error))
            if matches!(
                error.kind(),
                std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::NotConnected
            ) =>
        {
            false
        }
        Err(error) => panic!("unexpected retired Sendspin write error: {error}"),
    };
    let goodbye = peer.serve_to_close("retired source closes after takeover");
    assert_eq!(goodbye, Some(json!({"reason":"user_request"})));
    json!({"retired_frames_scheduled_before_takeover":CHUNK_FRAMES,"retired_frames_attempted_after_takeover":CHUNK_FRAMES,"retired_transport_accepted_write":accepted,"goodbye":goodbye})
}

fn local_handoff(
    bench: &Bench,
    renderer: SocketAddrV4,
    media: Media,
    http_first: bool,
    dir: &Path,
) -> (Value, Value, Value) {
    let path = bench.queue_wave(&pattern());
    let old;
    let new;
    let late;
    if http_first {
        start_http_output(bench, renderer, &media.uri, dir);
        old = bench.state();
        let refused = bench.start_local("replacement-file", false);
        assert_eq!(refused["error"]["code"], "SOURCE_BUSY", "{refused}");
        assert_eq!(bench.state()["session_id"], old["session_id"]);
        let started = bench.start_local("replacement-file", true);
        assert_eq!(started["status"], "accepted", "{started}");
        new = bench.state();
        assert_eq!(new["source"], "local_file");
        check_fence(bench, &old, &new);
        let (bytes, accepted) = media.finish();
        assert!(bytes > 0);
        let pause = soap_reply(renderer, Service::AvTransport, "Pause", "");
        assert!(
            pause.starts_with("HTTP/1.1 500") && pause.contains("<errorCode>701</errorCode>"),
            "{pause}"
        );
        assert_eq!(bench.state()["session_id"], new["session_id"]);
        late = json!({"http_tail_bytes_attempted_after_takeover":bytes,"retired_transport_accepted_write":accepted,"retired_soap_pause_fault":701});
        write_json(dir, "handoff", &json!({"old":old,"new":new,"late":late}));
        bench.play_local();
    } else {
        assert_eq!(
            bench.start_local("outgoing-file", false)["status"],
            "accepted"
        );
        bench.play_local();
        let gate = bench.gate.as_ref().unwrap();
        bench.wait("local frames fill the held output", |_| {
            gate.held_bytes() >= 32768
        });
        old = bench.state();
        assert_eq!(old["transport"], "playing");
        stage(bench, renderer, &media.uri);
        new = play_http(bench, renderer);
        check_fence(bench, &old, &new);
        late = retire_file(gate, &path);
        write_json(dir, "handoff", &json!({"old":old,"new":new,"late":late}));
        gate.open();
        media.finish();
        unmute_http(bench, renderer, dir);
    }
    bench.wait("replacement reached EOF", |b| {
        b.state()["transport"] == "idle"
    });
    (old, new, late)
}

pub(super) fn run(arguments: &[String]) {
    let [owner, ip, flac, direction, output] = arguments else {
        panic!(
            "dual-handoff OWNER PRIVATE_IPV4 FLAC (http-first|sendspin-first|local-to-http|http-to-local|local-to-sendspin|sendspin-to-local) RESULT_DIRECTORY"
        );
    };
    let ip: Ipv4Addr = ip.parse().unwrap();
    assert!(ip.is_private(), "select the isolated fixture address");
    if matches!(
        direction.as_str(),
        "local-to-sendspin" | "sendspin-to-local"
    ) {
        local_sendspin(Path::new(owner), ip, direction, Path::new(output));
        return;
    }
    let local = matches!(direction.as_str(), "http-to-local" | "local-to-http");
    let http_first = match direction.as_str() {
        "http-first" | "http-to-local" => true,
        "sendspin-first" | "local-to-http" => false,
        _ => panic!("unknown direction"),
    };
    let media = Media::start(ip, fs::read(flac).unwrap(), http_first);
    let bench = Bench::spawn(
        server_public(),
        Some(direction != "local-to-http"),
        ip.into(),
        Some(Path::new(owner)),
    );
    let renderer = authorize(&bench, ip, &media.uri);
    let dir = Path::new(output);
    fs::create_dir(dir).unwrap();
    let preview = bench.query("diagnostics.preview");
    let bundle: Value = serde_json::from_str(preview["report"]["bytes"].as_str().unwrap()).unwrap();
    let old;
    let new;
    let late;
    if local {
        (old, new, late) = local_handoff(&bench, renderer, media, http_first, dir);
    } else if http_first {
        start_http_output(&bench, renderer, &media.uri, dir);
        old = bench.state();
        let failed = bench.start("replacement-player");
        assert_eq!(failed["error"]["code"], "SOURCE_BUSY", "{failed}");
        let retained = bench.state();
        for field in ["owner_id", "session_id", "epochs", "source", "muted"] {
            assert_eq!(retained[field], old[field], "refused start changed {field}");
        }
        assert!(bench.query("graph.inspect")["active"].is_object());
        assert!(bench.query("graph.inspect")["configured"].is_null());
        let explicit = bench.takeover("replacement-player");
        write_json(dir, "sendspin-takeover", &explicit);
        write_json(dir, "outgoing-state", &old);
        write_json(dir, "outgoing-graph", &bench.query("graph.inspect"));
        assert_eq!(explicit["status"], "accepted", "{explicit}");
        new = bench.state();
        assert_eq!(new["source"], "sendspin");
        check_fence(&bench, &old, &new);
        let (bytes, accepted) = media.finish();
        assert!(bytes > 0);
        late = json!({"http_tail_bytes_attempted_after_takeover":bytes,"retired_transport_accepted_write":accepted});
        let mut peer = bench.attach();
        bench.stream(&mut peer);
        bench.end("sessions.stop");
    } else {
        let mut peer = bench.connect("outgoing-player");
        bench.stream(&mut peer);
        old = bench.state();
        stage(&bench, renderer, &media.uri);
        let tag = retired_pattern(CHUNK_FRAMES as u16);
        let due = peer.server_now_us() + 1_000_000;
        peer.send_chunk(due, &tag);
        new = play_http(&bench, renderer);
        check_fence(&bench, &old, &new);
        late = retire_peer(peer, due, &tag);
        write_json(dir, "handoff", &json!({"old":old,"new":new,"late":late}));
        media.finish();
        unmute_http(&bench, renderer, dir);
        bench.wait("HTTP ran to EOF", |b| b.state()["transport"] == "idle");
    }
    report(
        bench,
        dir,
        direction,
        bundle["running_build"].clone(),
        old,
        new,
        late,
    );
}
fn report(
    bench: Bench,
    dir: &Path,
    direction: &str,
    build: Value,
    old: Value,
    new: Value,
    late: Value,
) {
    let capture = bench.capture();
    fs::write(dir.join("capture.pcm"), &capture).unwrap();
    let compared = compare(&capture, direction);
    let result = json!({"direction":direction,"build":build,"outgoing":{"source":old["source"],"epochs":old["epochs"]},"incoming":{"source":new["source"],"epochs":new["epochs"]},"same_owner":true,"metadata_only_preserved_owner_and_epochs":true,"retired_stop":"STALE_SESSION","late_delivery":late,"comparison":compared});
    fs::write(
        dir.join("result.json"),
        serde_json::to_vec_pretty(&result).unwrap(),
    )
    .unwrap();
    println!("{result}");
}

fn local_sendspin(owner: &Path, ip: Ipv4Addr, direction: &str, dir: &Path) {
    let local_first = direction == "local-to-sendspin";
    let bench = Bench::spawn(server_public(), Some(!local_first), ip.into(), Some(owner));
    let listener = TcpListener::bind((ip, 0)).unwrap();
    let uri = format!("http://{}/tagged.flac", listener.local_addr().unwrap());
    let renderer = authorize(&bench, ip, &uri);
    let path = bench.queue_wave(&http_samples()[..PATTERN_FRAMES * 4]);
    fs::create_dir(dir).unwrap();
    let preview = bench.query("diagnostics.preview");
    let bundle: Value = serde_json::from_str(preview["report"]["bytes"].as_str().unwrap()).unwrap();
    let old;
    let new;
    let late;
    if local_first {
        assert_eq!(
            bench.start_local("outgoing-file", false)["status"],
            "accepted"
        );
        bench.play_local();
        let gate = bench.gate.as_ref().unwrap();
        bench.wait("local frames fill the held output", |_| {
            gate.held_bytes() >= 32768
        });
        old = bench.state();
        assert_eq!(old["transport"], "playing");
        stage(&bench, renderer, &uri);
        let refused = bench.start("replacement-player");
        assert_eq!(refused["error"]["code"], "SOURCE_BUSY", "{refused}");
        assert_eq!(bench.state()["session_id"], old["session_id"]);
        let started = bench.takeover("replacement-player");
        assert_eq!(started["status"], "accepted", "{started}");
        new = bench.state();
        assert_eq!(new["source"], "sendspin");
        check_fence(&bench, &old, &new);
        late = retire_file(gate, &path);
        gate.open();
        let mut peer = bench.attach();
        bench.stream(&mut peer);
        bench.end("sessions.stop");
    } else {
        let mut peer = bench.connect("outgoing-player");
        bench.stream(&mut peer);
        old = bench.state();
        stage(&bench, renderer, &uri);
        let tag = retired_pattern(CHUNK_FRAMES as u16);
        let due = peer.server_now_us() + 1_000_000;
        peer.send_chunk(due, &tag);
        let refused = bench.start_local("replacement-file", false);
        assert_eq!(refused["error"]["code"], "SOURCE_BUSY", "{refused}");
        assert_eq!(bench.state()["session_id"], old["session_id"]);
        let started = bench.start_local("replacement-file", true);
        assert_eq!(started["status"], "accepted", "{started}");
        new = bench.state();
        assert_eq!(new["source"], "local_file");
        late = retire_peer(peer, due, &tag);
        check_fence(&bench, &old, &new);
        bench.play_local();
        bench.wait("replacement file reached EOF", |b| {
            b.state()["transport"] == "idle"
        });
    }
    // Staging the renderer metadata during playback must never fetch the URI.
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    write_json(
        dir,
        "handoff",
        &json!({"old":old,"new":new,"late":late,"staged_uri_fetched":false}),
    );
    report(
        bench,
        dir,
        direction,
        bundle["running_build"].clone(),
        old,
        new,
        late,
    );
}
