# ABOUTME: Reads fixed-output policy through two uninstalled owners in separate private runtimes.
# ABOUTME: Retains ordinary State replies for an earlier desktop decoder, without opening an output.
import hashlib
import itertools
import json
import os
from pathlib import Path
import select
import subprocess
import sys

old_engine, new_engine = map(Path, sys.argv[1:])
def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def run(engine, name):
    home = Path.cwd() / name
    home.mkdir(mode=0o700)
    runtime = home / "r"
    env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home), XDG_DATA_HOME=str(home))
    proc = subprocess.Popen([engine, "owner", "--runtime", runtime], stdout=subprocess.PIPE, env=env)
    ids = itertools.count()
    def read(payload, basis=None):
        envelope = dict(schema_version=1, request_id="arming-%d" % next(ids), zone_id="main",
                        owner_id=None, session_id=None, expected_revision=None, payload=payload)
        if basis is not None:
            envelope.update(owner_id=basis["owner_id"], session_id=basis["session_id"], expected_revision=basis["revision"])
        result = subprocess.run([engine, "request", "--runtime", runtime], env=env,
            input=json.dumps(envelope, separators=(",", ":")).encode()+b"\n", capture_output=True, timeout=5)
        assert result.stdout, result.stderr
        return result.stdout
    def state():
        raw = read({"method":"state.get"})
        reply = json.loads(raw)["receipt"]
        assert reply["status"] == "applied"
        return raw, reply["result"]["value"]
    def change(payload):
        _, basis = state()
        receipt = json.loads(read(payload,basis))["receipt"]
        assert receipt["status"] == "applied", receipt
    def query():
        _, basis = state()
        body = json.loads(read({"method":"volume.fixed_arming.get"},basis))
        reply = body.get("receipt",body)
        if name == "prior":
            assert reply.get("error",{}).get("code") == "CAPABILITY_UNSUPPORTED", body
            return "unsupported"
        assert reply["status"] == "applied", reply
        observation = reply["result"]["value"]
        assert observation["binding"]["owner_id"] == basis["owner_id"]
        assert observation["binding"]["revision"] == basis["revision"]
        return observation["report"]
    try:
        assert select.select([proc.stdout],[],[],8)[0] and json.loads(proc.stdout.readline())["status"] == "owner"
        change({"method":"output.select","output":dict(backend="core_audio",route="system",endpoint="private-unopened",
            device_id="dac",profile_id="phones",period_frames=64,buffer_frames=256,volume_mode="fixed",fidelity="strict_preservation")})
        change(dict(method="output.consent",device_id="dac",profile_id="phones"))
        samples = []
        for phase in ("unarmed","armed"):
            if phase == "armed":
                change(dict(method="volume.arm_fixed",device_id="dac",profile_id="phones"))
            raw, facts = state()
            assert facts["muted"] and facts["transport"] == "idle" and facts["playback"] is None
            assert facts["output"]["volume_mode"] == "fixed" and "fixed_output_armed" not in facts
            file = home / (phase+".json")
            file.write_bytes(raw)
            report = query()
            assert report == ("unsupported" if name == "prior" else phase)
            samples.append(dict(phase=phase, read=report, revision=facts["revision"], state_sha256=digest(file)))
        return dict(owner_sha256=digest(engine),samples=samples)
    finally:
        if proc.poll() is None:
            change({"method":"owner.shutdown"})
            assert proc.wait(timeout=8)==0

results=dict(prior=run(old_engine,"prior"), current=run(new_engine,"current"))
Path("observations.json").write_text(json.dumps(results,indent=2)+"\n")
