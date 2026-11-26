# ABOUTME: Map measured allocations and native I/O to completed PCM worker steps.
# ABOUTME: Read only the worker thread inside explicit markers from the private fixture.
import collections
import json
import re
import sys
from pathlib import Path



def complete_calls(lines):
    """Return complete calls in entry order, including interleaved strace -f output."""
    records = []
    pending = {}
    for line in lines:
        resumed = re.match(r"\s*(\d+)\s+<\.\.\. (\w+) resumed>(.*)", line)
        if resumed:
            tid, name, suffix = resumed.groups()
            first, index = pending.pop(tid)
            if name != first:
                raise ValueError(f"expected {first} to resume on thread {tid}, got {name}")
            records[index] += suffix
            continue
        unfinished = re.match(r"\s*(\d+)\s+(\w+)\(.* <unfinished \.\.\.>\s*$", line)
        if unfinished:
            tid, name = unfinished.groups()
            if tid in pending:
                raise ValueError(f"thread {tid} already has an unfinished call")
            pending[tid] = (name, len(records))
            records.append(line[:line.rindex(" <unfinished ...>")])
        else:
            records.append(line)
    if pending:
        raise ValueError(f"trace ended with {len(pending)} unfinished calls")
    return records


def summarize(output):
    calls = collections.Counter()
    transferred = collections.Counter()
    thread = None
    active = None
    completed = 0
    with (output / "syscalls.log").open() as trace:
        records = complete_calls(trace)
    for line in records:
        entry = re.match(r"\s*(\d+)\s+(.*)", line)
        if not entry:
            continue
        tid, call = entry.groups()
        if 'write(' in call and '"EARPH_STEP_BEGIN' in call:
            thread = tid
        if tid != thread:
            continue
        if 'write(' in call and '"EARPH_STEP_END' in call:
            break
        begin = re.search(r'"EARPH_PERIOD_BEGIN (\d+) (true|false)\\n"', call)
        end = re.search(r'"EARPH_PERIOD_END (\d+) (\w+)\\n"', call)
        if begin:
            assert active is None
            active = begin[1]
            period = []
        elif end:
            assert active == end[1]
            for operation, size in period:
                key = (end[2], operation)
                calls[key] += 1
                transferred[key] += size
            active = None
            completed += 1
        elif active is not None:
            result = re.search(r" = (\d+)\s*$", call)
            if call.startswith("futex("):
                period.append(("futex", 0))
            elif result:
                size = int(result[1])
                if re.match(r"(read|readv|pread64)\(", call) and "/nonzero.wav>" in call:
                    period.append(("source_read", size))
                if re.match(r"(write|writev)\(", call) and "/output.pcm>" in call:
                    period.append(("capture_write", size))
    else:
        raise ValueError("missing worker end marker")
    assert active is None

    groups = []
    labels = ("allocations_per_step", "frees_per_step", "steps", "submitted_frames")
    for line in (output / "measured.log").read_text().splitlines():
        match = re.fullmatch(r"EARPH_GROUP (\w+) (\d+) (\d+) (\d+) (\d+)", line)
        if match:
            groups.append({"class": match[1], **dict(zip(labels, map(int, match.groups()[1:])))})
    assert sum(group["steps"] for group in groups) == completed
    assert sum(group["submitted_frames"] for group in groups) == 98305
    return {
        "whole_step_rust_allocations": groups,
        "observed_syscalls": [
            {"step": key[0], "syscall_group": key[1], "calls": count, "bytes": transferred[key]}
            for key, count in sorted(calls.items())
        ],
    }


if __name__ == "__main__":
    print(json.dumps(summarize(Path(sys.argv[1])), indent=2))
