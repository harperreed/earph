#!/usr/bin/env python3
# ABOUTME: Record one mixed-rate playback, seek or pause through the normal Mac owner.
# ABOUTME: Require an idle virtual route and drive an independent loopback recorder.
"""Run with uv run record.py --help on macOS. The recording directory must be new."""
import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import time
import uuid
import wave

JOB = Path(__file__).resolve().parents[1] / "sendspin-loopback" / "rec-job.sh"


def output(*args):
    return subprocess.check_output(args, text=True, timeout=8, stderr=subprocess.PIPE).strip()


def wait(description, observe, seconds=8):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        result = observe()
        if result:
            return result
        time.sleep(.015)
    raise RuntimeError("Timed out waiting for " + description)


def record(options):
    if sys.platform != "darwin":
        raise ValueError("Capture requires macOS.")
    with wave.open(str(options.track)) as audio:
        total = audio.getnframes()
        if (audio.getnchannels(), audio.getframerate(), audio.getsampwidth()) != (2, 44100, 2):
            raise ValueError("Use signed 16-bit stereo PCM at 44.1 kHz.")
    duration = total / 44100
    if duration <= 9:
        raise ValueError("The seek goes to second eight. Use at least ten seconds of music.")
    uid = output(options.virtual_check)
    if not uid or "\n" in uid:
        raise ValueError("The route check must verify an idle virtual output and print its UID.")
    def properties():
        return output(options.loopcheck, "props").splitlines()
    props = properties()
    if not any(line.startswith("device ") and line.endswith("[" + uid + "]") for line in props):
        raise ValueError("The virtual output and independent recorder must use the same device.")
    if not {"output_clients 0", "is_running 0", "nominal_rate 48000", "input_channels 2", "output_channels 2"} <= set(props):
        raise ValueError("The loopback recorder needs an idle 48 kHz stereo route.")
    tmux = ["tmux", "-L", options.socket]
    pane = output(*tmux, "list-panes", "-t", options.session, "-F", "#{pane_current_command}:#{pane_in_mode}:#{pane_dead}")
    if pane not in ("fish:0:0", "bash:0:0", "zsh:0:0"):
        raise ValueError("The recorder pane must contain one idle shell.")
    directory = options.directory.resolve()
    directory.mkdir(mode=0o700)
    runtime, home = directory / "r", directory / "home"
    runtime.mkdir(mode=0o700)
    home.mkdir(mode=0o700)
    env = {**os.environ, "HOME": str(home), "CFFIXED_USER_HOME": str(home), "EARPH_RUNTIME": str(runtime)}
    cli = [options.products / "earph", "--runtime", runtime]
    engine = options.products / "earph-engine"
    trace = {"case": options.case, "source_frames": total, "source_sha256": hashlib.sha256(options.track.read_bytes()).hexdigest()}
    system = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
    ratio = (ctypes.c_uint32 * 2)()
    if system.mach_timebase_info(ratio) or not ratio[1]:
        raise RuntimeError("Could not read the recorder's host clock.")
    system.mach_absolute_time.restype = ctypes.c_uint64
    trace["timebase"] = list(ratio)
    def now():
        return system.mach_absolute_time() * ratio[0] // ratio[1]
    def status():
        reply = subprocess.run([*cli, "status", "--json"], env=env, capture_output=True, timeout=5)
        return json.loads(reply.stdout) if reply.returncode == 0 else {}
    def until(label, predicate, seconds=8):
        def observe():
            state = status()
            return state if state and predicate(state) else None
        return wait(label, observe, seconds)
    def command(name, *args):
        trace[name + "_send_ns"] = now()
        subprocess.run([*cli, name, *args], env=env, check=True, capture_output=True, timeout=8)
        trace[name + "_return_ns"] = now()
    def save(name, state):
        playback = state.get("playback") or {}
        trace[name] = {k: state.get(k) for k in ("transport", "muted", "software_gain_zero", "output_consented", "error")}
        trace[name].update({k: playback.get(k) for k in ("source_position_frames", "submitted_frames", "consumed_frames", "consumption_basis")})
    def finished():
        log = directory / "run.txt"
        return log.exists() and "exit " in log.read_text()
    recording = False
    player = None
    with (directory / "engine.log").open("w") as log:
        owner = subprocess.Popen([engine, "owner", "--runtime", runtime], env=env, stdout=log, stderr=log)
        try:
            wait("private owner", status)
            seconds = int(duration) + 5
            job = shlex.join(["/bin/bash", str(JOB), str(directory), str(seconds), str(options.loopcheck)])
            subprocess.run([*tmux, "send-keys", "-t", options.session, job, "Enter"], check=True)
            recording = True
            wait("independent recorder", lambda: (directory / "rec-started").exists() and "output_clients 1" in properties())
            time.sleep(.2)
            player = subprocess.Popen([*cli, "play", options.track, "--output", uid, "--volume", "0"], env=env, stdout=log, stderr=log)
            live = until("first submission", lambda s: s["transport"] == "playing" and s["playback"]["submitted_frames"] > 0)
            if live["output"]["endpoint"] != uid or not live["output_consented"]:
                raise RuntimeError("Playback did not use the approved virtual output.")
            backend = live["playback"]["backend"]
            trace["formats"] = {"source_hz": live["playback"]["format"]["sample_rate_hz"],
                                "boundary": backend["measurement_boundary"], "client_hz": backend["client_format"]["sample_rate_hz"],
                                "device_hz": backend["device_format"]["sample_rate_hz"]}
            save("playing", live)
            if options.case.startswith("seek"):
                command("seek", "8")
            if options.case in ("settled", "seek-pause", "settled-zero"):
                if options.case.startswith("settled"):
                    ready = until("music at seven seconds", lambda s: s["transport"] == "playing" and s["playback"]["source_position_frames"] >= 7 * 44100, 11)
                    save("before_pause", ready)
                command("pause")
                save("paused", until("confirmed pause", lambda s: s["transport"] == "paused"))
                if options.case == "settled-zero":
                    basis = status()
                    request = {"schema_version": 1, "owner_id": basis["owner_id"], "zone_id": basis["zone_id"],
                               "expected_revision": basis["revision"], "session_id": basis["session_id"],
                               "request_id": str(uuid.uuid4()), "payload": {"method": "volume.silence"}}
                    reply = subprocess.run([engine, "request", "--runtime", runtime], input=json.dumps(request),
                                           env=env, text=True, capture_output=True, check=True, timeout=5)
                    if json.loads(reply.stdout)["receipt"]["status"] != "applied":
                        raise RuntimeError("The owner refused software volume zero.")
                time.sleep(.65)
                save("held", status())
                command("resume")
                if options.case == "settled-zero":
                    position = trace["held"]["source_position_frames"]
                    resumed = until("silent playback advancing", lambda s: s["transport"] == "playing" and s["software_gain_zero"]
                                    and s["playback"]["source_position_frames"] > position + 22050)
                    save("resumed", resumed)
            save("end", until("natural EOF", lambda s: s["transport"] == "idle", duration + 3))
            if trace["end"]["source_position_frames"] != total or player.wait(timeout=5):
                raise RuntimeError("The normal player did not finish at the source EOF.")
        except Exception:
            # This private snapshot keeps native failure details even when preparation or drain ends early.
            failed = status()
            if failed:
                (directory / "failed-state.json").write_text(json.dumps(failed, indent=2) + "\n")
                save("failure", failed)
            raise
        finally:
            if status():
                command("quit")
            owner.wait(timeout=8)
            if player and player.poll() is None:
                player.wait(timeout=8)
            (directory / "trace.json").write_text(json.dumps(trace, indent=2) + "\n")
            if recording:
                wait("recorder exit", finished, duration + 6)
                wait("idle route", lambda: "output_clients 0" in properties())
    report = (directory / "run.txt").read_text()
    lines = report.splitlines()
    streams = [line for line in lines if line.startswith(("input:", "output:"))]
    if ("exit 0" not in lines or "overruns_delta 0" not in lines or "max_output_clients_seen 2" not in lines or len(streams) != 2
            or any("gaps 0 overlaps 0" not in line for line in streams)):
        raise RuntimeError("The independent recorder did not capture continuously.")
    print(json.dumps(trace))


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    for name, help_text in (("products", "Directory containing earph and earph-engine"), ("track", "Original WAV with initial silence"),
                            ("virtual-check", "Executable that verifies a live, idle virtual device and prints its UID"),
                            ("loopcheck", "Independent phoaudio virtual recorder executable"), ("directory", "New, short private capture directory")):
        args.add_argument("--" + name, type=Path, required=True, help=help_text)
    args.add_argument("--socket", default="phoaudio", help="Authorized recorder's tmux socket")
    args.add_argument("--session", default="rec", help="Authorized recorder's idle tmux session")
    args.add_argument("case", choices=("straight", "settled", "seek", "seek-pause", "settled-zero"))
    record(args.parse_args())
