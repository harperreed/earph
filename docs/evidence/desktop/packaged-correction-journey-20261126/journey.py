# ABOUTME: Imports an authored correction and activates it through the packaged Ubuntu desktop.
# ABOUTME: Compares visible profile, graph and signal-path facts with read-only owner observations.
from pathlib import Path
import hashlib
import json
import re

import observe
import playback_window as ui
import profile_switch as profiles

SOURCE = Path("/tmp/fixture-autoeq.txt")
CORRECTION = b"Preamp: -6.0 dB\nFilter 1: ON PK Fc 1000 Hz Gain -6.0 dB Q 1.00\n"
PLAIN = ("listening-a", "Quiet listening A", -20)
CORRECTED = ("corrected-b", "Reviewed headphones", -30)


def fixture():
    profiles.fixture()
    SOURCE.write_bytes(CORRECTION)


def import_profile():
    key, name, cap = CORRECTED
    profiles.action("New plain profile draft")
    profiles.field("Profile ID", key)
    profiles.field("Profile name", name)
    profiles.action("Profile ALSA", "toggle button")
    profiles.field("Profile configured device ID", "private-file")
    profiles.field("Profile software cap (millidecibels)", str(cap * 1000))
    profiles.action("AutoEq", "toggle button")
    profiles.field("Correction source path", str(SOURCE))
    profiles.press("Preview correction source")
    expected = hashlib.sha256(CORRECTION).hexdigest()
    profiles.reveal("Captured source byte SHA256: " + expected)
    ui.photo("review", ["Captured source byte SHA256: " + expected])
    original_revision = ui.public("state.get")["revision"]
    profiles.press("Import correction as new profile")
    ui.state_at("correction_imported", lambda s: s["revision"] > original_revision and not s["configured_profile"])
    profiles.action("Refresh profiles")
    prefix = f"{name} · {key} · revision 1 · "
    row = profiles.reveal(prefix, prefix=True)
    digest = re.fullmatch(re.escape(prefix) + r"([0-9a-f]{64})", row)
    assert digest, row
    return row, {"id": key, "revision": 1, "profile_sha256": digest[1]}


def run(gui):
    ui.target("0 entries. Selected: none")
    window = observe.run(observe.XDO, "search", "--name", "^Earph$").stdout.splitlines()[-1]
    assert int(observe.run(observe.XDO, "getwindowpid", window).stdout) == gui.pid
    observe.run(observe.XDO, "windowsize", window, "1280", "1920")
    observe.run(observe.XDO, "windowfocus", "--sync", window)
    profiles.connect_accessibility(gui.pid)
    initial = ui.state_at("first_launch", lambda s: s["transport"] == "idle" and not s["output"])
    assert initial["muted"] and not initial["output_consented"] and len(ui.packaged_owners()) == 1
    live = profiles.prepare_session()
    profiles.tab("Profiles / DSP")
    plain_row, plain = profiles.create_profile(*PLAIN)
    corrected_row, corrected = import_profile()
    assert SOURCE.read_bytes() == CORRECTION
    profiles.activate(PLAIN, plain_row, plain, None, live)
    def review():
        profiles.action("Saved correction details", "toggle button")
        profiles.reveal("Saved correction: Text report; SHA-256 ", prefix=True)
        profiles.action("Exact saved JSON: Text report", "toggle button")
        source_hash = hashlib.sha256(CORRECTION).hexdigest()
        text = observe.wait_for(lambda: profiles.lookup('{"schema_version":1,"status":"validated"', prefix=True))
        report = json.loads(text.label)
        assert report["source"]["sha256"] == source_hash and report["preamp_db"] == -6
        assert report["context"] == {"sample_rate_hz": 48000, "channels": "stereo", "quantum_frames": 256}
        profiles.press("Review actual imported correction")
        profiles.reveal("Actual correction reviewed: true")

    profiles.activate(CORRECTED, corrected_row, corrected, plain, live, review=review)
    profiles.press("Inspect actual graph")
    profiles.reveal("Actual active compiled graph")
    processing = profiles.reveal("Preservation decision: ", prefix=True)
    assert "ProcessFloat64" in processing and "Peq" in processing, processing
    profiles.press("Read diagnostic signal path")
    profiles.reveal("Resolved compilation")
    caps = profiles.reveal("Requested caps: software ", prefix=True)
    assert "software -30 dB" in caps, caps
    profiles.reveal("Resolved preparation: ", prefix=True)
    ui.photo("compiled-correction", ["Resolved compilation", "Resolved preparation: "])
    observed = ui.public("state.get")
    assert observed["configured_profile"] == corrected and observed["muted"]
    assert observed["owner_id"] == initial["owner_id"] and observed["session_id"] == live["session_id"]
    assert not observed["output_consented"]
    profiles.tab("Output / Safety")
    profiles.click("Approve current output")
    ui.state_at("corrected_consent", lambda s: s["output_consented"] and s["muted"])
    profiles.click("Unmute current output")
    ui.state_at("playing", lambda s: s["transport"] == "playing" and s["playback"]["submitted_frames"] > 0)
    done = ui.state_at("completed", lambda s: s["transport"] == "idle")
    assert done["error"] is None
    capture = ui.CAPTURE.read_bytes()
    assert len(capture) >= 48000 * 8 * 6 and len(capture) % 6 == 0 and not any(capture)
    profiles.click("Quit", "push button")
    assert gui.wait(timeout=12) == 0
    observe.wait_for(lambda: not ui.packaged_owners())
    assert ui.public("state.get") is None
    return {"profiles": [plain, corrected], "source_sha256": hashlib.sha256(CORRECTION).hexdigest(),
            "displayed_transformations": processing, "displayed_caps": caps,
            "client_pcm_bytes": len(capture), "client_pcm_sha256": hashlib.sha256(capture).hexdigest(),
            "gui_exit": gui.returncode}


profiles.main(run_case=run, make_fixture=fixture)
