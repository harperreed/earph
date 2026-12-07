# ABOUTME: Drives real X11 clicks and text entry in the uninstalled Linux player window.
# ABOUTME: Corroborates the form with read-only owner requests and a private raw PCM capture.
import hashlib
import itertools
import json
from pathlib import Path
import shutil
import struct
import subprocess
import time
import wave

import observe
from observe import Atspi, Gio, GLib

BIN = Path("/binset/bin")
OUT = Path("/results")
TRACK = Path("/tmp/Local release proof.wav")
CAPTURE = Path("/tmp/selected.raw")
RUNTIME = Path("/tmp/home/.earph-cli")
sequence = itertools.count()
actions = []
screens = {}
states = {}
observe.XDO = "/usr/bin/xdotool"


def public(method, **params):
    assert method in ("state.get", "queue.get")
    doc = {"schema_version": 1, "request_id": f"observe-{next(sequence)}", "zone_id":"main",
           "payload":{"method":method, **params}}
    done = subprocess.run([BIN/"earph-engine", "request", "--runtime", RUNTIME],
                          input=json.dumps(doc)+"\n", capture_output=True, text=True, timeout=3)
    if done.returncode:
        return None
    return json.loads(done.stdout)["receipt"]["result"]["value"]


def packaged_owners():
    owners = []
    for exe in Path("/proc").glob("[0-9]*/exe"):
        try:
            if exe.readlink() == BIN / "earph-engine":
                owners.append(int(exe.parent.name))
        except (FileNotFoundError, PermissionError):
            pass
    return owners


def state_at(name, predicate):
    latest = None
    def read():
        nonlocal latest
        latest = public("state.get")
        if latest and predicate(latest):
            return latest
        time.sleep(.1)
        return None
    try:
        state = observe.wait_for(read, timeout=12)
    except TimeoutError:
        raise AssertionError((name, latest))
    states[name] = state
    session = state["session_id"] or "none"
    target(f"Owner: {state['owner_id']} · Session: {session} · Zone: main · Revision: {state['revision']}")
    print("OBSERVED", name, state["revision"], state["transport"], flush=True)
    return state


def search(label, role=None, prefix=False):
    try:
        for node in observe.walk(Atspi.get_desktop(0)):
            name = observe.label(node)
            if (name.startswith(label) if prefix else name == label) and (role is None or node.get_role_name() == role):
                return node
    except GLib.Error as error:
        if Gio.DBusError.get_remote_error(error) != "org.freedesktop.DBus.Error.UnknownObject":
            raise
    return None


def target(label, role=None, prefix=False):
    return observe.wait_for(lambda:search(label, role, prefix))


