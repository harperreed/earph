# ABOUTME: Verifies the original Music Assistant, Linux GUI and CLI queue recordings.
# ABOUTME: Emits only generated queue identities, positions and playback counters.
import argparse
import hashlib
import json
from pathlib import Path


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def verify(run):
    network = Path(__file__).resolve().parent.parent
    record = network / "ac19-linux-20261126/queue-authority-events.json"
    expected = json.loads(record.read_text())
    cross_reference = json.loads((network / "ac16-linux-20261126/sendspin-transcript.json").read_text())
    assert digest(record) == cross_reference["controls_and_queue"]["upstream_gui_and_cli"]["sha256"]
    hashes = expected["evidence_hashes"]
    files = {
        run / "events": hashes["private_observations"],
        run.parent / "desktop": expected["clients"]["desktop_binary_sha256"],
        run.parent / "image/bin/earph": expected["clients"]["cli_sha256"],
        run.parent / "image/bin/earph-engine": expected["owner"]["binary_sha256"],
        run.parent / "image/bin/earph-credential-helper": expected["clients"]["credential_helper_sha256"],
        run.parent / "case/generated.flac": expected["media"]["sha256"],
        run.parent / "desktop-red-fixed-fixture.log": hashes["focused_red"],
        run.parent / "desktop-green.log": hashes["focused_green"],
    }
    files.update((run.parent / name, value) for name, value in hashes["operators"].items())
    for name, value in hashes["native_gui_trees"].items():
        tree = run / "gui/logs" / name
        files[tree] = value
    # The driver captured each tree before it scrolled to the requested control.
    tree = (run / "gui/logs/tree-seek-controls").read_text()
    for control in ("Next", "Seek", "Pause", "Play"):
        assert f"('{control} on server', 'button')" in tree
    assert "('Server position (ms)', 'entry')" in tree
    for path, wanted in files.items():
        assert digest(path) == wanted, path.name
    events = [json.loads(line) for line in (run / "events").read_text().splitlines()]
    assert events[-1]["name"] == "complete"
    server = {e["stage"]: e["observed"] for e in events if e["name"] == "server-queue"}
    local = {e["stage"]: e for e in events if e["name"] == "local"}
    stages = ["initial", "gui-next", "gui-seek", "cli-next", "cli-seek",
              "gui-play", "gui-pause", "left", "rejoined"]
    assert list(server) == stages and list(local) == ["before-start", *stages]
    order = expected["server"]["entry_ids"]
    assert len(order) == len(set(order)) == 3
    assert all(row["entries"] == [row["selected"]] == ["local-1"] for row in local.values())
    assert "local-1" not in order
    snapshots = []
    for stage, index, sent in zip(stages, [0, 1, 1, 2, 2, 2, 2, 2, 0], [0, 1, 2, 3, 4, 5, 6, 0, 0], strict=True):
        remote, owner = server[stage], local[stage]
        assert remote["queue_id"] == expected["server"]["queue_id"] and remote["ordered"] == order
        assert remote["index"] == index and remote["current"] == order[index]
        assert owner["offer"]["sent"] == sent and owner["offer"]["unsent"] == 0
        assert owner["source"] == (None if stage == "left" else "sendspin")
        snapshots.append({
            "stage": stage, "server_queue": remote["queue_id"], "server_item": remote["current"],
            "server_index": index, "server_seconds": remote["seconds"], "server_state": remote["state"],
            "local_entries": owner["entries"], "local_selected": owner["selected"],
            "owner_session": owner["session"], "submitted_frames": owner["frames"], "sent": sent,
        })
    for stage, seek in [("gui-seek", 8), ("cli-seek", 12)]:
        assert seek - 1 <= server[stage]["seconds"] <= seek + 5
    assert all(local[stage]["session"] == local["initial"]["session"] for stage in stages[:7])
    assert server["gui-play"]["state"] == "playing" and server["gui-pause"]["state"] in ("paused", "idle")
    assert local["left"]["session"] is None
    assert local["rejoined"]["session"] not in (None, local["initial"]["session"])
    assert server["rejoined"]["state"] == local["rejoined"]["transport"] == "playing"
    assert local["rejoined"]["frames"] > 0
    return {
        "original_date_utc": expected["date_utc"], "checked_file_count": len(files),
        "original_events_sha256": hashes["private_observations"],
        "server_order_at_every_stage": order, "selected_before_network": local["before-start"]["selected"],
        "observations": snapshots,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__ or "Check original private Music Assistant queue evidence.")
    parser.add_argument("observations", type=Path, help="Completed observations directory under the original AC-19 run")
    print(json.dumps(verify(parser.parse_args().observations), indent=2))
