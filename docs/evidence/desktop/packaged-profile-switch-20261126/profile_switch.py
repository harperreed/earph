# ABOUTME: Switches two named profiles with visible controls in the uninstalled Ubuntu player.
# ABOUTME: Compares each displayed choice with the muted session's exact applied profile and cap.
from collections import namedtuple
import hashlib
import json
from pathlib import Path
import re
import subprocess
import time
import wave

import observe
import playback_window as ui
from observe import Atspi, Gio, GLib

PROFILES = (
    ("listening-a", "Quiet listening A", -20),
    ("listening-b", "Quiet listening B", -30),
)


def fixture():
    Path("/tmp/local.conf").write_text(
        'pcm.null { type null }\n'
        'pcm.gui_sink { type file slave.pcm null file "/tmp/selected.raw" format raw }\n'
    )
    with wave.open(str(ui.TRACK), "wb") as wav:
        wav.setparams((2, 3, 48000, 0, "NONE", "not compressed"))
        wav.writeframes(bytes(48000 * 8 * 6))


# AccessKit exposes a single coherent tree through the standard AT-SPI cache.
# Querying a large profile form one object at a time can consume the prepare token's lifetime.
Rect = namedtuple("Rect", "x y width height")
Widget = namedtuple("Widget", "label role enabled box path")
access_bus = None
access_destination = None
roles = {"label": Atspi.Role.LABEL, "entry": Atspi.Role.ENTRY, "toggle button": Atspi.Role.TOGGLE_BUTTON,
         "push button": Atspi.Role.PUSH_BUTTON}


def call(connection, destination, path, interface, method, arguments=None):
    return connection.call_sync(destination, path, interface, method, arguments, None,
                                Gio.DBusCallFlags.NONE, 10000, None).unpack()[0]


