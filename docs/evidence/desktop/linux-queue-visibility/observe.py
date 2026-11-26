# ABOUTME: Measures native AT-SPI state and queue labels from an independent owner append.
# ABOUTME: Separately timestamps the CLI receipt and GUI observation with a monotonic clock.
from concurrent.futures import ThreadPoolExecutor
from contextlib import nullcontext
import hashlib
import json
import os
import re
import subprocess
import time
import wave
from threading import Event, Thread
from pathlib import Path

import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, Gio, GLib

PIXELS = os.getenv("QUEUE_FRAMEBUFFER") == "1"

ENGINE = "/binset/earph-engine"
RUNTIME = "/tmp/owner"
XDO = "/x11/usr/bin/xdotool"
now = time.monotonic_ns


def run(*args):
    return subprocess.run(args, capture_output=True, text=True, check=True, timeout=5)


def wait_for(probe, timeout=16):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = probe()
        if result:
            return result
        time.sleep(.025)
    raise TimeoutError(str(probe))


def walk(node):
    yield node
    for index in range(node.get_child_count()):
        child = node.get_child_at_index(index)
        if child:
            yield from walk(child)


def label(node):
    return node.get_name() or ""


def widget(text, role=None):
    return next((node for node in walk(Atspi.get_desktop(0))
                 if label(node) == text and (role is None or node.get_role_name() == role)), None)


def act(node):
    action = node.get_action_iface()
    if action and action.get_n_actions() and action.do_action(0):
        return
    click(node)


