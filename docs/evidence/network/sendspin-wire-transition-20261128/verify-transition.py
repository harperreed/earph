# ABOUTME: Checks negotiated Music Assistant formats against captured wire and native PCM.
# ABOUTME: Replays the capture boundaries and checks every sample after the paired player rejoins.
import array
import gzip
import hashlib
import json
import math
from pathlib import Path
import sys


def read(path):
    return json.loads(path.read_text())


def sha(data):
    return hashlib.sha256(data).hexdigest()


def one(rows, name):
    (entry,) = (row for row in rows if row["name"] == name)
    return entry


def verify(directory):
    observations = read(directory / "observations.json")
    owner = {row["stage"]: row for row in observations["owner"]}
    peer = observations["server"]
    build = observations["running_build"]
    assert build["source_dirty"]["value"] is False
    assert len(build["commit"]["value"]) == 40
    assert observations["native_discovery"]["used_for_explicit_pair"]
    assert observations["native_discovery"]["matches_private_server"]
    assert observations["independent_discovery"]["matches_private_server"]
    assert observations["native_discovery"]["port"] == observations["independent_discovery"]["port"]
    assert observations["native_discovery"]["path"] == observations["independent_discovery"]["path"]
    assert one(peer, "pairing-confirmed")
    assert one(peer, "server") == {"name":"server","version":"2.10.12","aiosendspin":"10.2.1"}
    hello = one(peer, "hello")
    assert hello["paired"] and hello["active_roles"] == hello["roles"] == ["player@v1", "controller@v1"]
    formats = [{"codec":"pcm","sample_rate":48000,"channels":2,"bit_depth":bits} for bits in (16,24)]
    assert hello["formats"] == formats
    protocol = [e for e in peer if e["name"] == "protocol"]
    starts = [e["payload"]["player"] for e in protocol if e["type"] == "stream/start"]
    assert starts == [formats[i] for i in (0,0,0,1,0,0)]
    assert one(peer,"explicit-clear")["producer"] == "aiosendspin.server.push_stream.PushStream.clear"
    commands = [e["payload"]["player"] for e in protocol if e["type"] == "server/command"]
    assert commands == [{"command":"volume","volume":65},{"command":"mute","mute":True},
                        {"command":"mute","mute":False},{"command":"volume","volume":100}]
    assert one(peer,"player-state")["commands"] == ["volume","mute"]
    assert all(row["error"] is None for row in owner.values())
    for stage, muted, volume in [("server-muted",True,65),("server-unmuted",False,100)]:
        assert (owner[stage]["sendspin"]["server_muted"], owner[stage]["sendspin"]["server_volume"]) == (muted,volume)
    assert observations["upstream_next"]["actor"] == "earph CLI"
    queues = [e["queue"] for e in peer if "queue" in e]
    assert len(set(queues[0]["entries"])) == 3
    assert all(q["entries"] == queues[0]["entries"] for q in queues)
    assert one(peer,"changed")["queue"]["index"] == one(peer,"seeked")["queue"]["index"] == 1
    assert one(peer,"third")["queue"]["index"] == 2
    assert owner["cleared-flac"]["timing"]["anchors"] > owner["flac"]["timing"]["anchors"]
    assert any(e["type"] == "stream/clear" for e in protocol)
    assert any(e["type"] == "stream/end" for e in protocol)
    assert one(peer,"reconnected")["same_player"] and one(peer,"reconnected")["paired"]
    assert owner["reconnected-playing"]["sendspin"]["reconnects"] == 1
    assert owner["ended-flac"]["captured_bytes"] == owner["reconnected-idle"]["captured_bytes"]
    assert owner["retired"]["session"] is None and owner["retired"]["sendspin"]["phase"] == "closed"
    capture = gzip.decompress((directory/"capture.pcm.gz").read_bytes())
    assert sha(capture) == observations["capture_sha256"]
    checked = []
    for bits in (24,16):
        width = bits // 8
        period = 2 * width
        first, end = [owner[f"precision-{bits}-{stage}"] for stage in ("start","end")]
        for point in (first,end):
            p = point["sendspin"]
            assert p["original_format"]["unknown_reason"] == "not_declared"
            assert p["received_format"] == p["output_format"]
            assert p["received_format"]["format"] == {"sample_rate_hz":48000,"channels":"stereo","representation":f"signed{bits}"}
            assert p["reconnects"] == 0
        span = capture[first["captured_bytes"]:end["captured_bytes"]]
        wire = gzip.decompress((directory/f"wire-{bits}.pcm.gz").read_bytes())
        assert sha(wire) == observations["wire_sha256"][str(bits)]
        streams = [e for e in protocol if e["type"] == "stream/start"]
        ordinal = 3 if bits == 24 else 4
        stream_start = streams[ordinal]["wire_offset"]
        stream_end = next((e["wire_offset"] for e in streams[ordinal+1:]
                           if e["payload"]["player"]["bit_depth"] == bits), len(wire))
        offset = wire.find(span, stream_start, stream_end)
        assert offset >= 0, f"the complete {bits}-bit interval differs from transmitted bytes"
        # A file-size snapshot can split a native frame. Compare only complete wire frames for sample statistics.
        skip = (-offset) % period
        frames = (len(span)-skip) // period
        assert frames >= 8192
        samples = [int.from_bytes(span[i:i+width],"little",signed=True)
                   for i in range(skip,skip+frames*period,width)]
        assert min(samples) < 0 < max(samples)
        low = len({s & 255 for s in samples})
        assert bits != 24 or low > 2
        checked.append({"bits":bits,"captured_offset":first["captured_bytes"],"wire_offset":offset,
                        "exact_bytes":len(span),"whole_stereo_frames":frames,"distinct_low_bytes":low,
                        "stream_start":stream_start,"stream_end":stream_end})
    start = owner["reconnected-idle"]["captured_bytes"]
    tail = capture[start:]
    assert len(tail) % 4 == 0
    pcm = array.array("h")
    pcm.frombytes(tail)
    if sys.byteorder != "little":
        pcm.byteswap()
    channels = []
    for ch in (0,1):
        samples=pcm[ch::2]
        pos=next(i for i,value in enumerate(samples) if value)
        expected=[4578.5*math.sin(2*math.pi*(i+1)/16) for i in range(16)]
        error=max(abs(value - expected[i%16]) for i,value in enumerate(samples[pos:]))
        assert len(samples)-pos >= 48000 and error < 2
        channels.append({"zero_frames":pos,"new_track_frames":len(samples)-pos,"max_error_s16":round(error,6)})
    filtered = read(directory / "filter-rejoin.json")
    assert filtered["running_build"] == build
    assert filtered["original_hello"]["formats"] == formats
    assert filtered["rejoined_hello"]["formats"] == [formats[0]]
    assert filtered["rejoined_hello"]["same_player"] and filtered["rejoined_hello"]["paired"]
    assert 24 in filtered["stream_depths"] and filtered["stream_depths"][-1] == 16
    stages = {s["stage"]: s for s in filtered["owner"]}
    assert stages["fresh-mute"]["muted"] and stages["fresh-mute"]["last_end"] == "filter_format_changed"
    assert stages["fresh-mute"]["reconnects"] == 1 and not stages["reapplied"]["muted"]
    assert stages["fresh-mute"]["session"] == stages["reapplied"]["session"]
    return {"stream_depths":[s["bit_depth"] for s in starts],"matched_intervals":checked,
            "post_reconnect_channels":channels,"capture_sha256":sha(capture)}


if __name__ == "__main__":
    directory=Path(sys.argv[1]) if len(sys.argv)>1 else Path(__file__).resolve().parent
    print(json.dumps(verify(directory),indent=2))
