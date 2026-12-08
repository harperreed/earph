# ABOUTME: Replays the archived high-rate FLAC transcode using a supplied engine and private outputs.
# ABOUTME: Compares the unity and attenuated captures to independently decoded source samples.
import sys
import os
import argparse
import json
import struct
import subprocess
import tarfile
import tempfile
from pathlib import Path


def decode(path):
    return subprocess.check_output(["ffmpeg", "-nostdin", "-v", "error", "-i", str(path),
                                    "-f", "s16le", "-c:a", "pcm_s16le", "pipe:1"])


def replay(engine):
    with tempfile.TemporaryDirectory() as scratch:
        work = Path(scratch)
        with tarfile.open(Path(__file__).with_name("offline-replay.tar.gz")) as archive:
            archive.extractall(work, filter="data")
        reference = decode(work / "transcoded.flac")
        assert reference == (work / "reference.s16le").read_bytes()
        for name, bits, gain in [("unity", 16, 0), ("gain", 24, -6)]:
            output = work / f"replay-{name}"
            command = [str(engine), "render-graph", "--graph", str(work / "bypass.json"),
                       "--sample-format", f"signed{bits}", "--gain-db", str(gain), "--ramp-frames", "0",
                       "--quantum", "64", "--output", str(output), "--", str(work / "transcoded.flac")]
            subprocess.run(command, check=True, stdout=subprocess.DEVNULL)
            actual = (output / "capture.pcm").read_bytes()
            assert actual == (work / name / "capture.pcm").read_bytes()
            report = json.loads((output / "report.json").read_bytes())
            assert report["status"] == "pass" and report["source_frames"] == report["capture_frames"] == 1024
            assert report["saturation_count"] == 0 and report["gain_db"] == gain
            if bits == 16:
                assert actual == reference
            else:
                observed = [int.from_bytes(actual[i:i+3], "little", signed=True) for i in range(0, len(actual), 3)]
                expected = [round(v * 256 * 10**(gain/20)) for (v,) in struct.iter_unpack("<h", reference)]
                assert observed == expected
            print(f"{name}: {report['capture_frames']} exact stereo frames at {bits} bits")


if __name__ == "__main__":
    if not os.environ.get("EARPH_TEST_WORK_ROOT"):
        launcher = Path(__file__).resolve().parents[4] / "scripts" / "test-workspace"
        os.execv(launcher, [str(launcher), "--", sys.executable, *sys.argv])
    parser = argparse.ArgumentParser(description="Check the generated source fixture against the supplied offline engine.")
    parser.add_argument("engine", type=Path)
    replay(parser.parse_args().engine.resolve())
