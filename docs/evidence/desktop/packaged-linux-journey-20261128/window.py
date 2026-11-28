# ABOUTME: Drives local recovery, correction and network controls in the same packaged Linux window.
# ABOUTME: Uses a generated track, a private software output and read-only owner observations.
from pathlib import Path
import json
import math
import subprocess
import wave
import observe
import profile_switch as profiles
import playback_window as ui
import correction_steps
from observe import Gio, GLib

ui.TRACK = Path("/results/Local release proof.wav")
ui.CAPTURE = Path("/results/selected.raw")
ui.RUNTIME = Path("/owner")


def prepare_session():
    profiles.fill("File path", str(ui.TRACK))
    profiles.click("Add file")
    ui.target("1. Local release proof.wav", prefix=True)
    profiles.click("Select", "push button")

    def selected_queue():
        queue = ui.public("queue.get", offset=0, limit=8)
        return queue if queue and queue["selected"] else None

    queue = observe.wait_for(selected_queue)
    ui.target("Selected", "label")
    profiles.tab("Output / Safety")
    profiles.click("ALSA", "toggle button")
    for label, value in (
        ("Endpoint", "missing-ac37-output"),
        ("Configured device ID", "private-file"),
        ("Configured profile ID", "local"),
        ("Period frames", "256"),
        ("Buffer frames", "1024"),
    ):
        profiles.fill(label, value)
    profiles.click("Select output")
    ui.state_at(
        "unavailable_output_selected",
        lambda s: (s.get("output") or {}).get("endpoint") == "missing-ac37-output",
    )
    profiles.click("Approve current output")
    ui.state_at("unavailable_output_approved", lambda s: s["output_consented"])
    profiles.click("Start selected local queue")
    failed = ui.state_at(
        "safe_failure",
        lambda s: s["transport"] == "failed" and s["muted"] and not s["output_consented"],
    )
    assert failed["error"] in ("DEVICE_UNAVAILABLE", "OUTPUT_FAULT")
    ui.photo("safe-recovery", ["Transport: Failed"])
    profiles.click("Stop", "push button")
    ui.state_at("failed_session_retired", lambda s: s["session_id"] is None and s["muted"])
    assert ui.public("queue.get", offset=0, limit=8)["selected"] == queue["selected"]
    profiles.fill("Endpoint", "gui_sink")
    profiles.click("Select output")
    ui.state_at(
        "replacement_selected",
        lambda s: (
            (s.get("output") or {}).get("endpoint") == "gui_sink" and not s["output_consented"]
        ),
    )
    profiles.click("Approve current output")
    ui.state_at("replacement_approved", lambda s: s["output_consented"])
    profiles.click("Start selected local queue")
    return ui.state_at(
        "muted_open",
        lambda s: (
            s["transport"] == "buffering"
            and s["muted"]
            and (s.get("playback") or {}).get("backend")
        ),
    )


profiles.prepare_session = prepare_session


def fixture():
    correction_steps.SOURCE.write_bytes(correction_steps.CORRECTION)
    with wave.open(str(ui.TRACK), "wb") as wav:
        wav.setparams((2, 3, 48000, 0, "NONE", "not compressed"))
        block = b"".join(
            int(180000 * math.sin(2 * math.pi * i / 48)).to_bytes(3, "little", signed=True) * 2
            for i in range(48)
        )
        wav.writeframes(block * 8000)


