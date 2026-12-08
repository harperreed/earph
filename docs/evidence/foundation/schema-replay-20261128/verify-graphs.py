# ABOUTME: Exercises supported and invalid graph documents against the shipping offline renderer.
# ABOUTME: Compares actual PCM and checks that every input survives validation byte for byte.
import os
import copy
import hashlib
import json
import struct
import subprocess
import sys
import tempfile
import wave
from pathlib import Path

def digest(data):
    return hashlib.sha256(data).hexdigest()

def exercise(engine, root):
    pcm = struct.pack("<128h", *range(-64,64))
    source = root / "signal.wav"
    with wave.open(str(source), "wb") as wav:
        wav.setparams((1, 2, 48000, 128, "NONE", "not compressed"))
        wav.writeframes(pcm)
    source_bytes = source.read_bytes()
    port = {"domain":"pcm", "sample_rate_hz":48000, "channels":"mono",
            "precision":"float64", "max_quantum_frames":512}
    graph = {"schema_version":1, "output":"out", "edges":[
        {"from":"in", "from_port":0, "to":"out", "to_port":0}],
        "nodes":[{"id":name, "kind":{"kind":kind}, "format":port}
                 for name, kind in [("in","input"), ("out","output")]]}
    cases = [
        ("current", (), None, None),
        ("future-version", ("schema_version",), 2, "CAPABILITY_UNSUPPORTED"),
        ("malformed-version", ("schema_version",), "1", "ASSET_INVALID"),
        ("unknown-node", ("nodes", 1, "kind", "kind"), "future", "ASSET_INVALID"),
        ("required-node-field", ("nodes", 1, "required_future"), True, "ASSET_INVALID"),
        ("required-document-field", ("required_future",), True, "ASSET_INVALID")]
    observed = []
    for label, path, value, error in cases:
        candidate = copy.deepcopy(graph)
        if path:
            obj = candidate
            for key in path[:-1]:
                obj = obj[key]
            obj[path[-1]] = value
        document = root / (label + ".json")
        capture = root / (label + ".pcm")
        content = json.dumps(candidate, indent=2).encode()
        document.write_bytes(content)
        args = [str(engine), "render-graph", "--graph", str(document), "--output", str(capture),
                "--sample-format", "signed16", "--gain-db", "0", "--ramp-frames", "0",
                "--quantum", "64", "--runtime", str(root / "runtime"), "--", str(source)]
        run = subprocess.run(args, capture_output=True, timeout=10)
        report = json.loads(run.stdout)
        pcm_file = capture / "capture.pcm"
        output = pcm_file.read_bytes() if pcm_file.exists() else b""
        assert (source.read_bytes(), document.read_bytes()) == (source_bytes, content), label
        if error:
            assert run.returncode != 0 and not output and report["error"].get("detail", report["error"])["code"] == error, (label,report)
        else:
            assert run.returncode == 0 and output == pcm, (label,report)
        observed.append({"case":label, "exit":run.returncode, "graph_sha256":digest(content),
                         "error_code":error, "output_bytes":len(output)})
    return {"source_sha256":digest(source_bytes), "expected_pcm_sha256":digest(pcm),
            "source_and_documents_unchanged":True, "cases":observed}

if __name__ == "__main__":
    if not os.environ.get("EARPH_TEST_WORK_ROOT"):
        launcher = Path(__file__).resolve().parents[4] / "scripts" / "test-workspace"
        os.execv(launcher, [str(launcher), "--", sys.executable, *sys.argv])
    with tempfile.TemporaryDirectory() as temp:
        print(json.dumps(exercise(Path(sys.argv[1]).resolve(), Path(temp)), indent=2))