def click(label, role=None):
    def ready():
        node = search(label,role)
        return node if node and node.get_state_set().contains(Atspi.StateType.ENABLED) else None
    node = observe.wait_for(ready)
    box = node.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
    x, y = box.x + min(10, box.width//2), box.y + box.height//2
    assert box.width>0 and box.height>0 and 0<=x<1350 and 0<=y<2000, (label,x,y)
    clicked_role = node.get_role_name()
    observe.run(observe.XDO,"mousemove",str(x),str(y),"click","1")
    actions.append({"click":label,"role":clicked_role,"bounds":[box.x,box.y,box.width,box.height]})
    print("CLICK",label, flush=True)


def fill(label,value):
    click(label,"entry")
    observe.run(observe.XDO,"key","ctrl+a")
    observe.run(observe.XDO,"type","--clearmodifiers",value)
    actions.append({"typed":value,"field":label})


def photo(name, labels):
    widgets = []
    for text in labels:
        node = target(text,prefix=True)
        box = node.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
        assert box.width>0 and box.height>0 and 0<=box.x<1350 and 0<=box.y<2000
        widgets.append({"text":observe.label(node),"bounds":[box.x,box.y,box.width,box.height]})
    time.sleep(.1)
    destination = OUT / (name + ".xwd")
    shutil.copyfile("/tmp/fb/Xvfb_screen0", destination)
    screens[name] = {"widgets":widgets,"xwd_sha256":hashlib.sha256(destination.read_bytes()).hexdigest()}


def setup():
    Path("/tmp/local.conf").write_text('pcm.null { type null }\npcm.gui_sink { type file slave.pcm null file "/tmp/selected.raw" format raw }\n')
    # Eight seconds of a deterministic stereo integer pattern with distinct channels.
    block = b"".join(struct.pack("<hh", i-512, 511-i) for i in range(1024))
    payload = block * 375
    with wave.open(str(TRACK),"wb") as wav:
        wav.setparams((2,2,48000,0,"NONE","not compressed"))
        wav.writeframes(payload)
    return payload


def trial(gui, payload):
    target("0 entries. Selected: none")
    wid = observe.run(observe.XDO,"search","--name","^Earph$").stdout.splitlines()[-1]
    assert int(observe.run(observe.XDO,"getwindowpid",wid).stdout)==gui.pid
    observe.run(observe.XDO,"windowsize",wid,"1280","1920")
    observe.run(observe.XDO,"windowfocus","--sync",wid)
    initial=state_at("first_launch",lambda s:s["transport"]=="idle" and s["output"] is None and s["muted"])
    assert not initial["output_consented"]
    owner_pids = packaged_owners()
    assert len(owner_pids) == 1
    photo("first-launch",["0 entries. Selected: none","Transport: Idle"])
    fill("File path",str(TRACK))
    click("Add file")
    target("1: Local release proof.wav",prefix=True)
    click("Select","push button")
    queue=observe.wait_for(lambda: (lambda q:q if q and q.get("selected") else None)(public("queue.get",offset=0,limit=8)))
    assert queue["total"]==1 and queue["selected"]==queue["entries"][0]["id"] and queue["entries"][0]["path"]==str(TRACK)
    photo("selected-track",["1: Local release proof.wav","1 entries. Selected:"])
    click("Output / Safety","toggle button")
    click("ALSA","toggle button")
    fill("Endpoint","missing_gui_sink")
    fill("Configured device ID","private-file")
    fill("Configured profile ID","local")
    fill("Period frames","512")
    fill("Buffer frames","4096")
    click("Select output")
    state_at("unavailable_selected",lambda s:(s.get("output") or {}).get("endpoint")=="missing_gui_sink" and not s["output_consented"])
    click("Approve current output")
    state_at("first_consent", lambda s:s["output_consented"])
    click("Start selected local queue")
    failure=state_at("safe_failure", lambda s: s["transport"]=="failed" and s["muted"] and not s["output_consented"])
    assert failure["error"] in ("DEVICE_UNAVAILABLE","OUTPUT_FAULT")
    photo("recovery",["Transport: Failed","Check the connection or wait until"])
    click("Stop","push button")
    state_at("retired_failure",lambda s:s["transport"]=="idle" and s["session_id"] is None and s["muted"])
    after_stop = public("queue.get", offset=0, limit=8)
    assert after_stop["selected"] == queue["selected"] and after_stop["entries"][0]["id"] == queue["selected"]
    fill("Endpoint","gui_sink")
    click("Select output")
    state_at("replacement_selected",lambda s:(s.get("output") or {}).get("endpoint")=="gui_sink" and not s["output_consented"])
    fill("Software level (millidecibels)","0")
    fill("Ramp frames","0")
    click("Set software level")
    state_at("unity",lambda s:not s["software_gain_zero"] and s["software_gain_db"]==0)
    click("Approve current output")
    state_at("second_consent",lambda s:s["output_consented"])
    click("Start selected local queue")
    prepared=state_at("prepared",lambda s:s["muted"] and s["transport"]=="buffering" and (s.get('playback') or {}).get('backend'))
    assert prepared["playback"]["submitted_frames"]==0
    click("Signal Path / Recovery","toggle button")
    click("Read diagnostic signal path")
    target("Requested source: ",prefix=True)
    photo("signal-path",["Requested output: ","Backend: Alsa; client format: ","Consumption boundary: "])
    click("Output / Safety","toggle button")
    click("Unmute current output")
    playing=state_at("playing",lambda s:s["transport"]=="playing" and not s["muted"] and s["playback"]["submitted_frames"]>0)
    photo("playing",["Transport: Playing","Source position: "])
    state_at("ended",lambda s:s["transport"]=="idle")
    captured=CAPTURE.read_bytes()
    assert captured==payload, (len(captured),len(payload))
    click("Quit","push button")
    assert gui.wait(timeout=12)==0
    original_owner=initial["owner_id"]
    assert all(s["owner_id"]==original_owner for s in states.values())
    observe.wait_for(lambda: not packaged_owners())
    assert public("state.get") is None
    return {"frames":len(payload)//4,"bytes":len(payload),"expected_sha256":hashlib.sha256(payload).hexdigest(),
            "capture_sha256":hashlib.sha256(captured).hexdigest(),"wav_sha256":hashlib.sha256(TRACK.read_bytes()).hexdigest(),
            "queue_entry_before_failure":queue["selected"],"queue_entry_after_stop":after_stop["selected"],
            "playing_entry":playing["active_entry_id"],"packaged_owners_before_quit":len(owner_pids),"packaged_owners_after_quit":0,
            "first_observed_playing_submission":playing["playback"]["submitted_frames"],"gui_exit":gui.returncode}


def main():
    assert not RUNTIME.exists()
    bus=Gio.bus_get_sync(Gio.BusType.SESSION,None)
    bus.call_sync("org.a11y.Bus","/org/a11y/bus","org.freedesktop.DBus.Properties","Set",GLib.Variant("(ssv)",("org.a11y.Status","IsEnabled",GLib.Variant("b",True))),None,Gio.DBusCallFlags.NONE,5000,None)
    payload=setup()
    with (OUT/"desktop.log").open("w") as log:
        gui=subprocess.Popen([BIN/"earph-desktop"], stdout=log,stderr=log)
        try:
            measurement=trial(gui,payload)
            (OUT/"observation.json").write_text(json.dumps({"actions":actions,"screens":screens,"states":states,"measurement":measurement},indent=2)+"\n")
        except Exception:
            (OUT/"visible-on-failure.json").write_text(json.dumps([(n.get_role_name(),observe.label(n)) for n in observe.walk(Atspi.get_desktop(0))],indent=2))
            (OUT/"partial.json").write_text(json.dumps({"actions":actions,"states":states},indent=2))
            raise
        finally:
            if gui.poll() is None:
                gui.terminate()
                gui.wait(timeout=6)

if __name__ == "__main__":
    main()