def click(node):
    box = node.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
    assert box.width > 0 and box.height > 0
    run(XDO, "mousemove", "--sync", str(box.x + 8), str(box.y + box.height // 2), "click", "1")


def request(method, rid, basis=None, **fields):
    basis = basis or {}
    return {"schema_version": 1, "request_id": rid, "zone_id": "main",
            "owner_id": basis.get("owner_id"), "session_id": None,
            "expected_revision": basis.get("revision"), "payload": {"method": method, **fields}}


def send(envelope, expected=("applied",)):
    response = subprocess.run([ENGINE, "request", "--runtime", RUNTIME],
                              input=json.dumps(envelope) + "\n", capture_output=True, text=True, timeout=4)
    if response.returncode:
        raise RuntimeError((envelope["request_id"], response.returncode, response.stdout, response.stderr))
    receipt = json.loads(response.stdout)["receipt"]
    assert receipt["request_id"] == envelope["request_id"] and receipt["status"] in expected, receipt
    return receipt


def idle(revision):
    state = send(request("state.get", f"state-{revision}"))["result"]["value"]
    assert state["revision"] == revision and state["transport"] == "idle" and state["muted"]
    assert state["source"] is None and state["output"] is None and not state["output_consented"]
    return state


def timed_send(envelope):
    start = now()
    result = send(envelope)
    return start, now(), result


class VisibleQueue:
    """Read current native widget properties directly over the private accessibility bus."""

    def __init__(self, state, count, add):
        session = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        address = session.call_sync("org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus",
                                    "GetAddress", None, None, Gio.DBusCallFlags.NONE, 1000, None)
        flags = Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION
        self.bus = Gio.DBusConnection.new_for_address_sync(address.unpack()[0], flags, None, None)
        self.app = count.app.bus_name
        self.parent = count.get_parent().path
        self.index = count.get_index_in_parent()
        self.count = count.path
        self.state = state.path
        self.add = add.path
        self.add_index = add.get_index_in_parent()

    def call(self, path, interface, method, args=None):
        return self.bus.call_sync(self.app, path, interface, method, args, None,
                                  Gio.DBusCallFlags.NONE, 1000, None).unpack()[0]

    def name(self, path):
        return self.call(path, "org.freedesktop.DBus.Properties", "Get",
                         GLib.Variant("(ss)", ("org.a11y.atspi.Accessible", "Name")))

    def visible_name(self, path):
        try:
            return self.name(path)
        except GLib.Error as error:
            if Gio.DBusError.get_remote_error(error) == "org.freedesktop.DBus.Error.UnknownObject":
                return ""
            raise

    def locate(self, prior, index, matches):
        value = self.visible_name(prior)
        if matches(value):
            return prior, value
        children = self.call(self.parent, "org.a11y.atspi.Accessible", "GetChildren")
        for _, path in children[max(0, index - 3):index + 5]:
            value = self.visible_name(path)
            if matches(value):
                return path, value
        return prior, ""

    def fresh(self, expected):
        self.count, value = self.locate(self.count, self.index, lambda name: " entries. Selected: " in name)
        if value != expected:
            return False
        self.add, value = self.locate(self.add, self.add_index, lambda name: name == "Add file")
        if not value:
            return False
        try:
            states = self.call(self.add, "org.a11y.atspi.Accessible", "GetState")
        except GLib.Error as error:
            if Gio.DBusError.get_remote_error(error) == "org.freedesktop.DBus.Error.UnknownObject":
                return False
            raise
        bit = int(Atspi.StateType.ENABLED)
        return bool(states[bit // 32] & (1 << (bit % 32)))


class Framebuffer:
    """Keep changed frames from a private X11 crop until the final widget bounds are known."""

    def __init__(self):
        self.ready, self.stop = Event(), Event()
        self.frames = []
        self.error = None
        self.thread = Thread(target=self.capture, daemon=True)
        self.thread.start()
        assert self.ready.wait(4) and self.error is None, self.error

    def capture(self):
        try:
            gi.require_version("Gdk", "3.0")
            from gi.repository import Gdk
            from PIL import Image
            root = Gdk.get_default_root_window()
            previous = None
            while not self.stop.is_set():
                begin = now()
                pixels = Gdk.pixbuf_get_from_window(root, 0, 0, 640, 720)
                end = now()
                raw = pixels.get_pixels()
                digest = hashlib.sha256(raw).digest()
                if digest != previous:
                    assert len(self.frames) < 128, "frame capacity exceeded"
                    image = Image.frombytes("RGB", (640, 720), raw, "raw", "RGB", pixels.get_rowstride())
                    self.frames.append((begin, end, image))
                    previous = digest
                self.ready.set()
                self.stop.wait(.008)
        except Exception as exc:
            self.error = exc
            self.ready.set()

    def finish(self):
        self.stop.set()
        self.thread.join(timeout=3)
        assert not self.thread.is_alive() and self.error is None, self.error

    def match(self, boxes, start):
        from PIL import ImageStat
        for x, y, w, h in boxes:
            assert x >= 0 and y >= 0 and w > 0 and h > 0 and x + w <= 640 and y + h <= 720
        def patches(image):
            return [image.crop((x, y, x + w, y + h)) for x, y, w, h in boxes]
        final = patches(self.frames[-1][2])
        assert all(max(ImageStat.Stat(patch).stddev) > 3 for patch in final), "blank final widget crop"
        expected = [p.tobytes() for p in final]
        assert [p.tobytes() for p in patches(self.frames[0][2])] != expected, "old pixels match new revision"
        for begin, end, image in self.frames:
            if [p.tobytes() for p in patches(image)] == expected:
                assert end > start
                return end - start
        raise AssertionError("missing final pixels")


def measure(executor, playback):
    fixture = "/tmp/silence.wav"
    with wave.open(fixture, "wb") as wav:
        wav.setparams((1, 2, 48000, 8, "NONE", "not compressed"))
        wav.writeframes(bytes(16))
    wait_for(lambda: widget("Runtime directory", "entry"))
    win = run(XDO, "search", "--name", "Earph").stdout.strip().splitlines()[-1]
    run(XDO, "windowsize", win, "1240", "900")
    run(XDO, "windowfocus", "--sync", win)
    click(wait_for(lambda: widget("Runtime directory", "entry")))
    run(XDO, "key", "ctrl+a")
    run(XDO, "type", "--clearmodifiers", RUNTIME)
    act(wait_for(lambda: widget("Attach", "button")))
    wait_for(lambda: widget("Connected: last observed owner state"))
    basis = playback.start() if playback else idle(0)
    initial_entries = 1 if playback else 0
    selected = basis["active_entry_id"] if playback else "none"
    initial_queue = f"{initial_entries} entries. Selected: {selected}"
    act(wait_for(lambda: widget("Queue", "toggle button")))
    wait_for(lambda: widget(initial_queue))
    # Direct reads of stable native label nodes avoid whole-tree traversal during timing.
    desktop = Atspi.get_desktop(0)
    state_node = next(n for n in walk(desktop) if label(n).startswith("Owner: "))
    count_node = widget(initial_queue)
    view = VisibleQueue(state_node, count_node, widget("Add file", "button"))
    bounds = count_node.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
    assert 0 <= bounds.y < 900 and bounds.width > 0
    wait_for(lambda: view.fresh(initial_queue) and view.name(view.state).endswith(f"Revision: {basis['revision']}"))
    rows = []
    for trial in range(24):
        revision = basis["revision"] + 1
        expected_state = re.sub(r"Revision: \d+$", f"Revision: {revision}", view.name(view.state))
        expected_queue = f"{initial_entries + trial + 1} entries. Selected: {selected}"
        assert expected_state.endswith(f"Revision: {revision}")
        time.sleep(((trial * 73) % 451) / 1000)
        envelope = request("queue.append", f"delay-{trial}", basis, path=fixture)
        if playback:
            current = playback.check_progress(basis["revision"])
            assert current, "playback stopped before edit"
            entry = current["active_entry_id"]
            before_submitted = current["playback"]["submitted_frames"]
            before_bytes = playback.bytes
        frames = Framebuffer() if PIXELS else None
        task = executor.submit(timed_send, envelope)
        deadline = now() + 4_000_000_000
        seen_state = seen_queue = None
        state_negative = queue_negative = 0
        polls = 0
        longest_probe = 0
        while now() < deadline and (seen_state is None or seen_queue is None):
            probe = now()
            if seen_state is None:
                if view.name(view.state) == expected_state:
                    seen_state = now()
                else:
                    state_negative = probe
            if seen_queue is None:
                queue_probe = now()
                if view.fresh(expected_queue):
                    seen_queue = now()
                else:
                    queue_negative = queue_probe
            polls += 1
            longest_probe = max(longest_probe, now() - probe)
            time.sleep(.002)
        start, finish, receipt = task.result(timeout=5)
        assert receipt["revision"] == revision
        if seen_state is None or seen_queue is None:
            raise RuntimeError((revision, view.name(view.state), view.name(view.count),
                                [label(n) for n in walk(desktop)][:60]))
        rows.append(dict(revision=revision, request_id=receipt["request_id"], status=receipt["status"],
                         command_ns=finish - start, state_ns=seen_state - start, queue_ns=seen_queue - start,
                         state_last_negative_ns=max(0, state_negative - start),
                         queue_last_negative_ns=max(0, queue_negative - start),
                         probes=polls, longest_probe_ns=longest_probe))
        if frames:
            try:
                # Give the already-verified widget surfaces a chance to finish painting.
                time.sleep(.1)
                def bounds(path):
                    return view.call(path, "org.a11y.atspi.Component", "GetExtents", GLib.Variant("(u)", (0,)))
                wait_for(lambda: view.name(view.state) == expected_state and view.fresh(expected_queue), 2)
                state_box = bounds(view.state)
                queue_boxes = [bounds(view.count), bounds(view.add)]
            finally:
                frames.finish()
            rows[-1].update(state_pixels_ns=frames.match([state_box], start),
                            queue_pixels_ns=frames.match(queue_boxes, start))
        if playback:
            basis = playback.check_progress(revision)
            assert basis and basis["active_entry_id"] == entry, "active source changed during edit"
            after_submitted = basis["playback"]["submitted_frames"]
            after_bytes = playback.bytes
            assert after_submitted > before_submitted and after_bytes > before_bytes
            rows[-1].update(submitted_before=before_submitted, submitted_after=after_submitted,
                            fifo_bytes_before=before_bytes, fifo_bytes_after=after_bytes)
        else:
            basis = idle(revision)
        Path("samples.json").write_text(json.dumps(rows, indent=2) + "\n")
    if playback:
        basis = playback.finish()
    send(request("owner.shutdown", "retire", basis))


def main():
    run("gdbus", "call", "--session", "--dest", "org.a11y.Bus", "--object-path", "/org/a11y/bus",
        "--method", "org.freedesktop.DBus.Properties.Set", "org.a11y.Status", "IsEnabled", "<true>")
    mode = nullcontext(None)
    if os.getenv("QUEUE_ACTIVE_PLAYBACK") == "1":
        from active_playback import ActivePlayback
        mode = ActivePlayback(request, send, wait_for)
    with mode as playback, open("owner.log", "w") as owner_log, open("desktop.log", "w") as gui_log:
        owner = subprocess.Popen([ENGINE, "owner", "--runtime", RUNTIME], stdout=owner_log, stderr=owner_log)
        gui = subprocess.Popen(["/binset/earph-desktop"], stdout=gui_log, stderr=gui_log)
        try:
            with ThreadPoolExecutor(max_workers=1) as executor:
                measure(executor, playback)
            assert owner.wait(timeout=5) == 0
        except Exception:
            Path("failed-tree.json").write_text(json.dumps([(label(n), n.get_role_name()) for n in walk(Atspi.get_desktop(0))]))
            raise
        finally:
            for child in (gui, owner):
                if child.poll() is None:
                    child.terminate()
                    child.wait(timeout=5)


if __name__ == "__main__":
    main()
