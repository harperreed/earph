#!/usr/bin/env python3
# ABOUTME: Checks three supported-format explanations through the queued-file owner and its request CLI.
# ABOUTME: Requires a Linux fixture without sound devices and uses only private, muted file outputs.
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import time
import wave


def exercise(engine, artifacts, name, expected, source):
    """Start a separate owner so every refusal has a distinct queue, receipt and capture."""
    output = artifacts / name
    output.mkdir(mode=0o700)
    track = output / name
    track.write_bytes(source)
    capture = output / "capture.pcm"
    config = output / "alsa.conf"
    endpoint = "format_check"
    config.write_text(f'pcm.null {{ type null }}\npcm.{endpoint} {{ type file slave.pcm null '
                      f'file "{capture}" format raw }}\n')
    env = dict(os.environ, ALSA_CONFIG_PATH=str(config), HOME=str(output), XDG_CONFIG_HOME=str(output))
    with tempfile.TemporaryDirectory(prefix="ef-", dir="/tmp") as runtime:
        args = [str(engine), "request", "--runtime", runtime]
        sequence = 0

        def envelope(method, basis=None, session=None, **fields):
            nonlocal sequence
            sequence += 1
            basis = basis or {}
            return {"schema_version": 1, "request_id": f"format-{sequence}", "zone_id": "main",
                    "owner_id": basis.get("owner_id"), "session_id": session,
                    "expected_revision": basis.get("revision"), "payload": {"method": method, **fields}}

        def send(request, statuses=("applied",)):
            process = subprocess.run(args, input=json.dumps(request), text=True, capture_output=True,
                                     timeout=4, env=env)
            reply = json.loads(process.stdout)["receipt"]
            assert reply["request_id"] == request["request_id"], reply
            assert reply["status"] in statuses, reply
            assert process.returncode == int(reply["status"] not in ("applied", "accepted")), reply
            return reply

        def state():
            return send(envelope("state.get"))["result"]["value"]

        def command(method, **fields):
            basis = state()
            return send(envelope(method, basis, basis["session_id"], **fields))

        with (output / "owner.log").open("x") as log:
            owner = subprocess.Popen([str(engine), "owner", "--runtime", runtime], env=env,
                                     stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
            try:
                deadline = time.monotonic() + 5
                while not (Path(runtime) / "endpoint.json").is_file():
                    assert owner.poll() is None and time.monotonic() < deadline, "owner did not start"
                    time.sleep(.01)
                initial = state()
                assert initial["session_id"] is None and initial["muted"] and initial["output"] is None
                context = {"device_id": endpoint, "profile_id": "format-profile"}
                command("output.select", output=dict(context, backend="alsa", route="system", endpoint=endpoint,
                                                      period_frames=64, buffer_frames=256, volume_mode="software",
                                                      fidelity="compatible_conversion"))
                command("output.consent", **context)
                command("queue.append", path=str(track))
                queued = send(envelope("queue.get", offset=0, limit=2))["result"]["value"]["entries"]
                assert len(queued) == 1 and queued[0]["path"] == str(track)
                start = envelope("sessions.start", state(), "format-session", source="local_file",
                                 device_id=endpoint, takeover=False, seekable=True)
                first = send(start, ("accepted",))
                deadline = time.monotonic() + 5
                while True:
                    terminal = send(start, ("accepted", "failed"))
                    if terminal["status"] == "failed":
                        break
                    assert time.monotonic() < deadline, "accepted start did not settle"
                    time.sleep(.01)
                for label, record in [("start", start), ("accepted", first), ("terminal", terminal)]:
                    (output / f"{label}.json").write_text(json.dumps(record, indent=2) + "\n")
                assert terminal["error"] == {"code": "FORMAT_UNSUPPORTED", "message": expected}, terminal
                final = state()
                assert final["owner_id"] == initial["owner_id"] and final["muted"] and final["transport"] == "failed", final
                entries = send(envelope("queue.get", offset=0, limit=2))["result"]["value"]["entries"]
                assert len(entries) == 1 and entries[0]["id"] == queued[0]["id"]
                assert entries[0]["status"] == {"state": "failed", "code": "FORMAT_UNSUPPORTED"}, entries
                command("owner.shutdown")
                assert owner.wait(timeout=4) == 0
            finally:
                if owner.poll() is None:
                    owner.terminate()
                    owner.wait(timeout=4)
    size = capture.stat().st_size if capture.exists() else 0
    assert size == 0 and track.read_bytes() == source
    return {"track": name, "source_sha256": hashlib.sha256(source).hexdigest(), "first": first["status"],
            "exact_replay": terminal["status"], "error": terminal["error"], "muted": final["muted"],
            "queue_status": entries[0]["status"], "captured_bytes": size, "shutdown_exit": owner.returncode}


def wav(channels, width):
    buffer = io.BytesIO()
    with wave.open(buffer, "wb") as stream:
        stream.setparams((channels, width, 48000, 0, "NONE", "not compressed"))
        stream.writeframes((bytes([128]) if width == 1 else bytes(width)) * channels * 40)
    return buffer.getvalue()


def main():
    parser = argparse.ArgumentParser(description=__doc__ or "Check muted queued-file format refusals")
    parser.add_argument("engine", type=Path)
    parser.add_argument("new_output", type=Path)
    args = parser.parse_args()
    engine = args.engine.resolve(strict=True)
    output = args.new_output.resolve()
    if not os.uname().sysname == "Linux" or Path("/dev/snd").exists():
        parser.error("requires an isolated Linux fixture without /dev/snd")
    if '"' in str(output) or '\n' in str(output):
        parser.error("the ALSA file path must contain neither quotes nor newlines")
    os.umask(0o077)
    output.mkdir(mode=0o700)
    # A valid 40-frame AU stream with linear 16-bit mono samples, big endian.
    au = struct.pack(">4s5I", b".snd", 24, 80, 3, 48000, 1) + bytes(80)
    cases = [
        ("six-channel.wav", "Earph can't play this channel layout. Choose a mono or stereo version of this track.", wav(6, 3)),
        ("eight-bit.wav", "Earph plays integer audio with 16, 24 or 32 bits per sample.", wav(2, 1)),
        ("voice.au", "Earph couldn't read this file as WAV, FLAC or AIFF. Try a copy in one of those formats.", au),
    ]
    results = [exercise(engine, output, *case) for case in cases]
    with engine.open("rb") as binary:
        digest = hashlib.file_digest(binary, "sha256").hexdigest()
    print(json.dumps({"engine_sha256": digest,
                      "cases": results}, indent=2))


if __name__ == "__main__":
    main()
