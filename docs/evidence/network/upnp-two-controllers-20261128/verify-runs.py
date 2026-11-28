# ABOUTME: Checks playback, wire responses, delivered events and restart against both live controller traces.
# ABOUTME: Emits only software playback facts and hashes from the private runs.
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path


def load(file):
    return json.loads(file.read_text())


def sha(file):
    with file.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def steps(directory):
    return {e["step"]: e for e in map(json.loads, (directory / "steps.jsonl").read_text().splitlines())}


def event(events, name):
    return next(e for e in events if e["name"] == name)


def verify(ma, sdk, engine):
    previous = Path(__file__).resolve().parent.parent / "ac15-linux-20261126"
    record = load(previous / "controller-results.json")
    reference = load(previous / "upnp-conformance.json")
    assert sha(previous / "controller-results.json") == reference["controller_record_sha256"]
    parts = {"music_assistant": ma, "gupnp": sdk}
    builds = []
    hashes = {}
    for name, run in parts.items():
        build = json.loads(load(run / "provenance-preview.json")["report"]["bytes"])["running_build"]["record"]
        builds.append(build)
        assert "qualification-finished" in steps(run)
        assert all(value in (False, 0) for value in load(run / "retirement.json").values())
        files = [*record["run_hashes"][name], "provenance-preview.json", "objects.json"]
        hashes[name] = {f: sha(run / f) for f in files}
        assert sha(run.parent / "case/generated.flac") == record["fixture"]["media_sha256"]
    assert builds[0] == builds[1] and builds[0]["source_dirty"]["value"] is False
    assert load(ma / "objects.json")["image"] == record["music_assistant"]["image"]
    me = load(ma / "ma-events.json")
    ge = load(sdk / "client-events.json")
    assert event(me, "server")["version"] == record["music_assistant"]["version"]
    discovered = event(me, "discovered")
    assert discovered["event_subscription"] and not discovered["force_poll"]
    assert discovered["services"] == reference["advertised_services"] == event(ge, "device-available")["services"]
    assert not event(me, "seek_advertisement")["can_seek"]
    responses = [e for e in me if e["name"] == "http_response" and e["status"] == 200]
    paths = {"/upnp/avt/events", "/upnp/rcs/events", "/upnp/cm/events"}
    for method in ["SUBSCRIBE", "UNSUBSCRIBE"]:
        assert {r["path"] for r in responses if r["method"] == method} == paths
    assert event(me, "unsubscribed") == {"name": "unsubscribed", "before": True, "after": False}
    actions = Counter(r["action"] for r in responses if r.get("action"))
    assert all(actions[a] for a in ["SetAVTransportURI", "Play", "Pause", "SetMute", "SetVolume", "Stop"])
    notices = [dict(sequence=e["sequence"], changes=e["changes"]) for e in me if e["name"] == "notify"]
    changes = {tuple(v) for e in notices for v in e["changes"]}
    assert {("TransportState", "NO_MEDIA_PRESENT"), ("TransportState", "PLAYING"), ("Mute", "0"), ("Volume", "19034")} <= changes
    owners = {}
    for stage, transport in [("play", "playing"), ("paused", "paused"), ("resumed", "playing"), ("stopped", "idle")]:
        s = load(ma / f"actual-{stage}.json")["state"]
        n = s["network_playback"]
        assert s["transport"] == transport
        owners[stage] = {k: s[k] for k in ["transport", "muted", "software_gain_db"]}
        owners[stage].update({k: n[k] for k in ["submitted_frames", "source_position_frames", "format"]})
    assert owners["play"]["submitted_frames"] > 0 and owners["resumed"]["submitted_frames"] > 0
    assert owners["stopped"]["muted"] and owners["paused"]["software_gain_db"] < owners["play"]["software_gain_db"]
    def public_action(e):
        value = "result" if e["name"] == "action" else "code"
        return {"action": e["action"], value: e[value]}

    wire = [public_action(e) for e in ge if e["name"] in ("action", "fault")]
    assert wire == [public_action(e) for e in record["independent_controller"]["actions"]]
    advertised = event(ge, "av-actions")["names"]
    assert advertised == reference["avtransport_advertised_actions"] and "SetNextAVTransportURI" not in advertised
    identities = [(e["name"], e["udn"]) for e in ge if e["name"] in ("device-available","device-unavailable")]
    assert [n for n, _ in identities[:3]] == ["device-available", "device-unavailable", "device-available"]
    assert len({udn for _, udn in identities}) == 1
    proxy = event(ge, "proxy-response")
    assert proxy["forced_close"] and 0 < proxy["relayed"] < proxy["declared"]
    fault = load(sdk / "fault.json")["state"]
    assert fault["muted"] and fault["error"] == "ASSET_INVALID"
    restarted = load(sdk / "restarted.json")["state"]
    assert (restarted["muted"],restarted["session_id"],restarted.get("network_playback")) == (True,None,None)
    observations = steps(sdk)
    assert observations["restart"]["changed_owner"] and observations["first-shutdown"]["receipt"] == "applied"
    assert event(ge, "fresh-grant")["transport"] == reference["renderer_restart"]["after_fresh_transport_grant"]
    graph_hash = load(ma / "actual-play.json")["state"]["network_playback"]["processing"]["graph_hash"]
    assert graph_hash == load(sdk / "paused.json")["state"]["network_playback"]["processing"]["graph_hash"]
    captures = {name: int(steps(run)["capture"]["result"].split()[0]) for name, run in parts.items()}
    assert all(n > 0 for n in captures.values())
    return {
        "running_build_from_both_owners": builds[0], "owner_executable_sha256": sha(engine),
        "graph_sha256": graph_hash,
        "fixture_sha256": record["fixture"]["media_sha256"], "software_pcm_capture_bytes": captures,
        "services": discovered["services"], "music_assistant": {"version": event(me,"server")["version"],
        "image": load(ma/"objects.json")["image"], "controls_returning_http_200": actions,
        "subscriptions_opened_and_retired": sorted(paths), "notify_callbacks": notices,
        "owner_after_action": owners, "seek_advertised": False},
        "gupnp": {"client_image": load(sdk/"objects.json")["image"], "avtransport_actions": advertised,
        "actions": wire, "proxy_bytes_declared": proxy["declared"], "proxy_bytes_relayed": proxy["relayed"],
        "owner_transitions": observations["proxy-drop-owner"]["observations"],
        "same_device_rediscovered": True, "new_owner_muted_without_session": True},
        "run_file_hashes": hashes,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Compare two complete UPnP test runs with their owner and wire observations.")
    for name in ("music_assistant_run", "gupnp_run", "engine"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    print(json.dumps(verify(args.music_assistant_run, args.gupnp_run, args.engine), indent=2))
