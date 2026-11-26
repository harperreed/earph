# ABOUTME: Click Attach and read the rendered connection, idle state and named queue row.
# ABOUTME: Compare a real private owner across friendly CLI reads and one fenced queue append.
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import time
import wave

import observe
from observe import Atspi, Gio, GLib, click, label, request, run, wait_for, walk, widget

BIN = Path("/binset/bin")
RUNTIME = "/tmp/owner"
RESULTS = Path("/results")
observe.ENGINE = str(BIN / "earph-engine")
observe.XDO = "/usr/bin/xdotool"


def state(owner, starting=False):
    command = [BIN / "earph", "--runtime", RUNTIME, "status", "--json"]
    raw = subprocess.run(command, capture_output=True, text=True, timeout=5)
    if starting and raw.returncode == 3 and owner.poll() is None:
        print("Owner startup read:", raw.stderr.strip(), flush=True)
        return None
    assert raw.returncode == 0, (raw.returncode, raw.stdout, raw.stderr)
    reply = json.loads(raw.stdout)
    assert reply["transport"] == "idle" and reply["muted"] and not reply["output_consented"], reply
    assert all(reply[k] is None for k in ["session_id", "source", "output", "output_id", "playback", "error"])
    engines = []
    for exe in Path("/proc").glob("[0-9]*/exe"):
        try:
            if exe.readlink() == BIN / "earph-engine":
                engines.append(int(exe.parent.name))
        except (FileNotFoundError, PermissionError):
            pass
    assert engines == [owner.pid], engines
    return reply


def bounds(node):
    box = node.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
    assert box.width > 0 and box.height > 0
    return [box.x, box.y, box.width, box.height]


def prefix(text):
    return next((n for n in walk(Atspi.get_desktop(0)) if label(n).startswith(text)), None)


def photograph(name, labels):
    # The private X server owns the exported screen. Keep the pixels and the native widget geometry together.
    time.sleep(.2)
    widgets = []
    for text in labels:
        node = wait_for(lambda: prefix(text))
        widgets.append({"label": label(node), "bounds": bounds(node)})
    path = RESULTS / (name + ".xwd")
    shutil.copyfile("/tmp/fb/Xvfb_screen0", path)
    return {"widgets": widgets, "frame_sha256": hashlib.sha256(path.read_bytes()).hexdigest()}


