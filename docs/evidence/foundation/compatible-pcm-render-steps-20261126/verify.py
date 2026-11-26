# ABOUTME: Independently verify both source payloads and classify their reads by actual traced thread.
# ABOUTME: Retain counts for each join event and distinguish overlaps within one complete step.
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import struct
import sys
from collections import Counter

out = Path(sys.argv[1])
run = out / "run"
spec = importlib.util.spec_from_file_location("step_summary", out / "operator/summarize.py")
common = importlib.util.module_from_spec(spec)
spec.loader.exec_module(common)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def stereo(data):
    return list(struct.unpack("<hh", data))


capture_path, = (run / "source/target/terminal-drain").glob("*/output.pcm")
capture = capture_path.read_bytes()
payloads = []
for name in ["first", "second"]:
    wave = (capture_path.parent / name / "nonzero.wav").read_bytes()
    assert wave[:4] == b"RIFF" and wave[36:40] == b"data"
    assert struct.unpack_from("<HHI", wave, 20) == (1, 2, 48_000)
    assert struct.unpack_from("<H", wave, 34)[0] == 16
    payloads.append(wave[44:])
assert [len(x) // 4 for x in payloads] == [32_769, 65_536]
assert capture == b"".join(payloads)
join = len(payloads[0])
boundary = [stereo(capture[index:index + 4]) for index in (0, join - 4, join, len(capture) - 4)]
assert min(boundary[1]) > 0 and max(boundary[2]) < 0

steps = []
observed = {}
for line in (run / "measured.log").read_text().splitlines():
    end = re.fullmatch(r"EARPH_PERIOD_END (\d+) (\w+)", line)
    if end:
        observed[int(end[1])] = end[2]
    if line.startswith("JOIN_STEP "):
        _, index, alloc, free, before, after, *flags = line.split()
        assert len(flags) == 5 and all(x in ("true", "false") for x in flags)
        assert int(index) == len(steps) and int(before) == (steps[-1]["after"] if steps else 0)
        steps.append(dict(step=int(index), phase=observed[int(index)], alloc=int(alloc),
                          free=int(free), before=int(before), after=int(after),
                          events=[name for name, value in zip(
                              ["reserved", "ready", "switched", "first_successor_write", "pending"],
                              flags) if value == "true"]))
assert steps[-1]["after"] * 4 == len(capture)
assert sum(s["phase"] == "held_successor_pending" for s in steps) == 4
for name in ("reserved", "ready", "switched", "first_successor_write"):
    assert sum(name in s["events"] for s in steps) == 1

inside = False
reads = Counter()
bytes_read = Counter()
capture_io = Counter()
exits = []
with (run / "syscalls.log").open() as raw:
    calls = common.complete_calls(raw)
for row in calls:
    tid, call = row.strip().split(None, 1)
    if '"EARPH_STEP_BEGIN\\n"' in call:
        renderer, inside = tid, True
    if '"EARPH_STEP_END\\n"' in call:
        assert tid == renderer
        inside = False
    if "+++ exited with" in call:
        assert call == "+++ exited with 0 +++"
        exits.append(tid)
    if not inside:
        continue
    src = re.match(r"(?:read|pread64|readv)\(\d+<[^>]+/(first|second)/nonzero\.wav>", call)
    dst = re.match(r"(?:write|writev)\(\d+<[^>]+/output\.pcm>", call)
    if src or dst:
        result = re.search(r"\s+=\s+(\d+)$", call)
        assert result, call
        n = int(result[1])
        if src:
            reads[tid, src[1]] += 1
            bytes_read[tid, src[1]] += n
        else:
            assert tid == renderer
            capture_io.update(calls=1, bytes=n)
assert not inside and renderer in exits and capture_io["bytes"] == len(capture)
summary = common.summarize(run)
assert {g["class"] for g in summary["whole_step_rust_allocations"]} == set(observed.values())
print(json.dumps(dict(
    whole_step=summary, steps=len(steps), tracked_allocations=sum(s["alloc"] for s in steps),
    tracked_frees=sum(s["free"] for s in steps), declared_events={
        k:sum(k in s["events"] for s in steps) for k in
        ("reserved","ready","switched","first_successor_write","pending")},
    transitions=[s for s in steps if any(flag != "pending" for flag in s["events"])],
    source_reads=[dict(render_thread=tid == renderer, thread=tid, source=name, calls=n,
                       bytes=bytes_read[tid,name]) for (tid,name),n in sorted(reads.items())],
    capture_writes=dict(capture_io), traced_threads_exited_zero=len(exits),
    source_payload_sha256=[sha(p) for p in payloads], captured_bytes=len(capture),
    capture_sha256=sha(capture), boundary_samples=boundary), indent=2))
