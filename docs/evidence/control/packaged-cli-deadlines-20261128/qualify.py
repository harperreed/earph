# ABOUTME: Verifies both command-line clients against a private instance of the real owner.
# ABOUTME: Holds an applied status reply until the client disconnects to exercise its own deadline.
import concurrent.futures
import datetime
import hashlib
import json
import os
import platform
import socket
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

def now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat()

def receive(stream, length):
    data = bytearray()
    while len(data) < length:
        chunk = stream.recv(length - len(data))
        if not chunk:
            raise EOFError("incomplete frame")
        data.extend(chunk)
    return bytes(data)

def frame(stream):
    header = receive(stream, 4)
    size, = struct.unpack(">I", header)
    assert 0 < size <= 1048576
    return header + receive(stream, size)

def hold(server, owner_socket):
    client, _address = server.accept()
    with client, socket.socket(socket.AF_UNIX) as upstream:
        client.settimeout(6)
        upstream.settimeout(4)
        request = frame(client)
        assert json.loads(request[4:])["payload"]["method"] == "state.get"
        upstream.connect(str(owner_socket))
        upstream.sendall(request)
        reply = json.loads(frame(upstream)[4:])
        assert reply["receipt"]["status"] == "applied"
        assert client.recv(1) == b""
        return reply["receipt"]["result"]["value"]["owner_id"]

def exercise(binaries, home):
    owner_runtime, relay = home/"owner", home/"relay"
    engine, player = binaries/"earph-engine", binaries/"earph"
    environment = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home),
                       XDG_DATA_HOME=str(home), XDG_RUNTIME_DIR=str(home))
    out = {"started_at":now(), "os":platform.system(), "os_version":platform.release(), "architecture":platform.machine(),
           "binary_sha256":{file.name:hashlib.sha256(file.read_bytes()).hexdigest() for file in (player,engine)}}
    def run(args, payload=None):
        return subprocess.run(args,input=payload,capture_output=True,env=environment,timeout=6)
    seq = 0
    def envelope(method):
        nonlocal seq
        seq += 1
        return json.dumps({"schema_version":1,"request_id":f"control-{seq}","zone_id":"main",
                           "owner_id":None,"expected_revision":None,"session_id":None,"payload":{"method":method}}).encode()
    def raw(method):
        return run([engine,"request","--runtime",owner_runtime],envelope(method))
    def readable_state():
        result = raw("state.get")
        assert result.returncode == 0, result.stderr
        return json.loads(result.stdout)["receipt"]["result"]["value"]
    def status():
        result = run([player,"--runtime",owner_runtime,"status","--json"])
        assert result.returncode == 0, result.stderr
        return json.loads(result.stdout)
    host = subprocess.Popen([engine,"owner","--runtime",owner_runtime],env=environment,
                            stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
    try:
        end = time.monotonic()+15
        while not (owner_runtime/"endpoint.json").exists():
            assert host.poll() is None and time.monotonic()<end
            time.sleep(.02)
        state = readable_state()
        assert status()==state
        assert state["muted"] and state["output"] is None and state["source"] is None
        assert run([player,"--runtime",owner_runtime,"volume","-37"]).returncode==0
        changed = readable_state()
        assert status()==changed and changed["software_gain_db"]==-37 and changed["revision"]>state["revision"]
        failure=raw("future.unknown")
        assert failure.returncode==1 and json.loads(failure.stdout)["error"]["code"]=="CAPABILITY_UNSUPPORTED"
        assert run([engine,"owner"]).returncode==2
        relay.mkdir(mode=0o700)
        (relay/"endpoint.json").write_text(json.dumps({"schema_version":1,"socket":"o-controls.sock"}))
        (relay/"endpoint.json").chmod(0o600)
        native_socket=owner_runtime/json.loads((owner_runtime/"endpoint.json").read_bytes())["socket"]
        out["held_replies"]=[]
        with socket.socket(socket.AF_UNIX) as server, concurrent.futures.ThreadPoolExecutor(1) as pool:
            server.settimeout(6)
            server.bind(str(relay/"o-controls.sock"))
            (relay/"o-controls.sock").chmod(0o600)
            server.listen(1)
            for product,args,data in [
                ("earph-engine",[engine,"request","--runtime",relay],envelope("state.get")),
                ("earph",[player,"--runtime",relay,"status","--json"],None)]:
                forwarded=pool.submit(hold,server,native_socket)
                start=time.monotonic()
                result=run(args,data)
                elapsed=time.monotonic()-start
                assert forwarded.result()==state["owner_id"]
                assert result.returncode==3 and .8<=elapsed<=4, (result,elapsed)
                diagnostic=result.stderr+result.stdout
                assert b"DEVICE_UNAVAILABLE" in diagnostic and b"exceeded its deadline" in diagnostic
                out["held_replies"].append({"client":product,"exit":3,"elapsed_ms":round(1000*elapsed,2),
                                           "owner_applied_status":True,"client_disconnected":True,"code":"DEVICE_UNAVAILABLE"})
        end_state=status()
        assert end_state==changed
        assert run([player,"--runtime",owner_runtime,"quit"]).returncode==0
        assert host.wait(timeout=5)==0
        out.update({"states_equal_before_and_after_volume":True,"software_gain_db":-37,"idle_muted_no_route":True,
                    "unsupported_method":{"exit":1,"code":"CAPABILITY_UNSUPPORTED"},"usage_exit":2,
                    "unchanged_after_timeouts":True,"owner_exit":0,"finished_at":now()})
        return out
    finally:
        if host.poll() is None:
            host.kill()
            host.wait()

if __name__ == "__main__":
    if not os.environ.get("EARPH_TEST_WORK_ROOT"):
        launcher = Path(__file__).resolve().parents[4] / "scripts" / "test-workspace"
        os.execv(launcher, [str(launcher), "--", sys.executable, *sys.argv])
    os.umask(0o077)
    with tempfile.TemporaryDirectory(dir=os.environ["EARPH_TEST_SOCKET_ROOT"],prefix="c-") as tmp:
        print(json.dumps(exercise(Path(sys.argv[1]).resolve(),Path(tmp)),indent=2))
