# ABOUTME: Exercises both declined filter candidates against the same 48 kHz mono fixture.
# ABOUTME: Verifies every output sample using direct convolution and reports reproducible digests.
"""Run with uv run --no-project qualify.py CAMILLADSP FILTER-TRIAL NEW-DIRECTORY."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import struct
import subprocess

CAMILLADSP_SHA256 = "e69090287d9af87eeb5720d59cf8ebf8cab1ed3adbe24de1dd60b66a47f5385b"
TOLERANCE = 1e-12

def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def write_samples(path, values):
    path.write_bytes(struct.pack(f"<{len(values)}d", *values))

def run(tool, args, directory):
    return subprocess.run(
        [tool, *args], cwd=directory, capture_output=True, text=True, check=True, timeout=30
    )

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("camilladsp", type=Path)
    parser.add_argument("rustfft_trial", type=Path)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    camilla = args.camilladsp.resolve(strict=True)
    rustfft = args.rustfft_trial.resolve(strict=True)
    directory = args.directory.resolve()
    directory.mkdir(mode=0o700, exist_ok=False)
    if digest(camilla) != CAMILLADSP_SHA256:
        raise ValueError("expected the official CamillaDSP v4.1.3 Linux amd64 executable")
    taps = [0.5, 0.25, -0.125]
    samples = [((i * 19 + 5) % 127 - 63) / 256 for i in range(1024)]
    for pos in (254, 255, 256, 510, 511, 512):
        samples[pos] = 0.5 if pos % 2 else -0.75
    samples[-2:] = [0.0, 0.0]
    expected = [
        sum(tap * samples[i-j] for j, tap in enumerate(taps) if i >= j)
        for i in range(len(samples))
    ]
    write_samples(directory/"input.f64le", samples)
    write_samples(directory/"taps.f64le", taps)
    write_samples(directory/"reference.f64le", expected)
    (directory/"config.yml").write_text(json.dumps({
        "devices": {
            "samplerate": 48000, "chunksize": 256,
            "capture": {"type": "RawFile", "filename": "input.f64le", "format": "F64_LE", "channels": 1},
            "playback": {"type": "File", "filename": "camilla.f64le", "format": "F64_LE", "channels": 1}
        },
        "filters": {"fir": {"type": "Conv", "parameters": {"type": "Values", "values": taps}}},
        "pipeline": [{"type": "Filter", "channels": [0], "names": ["fir"]}]
    }, indent=2) + "\n")
    version = run(camilla, ["--version"], directory).stdout.strip()
    run(camilla, ["--check", "config.yml"], directory)
    run(camilla, ["config.yml"], directory)
    run(rustfft, ["input.f64le", "taps.f64le", "rustfft.f64le"], directory)
    result = {"frames": len(samples), "sample_rate_hz": 48000, "channels": 1, "format": "f64le",
              "taps": taps, "absolute_error_limit": TOLERANCE, "camilladsp_version": version,
              "fixture_sha256": {f: digest(directory/f) for f in
                                 ("config.yml", "input.f64le", "taps.f64le", "reference.f64le")}, "renders": {}}
    for name in ("camilla", "rustfft"):
        output = directory/f"{name}.f64le"
        actual = struct.unpack(f"<{len(expected)}d", output.read_bytes())
        errors = [abs(value-reference) for value, reference in zip(actual, expected, strict=True)]
        if any(not math.isfinite(error) or error > TOLERANCE for error in errors):
            raise ValueError(f"{name} differs from direct convolution")
        result["renders"][name] = {"frames": len(actual), "output_sha256": digest(output),
                                   "max_absolute_error": max(errors)}
    print(json.dumps(result, indent=2))

if __name__ == "__main__":
    main()
