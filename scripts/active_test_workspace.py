#!/usr/bin/env python3
# ABOUTME: Check whether a qualification still belongs to a supervised workspace.
# ABOUTME: Reject expired leases and temporary paths outside the run before allocating fixtures.
import fcntl
import json
import os
import stat
from pathlib import Path
import sys

sys.dont_write_bytecode = True
from test_workspace import LEASE, identity, private_dir


def active_workspace():
    try:
        work = Path(os.environ["EARPH_TEST_WORK_ROOT"])
        short = Path(os.environ["EARPH_TEST_SOCKET_ROOT"])
        temp = Path(os.environ["TMPDIR"]).resolve(strict=True)
        if work.name != "work" or not work.is_dir() or work.is_symlink():
            return False
        if not temp.is_dir() or not (temp.is_relative_to(work.resolve()) or temp.samefile(work)):
            return False
        parent = work.parent
        if not parent.name.startswith("earph-run-") or not private_dir(parent):
            return False
        fd = os.open(work, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            try:
                fcntl.flock(fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
            except BlockingIOError:
                marker = os.open(parent / LEASE, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
                with os.fdopen(marker, "rb") as lease:
                    info = os.fstat(marker)
                    if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_nlink != 1:
                        return False
                    record = json.loads(lease.read(8193)) if info.st_size <= 8192 else {}
                return record["directory"] == identity(parent) and record["short_id"] == identity(short)
            return False
        finally:
            os.close(fd)
    except (OSError, ValueError, KeyError, TypeError, RuntimeError):
        return False


if __name__ == "__main__":
    sys.exit(0 if active_workspace() else 1)
