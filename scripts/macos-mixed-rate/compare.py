#!/usr/bin/env python3
# ABOUTME: Compare uninterrupted and paused 48 kHz virtual recordings from one mixed-rate owner.
# ABOUTME: Include the first and last audible frames and check silence during confirmed Pause.
"""Usage: uv run compare.py UNINTERRUPTED_DIRECTORY PAUSED_DIRECTORY"""
import argparse
import csv
import hashlib
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sendspin-loopback"))
from loopback_analysis import read_wav


def capture(directory):
    report = (directory / "run.txt").read_text()
    callbacks = [line for line in report.splitlines() if line.startswith(("input:", "output:"))]
    if len(callbacks) != 2 or any("gaps 0 overlaps 0" not in line for line in callbacks):
        raise ValueError("Recorder timestamps contain a gap or overlap.")
    if not {"exit 0", "overruns_delta 0", "max_output_clients_seen 2"} <= set(report.splitlines()):
        raise ValueError("Recorder failed or overran.")
    rate, samples = read_wav(directory / "capture.wav")
    if rate != 48000:
        raise ValueError("The recording must contain 48 kHz stereo Float32.")
    return samples


def span(samples):
    count = len(samples) // 2
    def active(i):
        return samples[2 * i] != 0 or samples[2 * i + 1] != 0
    first = next((i for i in range(count) if active(i)), None)
    if first is None:
        raise ValueError("The recording contains no audio.")
    end = next(i + 1 for i in reversed(range(count)) if active(i))
    return samples[2 * first:2 * end].tobytes()


def acknowledged_hold(directory, trace, samples):
    """Match recorded input time, in mach ticks, to the accepted transport interval."""
    numer, denom = trace["timebase"]
    begin, end = trace["pause_return_ns"], trace["resume_send_ns"]
    checked = 0
    cursor = 0
    with (directory / "times.csv").open() as stream:
        for row in csv.DictReader(stream):
            if row["direction"] != "input":
                continue
            nanos = int(row["host_time"]) * numer // denom
            size = int(row["frames"])
            # Keep complete frames whose start and finish both fall inside the observed hold.
            low = max(0, -(-(begin - nanos) * 48000 // 1_000_000_000))
            high = min(size, (end - nanos) * 48000 // 1_000_000_000)
            if low < high:
                if any(samples[2 * (cursor + low):2 * (cursor + high)]):
                    raise ValueError("The recorder heard audio during acknowledged Pause.")
                checked += high - low
            cursor += size
    if cursor * 2 != len(samples) or checked < 48000 // 2:
        raise ValueError("The recorder did not cover the full test hold.")
    return checked


def inserted_silence(expected, actual):
    extra = len(actual) - len(expected)
    offset = 0
    # An early post-seek Pause can precede the first audible frame.
    while offset < min(len(actual), len(expected)) and actual[offset:offset + 8] == expected[offset:offset + 8]:
        offset += 8
    if extra < 0 or any(actual[offset:offset + extra]) or actual[offset + extra:] != expected[offset:]:
        raise ValueError(f"Playback changed at device frame {offset // 8}. The held span differs by {extra // 8} frames.")
    return extra


def compare(straight, paused):
    control = json.loads((straight / "trace.json").read_text())
    trace = json.loads((paused / "trace.json").read_text())
    if (control["case"], trace["case"]) not in (("straight", "settled"), ("seek", "seek-pause")):
        raise ValueError("Compare matching playback or seek trials.")
    if trace["source_sha256"] != control["source_sha256"] or trace["formats"] != control["formats"]:
        raise ValueError("The runs used different inputs or playback formats.")
    formats = trace["formats"]
    if formats["source_hz"] != 44100 or formats["device_hz"] != 48000:
        raise ValueError("The owner did not observe 44.1 kHz source and 48 kHz output.")
    if trace["paused"]["transport"] != "paused" or trace["held"]["transport"] != "paused":
        raise ValueError("The player did not confirm Pause.")
    if trace["paused"]["source_position_frames"] != trace["held"]["source_position_frames"]:
        raise ValueError("The paused source position advanced.")
    for run in [control, trace]:
        if run["end"]["source_position_frames"] != run["source_frames"]:
            raise ValueError("The owner did not reach the source EOF.")
    expected = span(capture(straight))
    samples = capture(paused)
    checked = acknowledged_hold(paused, trace, samples)
    actual = span(samples)
    extra = inserted_silence(expected, actual)
    if formats["boundary"] != "audio_unit_client_and_observed_device_formats" or formats["client_hz"] != 48000:
        raise ValueError("The player did not use its 48 kHz Audio Unit client.")
    if trace["case"] == "seek-pause" and trace["paused"]["source_position_frames"] < 8 * 44100:
        raise ValueError("Pause reported a source frame before the eight-second seek.")
    return {"case": trace["case"], "formats": formats, "source_frames_at_eof": trace["source_frames"],
            "paused_source_frame": trace["paused"]["source_position_frames"], "verified_silent_frames": checked,
            "identical_device_frames_from_first_to_last_sample": len(expected) // 8,
            "inserted_silence_within_music_frames": extra // 8, "audio_sha256": hashlib.sha256(expected).hexdigest()}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("uninterrupted", type=Path)
    parser.add_argument("paused", type=Path)
    args = parser.parse_args()
    print(json.dumps(compare(args.uninterrupted, args.paused), indent=2))
