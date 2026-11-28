# ABOUTME: Exercises the packaged Linux Play button against a missing and a playable queue entry.
# ABOUTME: Compares the visible error and ordinary transport controls to the owner and PCM sink.
import hashlib
import json
from pathlib import Path
import subprocess
import wave

import observe
import playback_ui as ui
from gi.repository import Atspi, Gio, GLib


# AccessKit may retire a row while the owner publishes a new queue observation.
wait_original = observe.wait_for
def wait_for_read(probe, timeout=16):
    def read():
        try:
            return probe()
        except GLib.Error as error:
            if "no longer exists" in error.message or "UnknownObject" in error.message or "Unknown object" in error.message:
                return None
            raise
    return wait_original(read, timeout)
observe.wait_for = wait_for_read


def verify(name, predicate):
    last = {}
    def read():
        state = ui.public("state.get")
        if state:
            last.update({key:state.get(key) for key in ("transport","source","muted","error","output_consented","revision")})
        return state if state and predicate(state) else None
    try:
        state = observe.wait_for(read, 20)
    except TimeoutError:
        detail = ui.search("Action / connection error:", "label", prefix=True)
        print("LAST", name, last, observe.label(detail) if detail else None, flush=True)
        raise
    print("OBSERVED", name, state["transport"], flush=True)
    return state


def activate(label):
    def available():
        item = ui.search(label, "push button")
        if not item or not item.get_state_set().contains(Atspi.StateType.ENABLED):
            return None
        rect = item.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
        if not (rect.width > 0 and rect.height > 0 and 0 <= rect.y < 1920):
            item.get_component_iface().scroll_to(Atspi.ScrollType.ANYWHERE)
            return None
        return item
    item = observe.wait_for(available)
    assert item.get_action_iface().do_action(0)
    print("ACTIVATE", label, flush=True)


def set_field(label, value):
    ui.click(label, "entry")
    observe.run(observe.XDO, "key", "ctrl+a")
    observe.run(observe.XDO, "type", "--clearmodifiers", "--", value)


def add_track(path):
    set_field("File path", str(path))
    activate("Add file")
    ui.target("1. " + path.name)
    activate("Select")
    ui.target("Selected", "label")


def check(gui):
    ui.target("0 tracks", "label")
    wid = observe.run(observe.XDO, "search", "--name", "^Earph$").stdout.splitlines()[-1]
    assert int(observe.run(observe.XDO, "getwindowpid", wid).stdout) == gui.pid
    observe.run(observe.XDO, "windowsize", wid, "1280", "1920")
    observe.run(observe.XDO, "windowfocus", "--sync", wid)
    missing = Path("/tmp/Removed track.wav")
    add_track(missing)
    ui.click("Output / Safety", "toggle button")
    ui.click("ALSA", "toggle button")
    for label, value in (("Endpoint","gui_sink"),("Configured device ID","owned-file"),
                         ("Configured profile ID","local"),("Period frames","256"),("Buffer frames","1024")):
        set_field(label, value)
    activate("Select output")
    verify("selected", lambda s: (s.get("output") or {}).get("endpoint")=="gui_sink")
    activate("Approve current output")
    verify("approved", lambda s: s["output_consented"] and s["muted"])
    ui.click("Queue", "toggle button")
    activate("Play")
    failed = verify("missing", lambda s: s["transport"]=="failed" and s["muted"] and not s["output_consented"])
    ui.target("Couldn’t read this file", "label")
    def actionable():
        item = ui.search("Action / connection error:", "label", prefix=True)
        if item and "File not found" in observe.label(item):
            return observe.label(item)
        return None
    detail = observe.wait_for(actionable)
    assert not ui.CAPTURE.exists() or ui.CAPTURE.stat().st_size==0
    activate("Stop")
    verify("stopped-failed-track", lambda s: s["session_id"] is None and s["muted"])
    activate("Remove")
    ui.target("0 tracks", "label")
    add_track(ui.TRACK)
    ui.click("Output / Safety", "toggle button")
    activate("Approve current output")
    verify("reapproved", lambda s: s["output_consented"])
    set_field("Software level (millidecibels)", "-12000")
    set_field("Ramp frames", "0")
    activate("Set software level")
    verify("gain", lambda s: s["software_gain_db"]==-12.0)
    ui.click("Queue", "toggle button")
    activate("Play")
    playing = verify("playing", lambda s: s["transport"]=="playing" and not s["muted"] and s["playback"]["submitted_frames"]>0)
    ui.target("Playing", "label")
    activate("Pause")
    paused = verify("paused", lambda s: s["transport"]=="paused")
    ui.target("Paused", "label")
    ui.click("Output / Safety", "toggle button")
    set_field("Source frame", "48000")
    activate("Seek to source frame")
    seek = verify("seek", lambda s: (s.get("playback") or {}).get("source_position_frames")==48000)
    ui.click("Queue", "toggle button")
    activate("Play")
    resumed = verify("resumed", lambda s: s["transport"]=="playing" and not s["muted"] and s["playback"]["submitted_frames"]>0)
    ui.target("Playing", "label")
    ui.target("Pause", "push button")
    assert playing["session_id"]==paused["session_id"]==seek["session_id"]==resumed["session_id"]
    activate("Stop")
    stopped = verify("stopped", lambda s: s["session_id"] is None and s["muted"])
    captured = ui.CAPTURE.read_bytes()
    assert any(captured)
    assert not missing.exists() and ui.TRACK.is_file()
    activate("Quit")
    assert gui.wait(12)==0
    observe.wait_for(lambda: not ui.packaged_owners())
    result = {"file_error":failed["error"],"queue_row":"Couldn’t read this file","owner_detail":detail,
              "failure_muted":failed["muted"],"failure_consented":failed["output_consented"],"failed_pcm_bytes":0,
              "output_consented_after_recovery":playing["output_consented"],"gain_db":playing["software_gain_db"],
              "first_play_frames":playing["playback"]["submitted_frames"],"paused":paused["transport"],
              "seek_source_frame":seek["playback"]["source_position_frames"],"resumed_frames":resumed["playback"]["submitted_frames"],
              "same_session_after_resume":True,"capture_bytes":len(captured),"capture_sha256":hashlib.sha256(captured).hexdigest(),
              "nonzero_pcm":True,"final_transport":stopped["transport"],"final_muted":stopped["muted"],"quit_reaped_owner":True}
    (ui.OUT/"observations.json").write_text(json.dumps(result,indent=2)+"\n")


def main():
    assert not ui.RUNTIME.exists()
    bus=Gio.bus_get_sync(Gio.BusType.SESSION,None)
    bus.call_sync("org.a11y.Bus","/org/a11y/bus","org.freedesktop.DBus.Properties","Set",
                  GLib.Variant("(ssv)",("org.a11y.Status","IsEnabled",GLib.Variant("b",True))),
                  None,Gio.DBusCallFlags.NONE,5000,None)
    payload=ui.setup()
    with wave.open(str(ui.TRACK), "wb") as wav:
        wav.setparams((2,2,48000,0,"NONE","not compressed"))
        for _ in range(12):
            wav.writeframes(payload)
    with (ui.OUT/"desktop.log").open("w") as log:
        gui=subprocess.Popen([ui.BIN/"earph-desktop"],stdout=log,stderr=log)
        try:
            check(gui)
        finally:
            if gui.poll() is None:
                gui.terminate()
                gui.wait(8)


if __name__ == "__main__":
    main()