def main():
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    bus.call_sync(
        "org.a11y.Bus",
        "/org/a11y/bus",
        "org.freedesktop.DBus.Properties",
        "Set",
        GLib.Variant("(ssv)", ("org.a11y.Status", "IsEnabled", GLib.Variant("b", True))),
        None,
        Gio.DBusCallFlags.NONE,
        5000,
        None,
    )
    fixture()
    with (ui.OUT / "desktop.log").open("w") as log:
        gui = subprocess.Popen([ui.BIN / "earph-desktop"], stdout=log, stderr=log)
        try:
            results = correction_steps.run(gui)
            (ui.OUT / "local-result.json").write_text(json.dumps(results))
            profiles.fill("Endpoint", "network_capture")
            profiles.click("Select output")
            ui.state_at(
                "paced_output",
                lambda s: (s.get("output") or {}).get("endpoint") == "network_capture",
            )
            profiles.click("Approve current output")
            ui.state_at("paced_approved", lambda s: s["output_consented"])
            (ui.OUT / "local-complete").touch()
            for step, label in [("join", "Join configured Sendspin server"), ("leave", "Stop")]:
                observe.wait_for(
                    lambda: (
                        (ui.OUT / "gui-action").is_file()
                        and (ui.OUT / "gui-action").read_text() == step
                    ),
                    timeout=90,
                )
                if step == "join":
                    profiles.press(label)
                else:
                    profiles.click(label, "push button")
                (ui.OUT / ("gui-" + step)).touch()
                if step == "join":

                    def playing():
                        state = ui.public("state.get")
                        playback = (state or {}).get("sendspin_playback") or {}
                        return (
                            state
                            if state
                            and state["transport"] == "playing"
                            and playback.get("submitted_frames", 0) > 4800
                            else None
                        )

                    live = observe.wait_for(playing, timeout=60)
                    assert live["muted"] and live["output_consented"]
                    profiles.tab("Profiles / DSP")
                    profiles.action("Refresh profiles")
                    profiles.action(results["network_row"], "toggle button")
                    profiles.action("Get selected profile")
                    profiles.reveal(
                        "Observed saved profile: network-b revision 1 hash ", prefix=True
                    )
                    profiles.action("Load selected profile into draft")
                    profiles.press("Review actual imported correction")
                    profiles.reveal("Actual correction reviewed: true")
                    profiles.press("Prepare selected profile")
                    observe.wait_for(lambda: profiles.lookup("Prepared token: ", prefix=True))
                    profiles.press("Apply prepared profile")
                    applied = ui.state_at(
                        "network_profile_applied",
                        lambda s: s["configured_profile"] == results["network_profile"],
                    )
                    assert (
                        applied["muted"]
                        and not applied["output_consented"]
                        and applied["volume_policy"]["software_cap_db"] == -30
                    )
                    assert (
                        applied["session_id"] == live["session_id"]
                        and applied["graph_epoch"] > live["graph_epoch"]
                    )
                    profiles.tab("Signal Path / Recovery")
                    profiles.press("Inspect actual graph")
                    graph = profiles.reveal("Preservation decision: ", prefix=True)
                    assert "ProcessFloat64" in graph and "Peq" in graph
                    profiles.tab("Output / Safety")
                    profiles.click("Approve current output")
                    ui.state_at("network_consent", lambda s: s["output_consented"] and s["muted"])
                    profiles.press("Unmute current output")

                    def received():
                        capture = ui.OUT / "network.raw"
                        return capture.is_file() and any(capture.read_bytes()[-262144:])

                    observe.wait_for(received, timeout=35)
                observe.wait_for(lambda: (ui.OUT / ("server-" + step)).exists(), timeout=90)
                val = ui.public("state.get")
                ui.states[step] = val
                ui.photo("network-" + step, ["Transport: "])
            profiles.click("Quit", "push button")
            assert gui.wait(timeout=14) == 0
        finally:
            if gui.poll() is None and profiles.access_destination is not None:
                (ui.OUT / "visible.json").write_text(
                    json.dumps(
                        [
                            item[6]
                            for item in profiles.accessible(
                                "/org/a11y/atspi/cache", "Cache", "GetItems"
                            )
                            if item[6]
                        ],
                        indent=2,
                    )
                )
            (ui.OUT / "observed.json").write_text(
                json.dumps(
                    dict(states=ui.states, actions=ui.actions, screens=ui.screens), indent=2
                )
            )
            if gui.poll() is None:
                gui.terminate()
                gui.wait(timeout=8)


main()
