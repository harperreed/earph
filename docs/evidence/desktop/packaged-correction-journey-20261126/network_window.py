# ABOUTME: Joins and leaves the private configured Music Assistant server through the packaged GUI.
# ABOUTME: Verifies the displayed owner and visible actions while the server fixture checks delivered frames.
import json
from pathlib import Path
import subprocess

import observe
import playback_window as ui
from observe import Gio, GLib

ui.RUNTIME = Path("/owner")


def acknowledged(step):
    request = ui.OUT / "gui-action"
    return request.is_file() and request.read_text() == step


def run(gui):
    baseline = ui.public("state.get")
    assert baseline and baseline["transport"] == "idle" and baseline["muted"]
    assert baseline["output_consented"] and baseline["session_id"] is None
    ui.target("Owner: " + baseline["owner_id"], prefix=True)
    window = observe.run(observe.XDO, "search", "--name", "^Earph$").stdout.splitlines()[-1]
    assert int(observe.run(observe.XDO, "getwindowpid", window).stdout) == gui.pid
    observe.run(observe.XDO, "windowsize", window, "1280", "1920")
    observe.run(observe.XDO, "windowfocus", "--sync", window)
    ui.click("Output / Safety", "toggle button")
    for step, label in [("join", "Join configured Sendspin server"), ("leave", "Stop"),
                        ("rejoin", "Join configured Sendspin server"), ("leave-again", "Stop")]:
        observe.wait_for(lambda: acknowledged(step), timeout=70)
        current = ui.public("state.get")
        assert current["owner_id"] == baseline["owner_id"]
        assert current["muted"] == baseline["muted"]
        assert current["software_gain_db"] == baseline["software_gain_db"]
        if label == "Stop":
            source = current.get("sendspin_playback") or {}
            assert source.get("submitted_frames", 0) > 4800 and current["session_id"]
        else:
            assert current["session_id"] is None and current["output_consented"]
        ui.states[step] = current
        control = observe.wait_for(lambda: ui.search(label, "push button"))
        box = control.get_component_iface().get_extents(observe.Atspi.CoordType.SCREEN)
        if box.y < 0 or box.y + box.height > 1920:
            control.get_component_iface().scroll_to(observe.Atspi.ScrollType.ANYWHERE)
        ui.photo(step, [label, "Transport: "])
        ui.click(label, "push button")
        (ui.OUT / ("gui-" + step)).touch()
    observe.wait_for(lambda: (ui.OUT / "gui-retire").exists(), timeout=120)
    final = ui.public("state.get")
    assert final["owner_id"] == baseline["owner_id"] and final["session_id"] is None and final["muted"]
    ui.states["retired"] = final
    ui.click("Quit", "push button")
    assert gui.wait(timeout=12) == 0


def main():
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    bus.call_sync("org.a11y.Bus", "/org/a11y/bus", "org.freedesktop.DBus.Properties", "Set",
                  GLib.Variant("(ssv)", ("org.a11y.Status", "IsEnabled", GLib.Variant("b", True))),
                  None, Gio.DBusCallFlags.NONE, 5000, None)
    outcome = {"actions": ui.actions, "states": ui.states, "screens": ui.screens}
    with (ui.OUT / "gui/packaged-desktop.log").open("w") as log:
        gui = subprocess.Popen([ui.BIN / "earph-desktop"], stdout=log, stderr=log)
        try:
            run(gui)
            outcome["gui_exit"] = gui.returncode
        finally:
            (ui.OUT / "gui/window-observation.json").write_text(json.dumps(outcome, indent=2) + "\n")
            if gui.poll() is None:
                gui.terminate()
                gui.wait(timeout=8)


main()
