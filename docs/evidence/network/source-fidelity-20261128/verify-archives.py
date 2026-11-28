# ABOUTME: Rechecks the retained UPnP transcode and independent Music Assistant Sendspin captures.
# ABOUTME: Emits only format, capture, widget and binding checks drawn from the original software runs.
import argparse
import hashlib
import json
import math
import struct
import subprocess
from pathlib import Path


def load(path):
    return json.loads(path.read_bytes())


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def probe(path):
    command = ["ffprobe", "-v", "error", "-select_streams", "a:0", "-show_entries",
               "stream=codec_name,sample_rate,channels,bits_per_raw_sample", "-of", "json", str(path)]
    return json.loads(subprocess.check_output(command))["streams"][0]


def upnp_run(root, record):
    media = root / "media"
    logs = root / "gui/logs"
    fixture = record["fixture"]
    for filename, field in [("original.flac", "original_flac_sha256"),
                            ("received.flac", "served_flac_sha256"),
                            ("received.s16le", "decoded_received_pcm_sha256")]:
        assert sha(media / filename) == fixture[field]
    assert sha(root / "case/capture.pcm") == record["software_output"]["sha256"]
    reference = (media / "received.s16le").read_bytes()
    decoded = subprocess.check_output(["ffmpeg", "-nostdin", "-loglevel", "error", "-i",
                                       str(media / "received.flac"), "-f", "s16le", "pipe:1"])
    assert decoded == reference
    capture = (root / "case/capture.pcm").read_bytes()
    phases = []
    bindings = []
    for phase in record["phases"]:
        tag = phase["phase"]
        for name, digest in phase["raw_input_digests"].items():
            stem = {"widget_tree.json": "gui"}.get(name, name.removesuffix(".json"))
            suffix = "-summary" if stem == "gui" else ""
            assert sha(logs / f"{stem}-{tag}{suffix}.json") == digest
        state = load(logs / f"state-{tag}.json")
        network = state["network_playback"]
        signal = load(logs / f"api-{tag}.json")
        labels = [row[0] for row in load(logs / f"gui-{tag}-summary.json") if row[1] == "label"]
        cut = signal["binding"]
        for field in ("owner_id", "session_id", "epochs", "graph_epoch", "device_epoch", "revision"):
            assert state[field] == cut[field]
        bindings.append([cut[k] for k in ("owner_id", "session_id", "epochs", "device_epoch")])
        assert any(cut["owner_id"] in label and cut["session_id"] in label and
                   f"Revision: {cut['revision']}" in label for label in labels)
        assert all(label in labels for label in phase["native_widget_labels"])
        assert network["original_format"]["format"] == dict(sample_rate_hz=192000, bits_per_sample=24, channels=2)
        assert network["format"] == network["output_format"] == dict(sample_rate_hz=48000, channels="stereo", representation="signed16")
        report = signal["report"]
        assert report["unknown_segments"] == ["upstream_processing", "output_route_internals", "dac_internals"]
        assert report["observed"]["backend"]["device_format"] is None
        assert report["observed"]["backend"]["preservation"] == "unverified"
        assert report["resolved"]["transformations"] == ["integer_to_float64", "software_volume", "quantization"]
        gain = report["requested"]["software_gain_db"]
        window = phase["capture_check"]
        assert gain == window["gain_db"]
        start = 4 * window["first_frame"]
        end = start + 4 * window["frames"]
        def scalars(data):
            return struct.iter_unpack("<h", data[start:end])
        errors = [abs(actual[0] - original[0] * 10**(gain/20))
                  for actual, original in zip(scalars(capture), scalars(reference), strict=True)]
        assert len(errors) == window["sample_count"] and max(errors) <= window["absolute_error_limit_counts"]
        assert math.isclose(max(errors), window["largest_absolute_error_in_signed16_counts"], rel_tol=0, abs_tol=1e-8)
        phases.append({"phase": tag, "revision": cut["revision"], "gain_db": gain,
                       "widget_labels_verified": len(phase["native_widget_labels"]),
                       "samples_compared": len(errors), "maximum_absolute_error_lsb": max(errors)})
    assert bindings[0] == bindings[1]
    return {"original": probe(media / "original.flac"), "received": probe(media / "received.flac"),
            "captured_bytes": len(capture), "phases": phases}


def sendspin_run(root, record):
    raw = root / "observations-rdg2ntyh"
    for name, filename in [("server_events", "server-events.json"), ("owner_events", "events"),
                           ("marker_analysis", "marker-analysis.json")]:
        assert sha(raw / filename) == record["raw_artifact_hashes"][name]
    assert sha(raw / "capture.pcm") == record["capture"]["sha256"]
    events = [json.loads(line) for line in (raw / "events").read_text().splitlines()]
    starts = [event["player"] for event in record["ordered_protocol"] if event["type"] == "stream/start"]
    assert starts and all(player == {"codec": "pcm", "sample_rate": 48000, "channels": 2, "bit_depth": 16}
                          for player in starts)
    facts = []
    for track, filename in [("wav", "a.wav"), ("flac", "b.flac")]:
        fixture = next(row for row in record["source_fixtures"] if row["file"] == filename)
        source = root / "case" / filename
        assert sha(source) == fixture["sha256"]
        event = next(row for row in events if row["name"] == "owner" and row["stage"] == track)
        read = load(raw / f"path-{track}.json")
        assert read["binding"]["epochs"] == event["stream_epochs"] and read["binding"]["session_id"] == event["session"]
        playback = event["sendspin"]
        assert playback["original_format"] == {"format": None, "unknown_reason": "not_declared"}
        assert playback["received_format"] == playback["output_format"]
        assert playback["received_format"]["format"] == {"channels": "stereo", "representation": "signed16", "sample_rate_hz": 48000}
        assert read["report"]["unknown_segments"] == ["upstream_processing", "output_route_internals", "dac_internals"]
        facts.append({"server_source": probe(source), "owner_original": playback["original_format"],
                      "received": playback["received_format"], "opened": playback["output_format"]})
    return {"tracks": facts, "capture_sha256": record["capture"]["sha256"], "wire_codec": starts[0]["codec"]}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Verify original run directories against the tracked fidelity and transcript records.")
    parser.add_argument("upnp", type=Path)
    parser.add_argument("sendspin", type=Path)
    options = parser.parse_args()
    network = Path(__file__).resolve().parents[1]
    print(json.dumps({"upnp": upnp_run(options.upnp, load(network / "ac18-linux-20261125/fidelity-snapshots.json")),
                      "music_assistant": sendspin_run(options.sendspin, load(network / "ac16-linux-20261126/sendspin-transcript.json"))}, indent=2))
