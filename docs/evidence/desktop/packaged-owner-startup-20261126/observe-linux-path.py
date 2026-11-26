# ABOUTME: Exercises startup and a second manual launch under a non-UTF-8 package directory.
# ABOUTME: Verifies each private owner and its shutdown through the native window and CLI.
import json
import os
from pathlib import Path
import subprocess

import observe

CLI = Path("/binset/bin/earph")
PACKAGE = Path("/binset") / os.fsdecode(b"packaged-\x80")
observe.XDO = "/usr/bin/xdotool"
env = dict(os.environ, EARPH_RUNTIME="/tmp/owner")


def click(label):
    widget = observe.wait_for(lambda: observe.widget(label))
    bounds = widget.get_component_iface().get_extents(observe.Atspi.CoordType.SCREEN)
    assert bounds.width > 0 and bounds.height > 0
    observe.run(observe.XDO, "mousemove", str(bounds.x + bounds.width // 2),
                str(bounds.y + bounds.height // 2), "click", "1")


def processes():
    result = []
    for exe in Path("/proc").glob("[0-9]*/exe"):
        try:
            if exe.readlink() == PACKAGE / "earph-engine":
                result.append(int(exe.parent.name))
        except (FileNotFoundError, PermissionError):
            pass
    return result


def labels():
    return [observe.label(node) for node in observe.walk(observe.Atspi.get_desktop(0))]


def owner_with_transport(transport):
    names = labels()
    assert not any("Owner executable must be an absolute path" in name for name in names), names
    assert not any("Cannot launch owner" in name for name in names), names
    if "Connected: last observed owner state" not in names or len(processes()) != 1:
        return None
    reply = subprocess.run([CLI, "status", "--json"], env=env, capture_output=True, timeout=4)
    if reply.returncode == 3:
        return None
    reply.check_returncode()
    status = json.loads(reply.stdout)
    assert status["transport"] == transport and status["muted"], status
    assert not status["output_consented"]
    assert all(status[k] is None for k in ("session_id", "output", "source", "playback", "error"))
    return status


bus = observe.Gio.bus_get_sync(observe.Gio.BusType.SESSION, None)
bus.call_sync("org.a11y.Bus", "/org/a11y/bus", "org.freedesktop.DBus.Properties", "Set",
              observe.GLib.Variant("(ssv)", ("org.a11y.Status", "IsEnabled", observe.GLib.Variant("b", True))),
              None, observe.Gio.DBusCallFlags.NONE, 5000, None)
with Path("/results/window.log").open("w") as log:
    gui = subprocess.Popen([PACKAGE / "earph-desktop"], env=env, stdout=log, stderr=log)
    try:
        original = observe.wait_for(lambda: owner_with_transport("idle"))
        assert original["revision"] == 0
        click("Connect")
        click("Disconnect")
        subprocess.run([CLI, "quit"], env=env, capture_output=True, check=True, timeout=10)
        observe.wait_for(lambda: not processes() and any("Host observation: Exited" in n for n in labels()))
        click("Start local engine")
        replacement = observe.wait_for(lambda: owner_with_transport("paused"))
        assert replacement["owner_id"] != original["owner_id"]
        print(f'Initial revision {original["revision"]}, restarted revision {replacement["revision"]}')
        click("Quit")
        assert gui.wait(timeout=12) == 0
        observe.wait_for(lambda: not processes())
        print("Automatic and manual launches used the exact adjacent engine. Both owners exited.")
    finally:
        if gui.poll() is None:
            gui.terminate()
            gui.wait(timeout=5)
