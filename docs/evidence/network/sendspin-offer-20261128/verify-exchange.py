# ABOUTME: Verifies the Music Assistant player offer, controls and captured stream boundaries.
# ABOUTME: Rechecks every retained post-reconnect sample against the generated final track.
import argparse
import array
import gzip
import hashlib
import json
import math
from pathlib import Path
import sys


def read(path):
    return json.loads(path.read_text())


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def verify_capture(data, frame):
    assert len(data) % 4 == 0 and 0 < frame < len(data) // 4
    pcm = array.array("h")
    pcm.frombytes(data)
    if sys.byteorder != "little":
        pcm.byteswap()
    channels = []
    for ch in (0, 1):
        samples = pcm[2 * frame + ch::2]
        first = next(i for i, value in enumerate(samples) if value)
        # The final source starts at zero phase, with exactly 16 frames per 3000 Hz cycle.
        expected = [4578.5 * math.sin(2 * math.pi * (i + 1) / 16) for i in range(16)]
        error = max(abs(value - expected[i % 16]) for i, value in enumerate(samples[first:]))
        assert len(samples) - first >= 48000 and error < 2
        channels.append({"channel": ch, "initial_zero_frames": first,
                         "new_track_frames": len(samples) - first, "max_error_s16": round(error, 6)})
    return {"sha256": hashlib.sha256(data).hexdigest(), "total_frames": len(data) // 4,
            "reconnected_idle_frame": frame, "post_reconnect_channels": channels}


def verify_run(run, products):
    previous = Path(__file__).resolve().parent.parent / "ac16-linux-20261126"
    pins = read(previous / "protocol-version-lock.json")
    baseline = read(previous / "sendspin-transcript.json")
    events = [json.loads(line) for line in (run / "events").read_text().splitlines()]
    peer = read(run / "server-events.json")
    owner = {e["stage"]: e for e in events if e["name"] == "owner"}

    def single(rows, name):
        matches = [e for e in rows if e["name"] == name]
        assert len(matches) == 1, name
        return matches[0]

    single(events, "complete")
    single(peer, "pairing-confirmed")
    discovery = single(events, "native-discovery")
    external = single(events, "independent-mdns")["observed"]
    assert discovery["used_for_explicit_pair"] and discovery["matches_private_server"] and external["matches_private_server"]
    assert discovery["port"] == external["port"] and discovery["path"] == external["path"]
    server = single(peer, "server")
    assert server["version"] == pins["server_version_observed"] and server["aiosendspin"] == pins["peer_version_observed"]
    hello = single(peer, "hello")
    assert hello["paired"] and hello["active_roles"] == hello["roles"] == ["player@v1", "controller@v1"]
    assert single(peer, "player-state")["commands"] == pins["tested_controls"] == ["volume", "mute"]
    wire = [e for e in peer if e["name"] == "protocol"]
    streams = [e for e in wire if e["type"].startswith("stream/")]
    order = [e["type"] for e in streams]
    assert order == read(previous / "discovered-server-lifecycle.json")["protocol"]["stream_order"]
    starts = [e["payload"]["player"] for e in streams if e["type"] == "stream/start"]
    assert hello["formats"] == pins["tested_offer"] and starts == hello["formats"] * 4
    commands = [e["payload"]["player"] for e in wire if e["type"] == "server/command"]
    assert commands == [{"command":"volume","volume":65},{"command":"mute","mute":True},
                        {"command":"mute","mute":False},{"command":"volume","volume":100}]
    for stage, muted, volume in [("server-muted", True, 65), ("server-unmuted", False, 100)]:
        s = owner[stage]["sendspin"]
        assert s["server_muted"] == muted and s["server_volume"] == volume
    assert all(e["error"] is None for e in owner.values())
    markers = read(run / "marker-analysis.json")
    spans = []
    for stage, hz in [("wav", 750), ("flac", 1500), ("seeked-flac", 2250), ("reconnected-playing", 3000)]:
        s = owner[stage]["sendspin"]
        assert s["received_format"] == s["output_format"] and s["original_format"]["unknown_reason"] == "not_declared"
        assert s["received_format"]["format"] == {"sample_rate_hz":48000,"channels":"stereo","representation":"signed16"}
        count = markers[stage]["counts"][str(hz)]
        assert count > 0
        spans.append({"stage":stage,"marker_hz":hz,"matched_1024_frame_windows":count})
    clear = owner["cleared-flac"]["sendspin"]["timing"]
    assert clear["anchors"] > owner["flac"]["sendspin"]["timing"]["anchors"]
    assert single(peer, "reconnected") == {"name":"reconnected","paired":True,"same_player":True}
    assert owner["reconnected-playing"]["sendspin"]["reconnects"] == 1
    assert owner["ended-flac"]["captured_bytes"] == owner["reconnected-idle"]["captured_bytes"]
    assert owner["retired"]["sendspin"]["phase"] == "closed" and owner["retired"]["session"] is None
    queues = [e["queue"] for e in peer if "queue" in e]
    assert len(queues) >= 3 and len(queues[0]["entries"]) == 3
    assert all(q["entries"] == queues[0]["entries"] for q in queues)
    assert single(peer,"changed")["queue"]["index"] == single(peer,"seeked")["queue"]["index"] == 1
    assert single(peer,"third")["queue"]["index"] == 2
    cap = verify_capture((run/"capture.pcm").read_bytes(), owner["reconnected-idle"]["captured_bytes"] // 4)
    assert cap["sha256"] == single(events,"pcm-export")["sha256"]
    for fixture in baseline["source_fixtures"]:
        assert fixture["sha256"] == digest(run.parent/"case"/fixture["file"])
    build = read(run/"running-build.json")
    assert build["source_dirty"]["value"] is False
    return {
        "running_build":build, "product_hashes":{n:digest(products/n) for n in ("earph","earph-engine","earph-credential-helper")},
        "raw_hashes":{n:digest(run/n) for n in ("events","server-events.json","marker-analysis.json")},
        "server_version":server["version"], "aiosendspin":server["aiosendspin"], "service":external["service"],
        "discovered_port":discovery["port"], "discovered_path":discovery["path"], "matched_independent_observer":True,
        "active_roles":hello["active_roles"], "offered_formats":hello["formats"], "wire_stream_starts":starts,
        "stream_order":order, "offered_player_commands":pins["tested_controls"], "server_commands":commands,
        "source_fixtures":baseline["source_fixtures"], "capture_markers":spans, "capture":cap,
        "clear_held_frames":clear["clear_held_frames"],"anchors_before_and_after_clear":[owner["flac"]["sendspin"]["timing"]["anchors"],clear["anchors"]],
        "same_paired_player_after_reconnect":True, "stable_server_queue_entries":len(queues[0]["entries"]),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Check private service traces or replay the retained stereo capture.")
    sub = parser.add_subparsers(dest="mode", required=True)
    run = sub.add_parser("run")
    run.add_argument("directory", type=Path)
    run.add_argument("products", type=Path)
    replay = sub.add_parser("capture")
    replay.add_argument("directory", type=Path, help="Directory with output.s16le.gz and observed-player.json")
    args = parser.parse_args()
    if args.mode == "run":
        print(json.dumps(verify_run(args.directory, args.products), indent=2))
    else:
        expected = read(args.directory/"observed-player.json")["capture"]
        actual = verify_capture(gzip.decompress((args.directory/"output.s16le.gz").read_bytes()), expected["reconnected_idle_frame"])
        assert actual == expected
        print(json.dumps(actual, indent=2))