def connect_accessibility(pid):
    global access_bus, access_destination
    session = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    address = call(session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus", "GetAddress")
    flags = Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION
    access_bus = Gio.DBusConnection.new_for_address_sync(address, flags, None, None)
    def find_application():
        names = call(access_bus, "org.freedesktop.DBus", "/org/freedesktop/DBus",
                     "org.freedesktop.DBus", "ListNames")
        for name in names:
            if name.startswith(":") and call(access_bus, "org.freedesktop.DBus", "/org/freedesktop/DBus",
                                             "org.freedesktop.DBus", "GetConnectionUnixProcessID",
                                             GLib.Variant("(s)", (name,))) == pid:
                return name
        return None
    access_destination = observe.wait_for(find_application)


def accessible(path, interface, method, arguments=None):
    return call(access_bus, access_destination, path, "org.a11y.atspi." + interface, method, arguments)


def lookup(label, role=None, prefix=False):
    for item in accessible("/org/a11y/atspi/cache", "Cache", "GetItems"):
        name, kind = item[6], item[7]
        if (name.startswith(label) if prefix else name == label) and (role is None or kind == roles[role]):
            path = item[0][1]
            try:
                coords = accessible(path, "Component", "GetExtents", GLib.Variant("(u)", (int(Atspi.CoordType.SCREEN),)))
            except GLib.Error as error:
                if "UnknownObject" in error.message or "Unknown object" in error.message or path in error.message:
                    return None
                raise
            bit = int(Atspi.StateType.ENABLED)
            enabled = bool(item[9][bit // 32] & (1 << (bit % 32)))
            return Widget(name, next((r for r, k in roles.items() if k == kind), str(kind)),
                          enabled, Rect(*coords), path)
    return None


def visible_widget(label, role=None, prefix=False):
    nav = observe.wait_for(lambda: lookup("Profiles / DSP", "toggle button"))
    top = nav.box.y + nav.box.height
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        item = lookup(label, role, prefix)
        if item:
            middle = item.box.y + item.box.height // 2
            if item.box.width > 0 and item.box.height > 0 and top < middle < 1910:
                return item
            accessible(item.path, "Component", "ScrollTo", GLib.Variant("(u)", (int(Atspi.ScrollType.ANYWHERE),)))
        time.sleep(.08)
    raise AssertionError(f"Window did not show {label}")


def reveal(label, role=None, prefix=False):
    return visible_widget(label, role, prefix).label


def press(label):
    item = visible_widget(label, "push button")
    assert item.enabled and accessible(item.path, "Action", "GetName", GLib.Variant("(i)", (0,))) == "click"
    assert accessible(item.path, "Action", "DoAction", GLib.Variant("(i)", (0,)))
    ui.actions.append({"accessibility_click": label, "role": item.role, "bounds": list(item.box),
                       "monotonic_ns": time.monotonic_ns()})
    print("ACTIVATE", label, flush=True)


def click(label, role=None):
    def geometry():
        view = lookup(label, role)
        return (view.role, view.box) if view and view.enabled else None

    # A navigation click can immediately destroy the originating widget.
    widget_role, box = observe.wait_for(geometry)
    x, y = box.x + min(10, box.width // 2), box.y + box.height // 2
    assert box.width > 0 and box.height > 0 and 0 <= x < 1350 and 0 <= y < 1920
    observe.run(observe.XDO, "mousemove", str(x), str(y), "click", "1")
    ui.actions.append({"click": label, "role": widget_role, "bounds": [box.x, box.y, box.width, box.height]})
    print("CLICK", label, flush=True)


def tab(label):
    # An outstanding receipt can move the navigation row between layout and click.
    for _ in range(3):
        if lookup(label, "label"):
            return
        click(label, "toggle button")
        try:
            observe.wait_for(lambda: lookup(label, "label"), timeout=3)
            return
        except TimeoutError:
            continue
    raise AssertionError(f"Could not open {label}")


def fill(label, value):
    def current():
        entry = lookup(label, "entry")
        if entry:
            return accessible(entry.path, "Text", "GetText", GLib.Variant("(ii)", (0, -1)))
        return None

    for _ in range(2):
        click(label, "entry")
        time.sleep(.2)
        observe.run(observe.XDO, "key", "ctrl+a")
        time.sleep(.15)
        observe.run(observe.XDO, "type", "--delay", "30", "--clearmodifiers", "--", value)
        try:
            observe.wait_for(lambda: current() == value, timeout=2)
            ui.actions.append({"field": label, "typed": value, "observed_value": value})
            return
        except TimeoutError:
            continue
    raise AssertionError((label, "expected", value, "displayed", current()))


def action(label, role="push button", prefix=False):
    click(reveal(label, role, prefix), role)


def field(label, value):
    reveal(label, "entry")
    fill(label, value)


def prepare_session():
    fill("File path", str(ui.TRACK))
    click("Add file")
    ui.target("1: Local release proof.wav", prefix=True)
    click("Select", "push button")
    queue = observe.wait_for(lambda: (lambda q: q if q and q["selected"] else None)(
        ui.public("queue.get", offset=0, limit=8)))
    ui.target(f"1 entries. Selected: {queue['selected']}")
    tab("Output / Safety")
    click("ALSA", "toggle button")
    for label, value in (("Endpoint", "gui_sink"), ("Configured device ID", "private-file"),
                         ("Configured profile ID", "local"), ("Period frames", "256"),
                         ("Buffer frames", "1024")):
        fill(label, value)
    click("Select output")
    ui.state_at("selected_output", lambda s: (s.get("output") or {}).get("endpoint") == "gui_sink")
    click("Approve current output")
    ui.state_at("initial_consent", lambda s: s["output_consented"])
    click("Start selected local queue")
    live = ui.state_at("muted_open", lambda s: s["transport"] == "buffering" and s["muted"]
                       and (s.get("playback") or {}).get("backend"))
    assert live["session_id"] and not live["configured_profile"]
    assert live["playback"]["submitted_frames"] == 0
    return live


def create_profile(key, name, cap):
    action("New plain profile draft")
    field("Profile ID", key)
    field("Profile name", name)
    action("Profile ALSA", "toggle button")
    field("Profile configured device ID", "private-file")
    field("Profile software cap (millidecibels)", str(cap * 1000))
    revision = ui.public("state.get")["revision"]
    action("Create profile")
    ui.state_at(f"saved_{key}", lambda s: s["revision"] > revision and s["configured_profile"] is None)
    action("Refresh profiles")
    row = reveal(f"{name} · {key} · revision 1 · ", prefix=True)
    digest = re.fullmatch(re.escape(f"{name} · {key} · revision 1 · ") + r"([0-9a-f]{64})", row)
    assert digest, row
    return row, {"id": key, "revision": 1, "profile_sha256": digest[1]}


def activate(profile, row, reference, old, live):
    key, _, cap = profile
    if old:
        tab("Output / Safety")
        click("Approve current output")
        ui.state_at("renewed_consent", lambda s: s["output_consented"] and s["configured_profile"] == old)
    tab("Profiles / DSP")
    action(row, "toggle button")
    action("Get selected profile")
    reveal(f"Observed saved profile: {key} revision 1 hash {reference['profile_sha256']}", prefix=True)
    action("Load selected profile into draft")
    loaded = ui.public("state.get")
    assert loaded["configured_profile"] == old and loaded["muted"]
    started = time.monotonic_ns()
    press("Prepare selected profile")
    # Wait for the fresh candidate. Only Apply may change the configured profile.
    token = observe.wait_for(lambda: lookup("Prepared token: ", "label", prefix=True))
    prepared = ui.public("state.get")
    assert prepared["configured_profile"] == old and prepared["muted"]
    ui.states[f"prepared_{key}"] = prepared
    press("Apply prepared profile")
    ui.actions[-1]["since_prepare_click_ms"] = (time.monotonic_ns() - started) // 1_000_000
    ui.actions[-1]["prepared_token"] = token.label.split(";", 1)[0]
    applied = ui.state_at(f"applied_{key}", lambda s: s["configured_profile"] == reference)
    assert applied["volume_policy"]["software_cap_db"] == cap
    assert applied["muted"] and not applied["output_consented"]
    assert applied["session_id"] == live["session_id"] and applied["owner_id"] == live["owner_id"]
    assert applied["output"]["endpoint"] == "gui_sink" and applied["output"]["profile_id"] == key
    assert applied["active_entry_id"] == live["active_entry_id"] and applied["playback"]["submitted_frames"] == 0
    assert applied["graph_epoch"] > prepared["graph_epoch"]
    tab("Signal Path / Recovery")
    painted = reveal("Configured profile intent:", prefix=True)
    assert key in painted, painted
    ui.photo(key, ["Configured profile intent:", "Requested output:"])
    return reference


def run(gui):
    ui.target("0 entries. Selected: none")
    window = observe.run(observe.XDO, "search", "--name", "^Earph$").stdout.splitlines()[-1]
    assert int(observe.run(observe.XDO, "getwindowpid", window).stdout) == gui.pid
    observe.run(observe.XDO, "windowsize", window, "1280", "1920")
    observe.run(observe.XDO, "windowfocus", "--sync", window)
    connect_accessibility(gui.pid)
    initial = ui.state_at("initial", lambda s: s["transport"] == "idle" and not s["output"])
    assert initial["muted"] and not initial["output_consented"] and len(ui.packaged_owners()) == 1
    live = prepare_session()
    tab("Profiles / DSP")
    records = [create_profile(*p) for p in PROFILES]
    assert records[0][1]["profile_sha256"] != records[1][1]["profile_sha256"]
    current = None
    for profile, (row, reference) in zip(PROFILES, records):
        current = activate(profile, row, reference, current, live)
    click("Quit", "push button")
    assert gui.wait(timeout=12) == 0
    observe.wait_for(lambda: not ui.packaged_owners())
    assert ui.public("state.get") is None
    capture = ui.CAPTURE.read_bytes()
    assert len(capture) == 0
    return {"applied_profiles": [record for _, record in records],
            "capture_bytes": len(capture), "capture_sha256": hashlib.sha256(capture).hexdigest(),
            "fixture_sha256": hashlib.sha256(ui.TRACK.read_bytes()).hexdigest(),
            "gui_exit": gui.returncode, "packaged_owners_after_quit": 0}


def main():
    assert not ui.RUNTIME.exists()
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    bus.call_sync("org.a11y.Bus", "/org/a11y/bus", "org.freedesktop.DBus.Properties", "Set",
                  GLib.Variant("(ssv)", ("org.a11y.Status", "IsEnabled", GLib.Variant("b", True))),
                  None, Gio.DBusCallFlags.NONE, 5000, None)
    fixture()
    with (ui.OUT / "desktop.log").open("w") as log:
        gui = subprocess.Popen([ui.BIN / "earph-desktop"], stdout=log, stderr=log)
        result = {"actions": ui.actions, "states": ui.states, "screens": ui.screens}
        try:
            result["measurement"] = run(gui)
            (ui.OUT / "observation.json").write_text(json.dumps(result, indent=2) + "\n")
        except Exception:
            (ui.OUT / "partial.json").write_text(json.dumps(result, indent=2) + "\n")
            try:
                visible = [(n.get_role_name(), observe.label(n)) for n in observe.walk(Atspi.get_desktop(0))]
                (ui.OUT / "visible-on-failure.json").write_text(json.dumps(visible, indent=2) + "\n")
            except GLib.Error as error:
                print("Could not read the closing accessibility tree:", error, flush=True)
            raise
        finally:
            if gui.poll() is None:
                gui.terminate()
                gui.wait(timeout=6)


main()