def trial(owner, gui, initial):
    owner_id = initial["owner_id"]
    wait_for(lambda: widget("Runtime directory", "entry"))
    wid = run(observe.XDO, "search", "--name", "^Earph$").stdout.strip().splitlines()[-1]
    assert run(observe.XDO, "getwindowpid", wid).stdout.strip() == str(gui.pid)
    run(observe.XDO, "windowsize", wid, "1240", "900")
    run(observe.XDO, "windowfocus", "--sync", wid)
    wait_for(lambda: prefix("Disconnected or outcome unknown"))
    click(wait_for(lambda: widget("Runtime directory", "entry")))
    run(observe.XDO, "key", "ctrl+a")
    run(observe.XDO, "type", "--clearmodifiers", RUNTIME)
    attach = wait_for(lambda: widget("Attach"))
    assert attach.get_role() == Atspi.Role.PUSH_BUTTON, attach.get_role_name()
    attach_box = bounds(attach)
    role_name = attach.get_role_name()
    click(attach)
    connected = "Connected: last observed owner state"
    transport = "Transport: Idle"
    wait_for(lambda: widget(connected))
    revision = lambda n: f"Owner: {owner_id} · Session: none · Zone: main · Revision: {n}"
    wait_for(lambda: widget(revision(initial["revision"])))
    wait_for(lambda: widget("Attached path: " + RUNTIME))
    attached = state(owner)
    assert attached["owner_id"] == owner_id and attached["revision"] == initial["revision"]
    photos = {"connected": photograph("connected", [connected, transport, "Attached path: "])}
    queue_tab = wait_for(lambda: widget("Queue"))
    assert queue_tab.get_role() == Atspi.Role.TOGGLE_BUTTON, queue_tab.get_role_name()
    click(queue_tab)
    before_count = "0 entries. Selected: none"
    wait_for(lambda: widget(before_count))
    photos["empty"] = photograph("empty", [before_count])
    fixture = Path("/tmp/Packaging proof.wav")
    with wave.open(str(fixture), "wb") as wav:
        wav.setparams((1, 2, 48000, 8, "NONE", "not compressed"))
        wav.writeframes(bytes(16))
    receipt = observe.send(request("queue.append", "packaged-gui-append", attached, path=str(fixture)))
    assert receipt["revision"] == initial["revision"] + 1
    queue = observe.send(request("queue.get", "packaged-gui-queue", offset=0, limit=1))["result"]["value"]
    assert queue["total"] == 1 and queue["entries"][0]["path"] == str(fixture), queue
    row = f'1: {fixture.name} ({queue["entries"][0]["id"]})'
    after_count = "1 entries. Selected: none"
    wait_for(lambda: widget(revision(receipt["revision"])))
    wait_for(lambda: widget(after_count))
    wait_for(lambda: widget(row))
    photos["queue"] = photograph("queue", [after_count, row, transport])
    final = state(owner)
    assert final["owner_id"] == owner_id and final["revision"] == receipt["revision"]
    return {"clicked_attach_bounds": attach_box, "native_attach_role": role_name, "frames": photos, "same_owner_in_three_cli_reads": True,
            "gui_matched_owner_id_and_revision_before_and_after_append": True, "engine_process_counts": [1, 1, 1],
            "cli_idle_muted_without_consent": True, "revisions": [s["revision"] for s in (initial, attached, final)],
            "file_sha256": hashlib.sha256(fixture.read_bytes()).hexdigest(), "queue_append_status": receipt["status"],
            "cli_readback_row": row, "x11_window_pid_matched_packaged_gui": True}


def main():
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    bus.call_sync("org.a11y.Bus", "/org/a11y/bus", "org.freedesktop.DBus.Properties",
                  "Set", GLib.Variant("(ssv)", ("org.a11y.Status", "IsEnabled", GLib.Variant("b", True))),
                  None, Gio.DBusCallFlags.NONE, 5000, None)
    with (RESULTS / "owner.log").open("w") as owner_log, (RESULTS / "desktop.log").open("w") as gui_log:
        owner = subprocess.Popen([observe.ENGINE, "owner", "--runtime", RUNTIME], stdout=owner_log, stderr=owner_log)
        gui = None
        try:
            wait_for(lambda: Path(RUNTIME, "endpoint.json").is_file())
            initial = wait_for(lambda: state(owner, starting=True))
            gui = subprocess.Popen([BIN / "earph-desktop"], stdout=gui_log, stderr=gui_log)
            try:
                result = trial(owner, gui, initial)
            except Exception:
                shutil.copyfile("/tmp/fb/Xvfb_screen0", RESULTS / "failure.xwd")
                nodes = [(n.get_role_name(), label(n)) for n in walk(Atspi.get_desktop(0))]
                (RESULTS / "visible-on-failure.json").write_text(json.dumps(nodes, indent=2))
                raise
            gui.terminate()
            gui.wait(timeout=5)
            quit_reply = run(BIN / "earph", "--runtime", RUNTIME, "quit")
            assert quit_reply.stdout.strip() == "Engine stopped" and owner.wait(timeout=6) == 0
            result["cli_quit_acknowledged_and_owner_exit_zero"] = True
            (RESULTS / "observation.json").write_text(json.dumps(result, indent=2) + "\n")
        finally:
            for child in (gui, owner):
                if child is not None and child.poll() is None:
                    child.terminate()
                    child.wait(timeout=5)


if __name__ == "__main__":
    main()
