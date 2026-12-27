# ABOUTME: Owns disposable test directories, their lease and supervised subprocesses.
# ABOUTME: Reuses the same ownership checks for interrupted-run cleanup.
import ctypes
import errno
import fcntl
import json
import os
import re
from pathlib import Path
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time

REPO = Path(__file__).resolve().parent.parent
SHORT_BASE = Path("/var/tmp").resolve()
LEASE = ".earph-test-lease-v1"
GIB = 1024 ** 3


def configured_base(repo):
    return Path(os.environ.get("EARPH_TEST_TMP_BASE") or repo / "target/tmp").absolute()


def check_disk(path):
    if sys.platform.startswith("linux"):
        kind = subprocess.check_output(["stat", "-f", "-c", "%T", path], text=True).strip()
        if kind in {"tmpfs", "ramfs"}:
            raise ValueError(f"test data requires a disk-backed directory: {path} ({kind})")


def boot_id():
    if sys.platform.startswith("linux"):
        return Path("/proc/sys/kernel/random/boot_id").read_text().strip()
    if sys.platform == "darwin":
        return subprocess.check_output(["/usr/sbin/sysctl", "-n", "kern.boottime"], text=True).strip()
    return None


def identity(path):
    s = path.lstat()
    return [s.st_dev, s.st_ino]


def private_dir(path):
    s = path.lstat()
    return stat.S_ISDIR(s.st_mode) and s.st_uid == os.getuid() and s.st_mode & 0o077 == 0


def mounted_below(path):
    if sys.platform.startswith("linux"):
        for line in Path("/proc/self/mountinfo").read_text().splitlines():
            mount = re.sub(r"\\([0-7]{3})", lambda m: chr(int(m[1], 8)), line.split()[4])
            if Path(mount).is_relative_to(path):
                return True
    elif sys.platform == "darwin":
        mounts = subprocess.check_output(["/sbin/mount"], text=True)
        for entry in mounts.splitlines():
            mount = entry.rsplit(" (", 1)[0].partition(" on ")[2]
            if not mount.startswith("/"):
                raise RuntimeError("cannot identify a mounted filesystem")
            mount = re.sub(r"\\([0-7]{3})", lambda m: chr(int(m[1], 8)), mount)
            if Path(mount).is_relative_to(path):
                return True
    else:
        raise RuntimeError("cannot check for mounted filesystems on this platform")
    return False


class Run:
    def __init__(self, repo, base):
        self.repo = repo.resolve()
        self.base = base
        self.path = self.short = self.lease = self.work_fd = None
        self.owned = {}
        self.boot = boot_id()

    def create(self):
        self.base.mkdir(parents=True, exist_ok=True)
        self.base = self.base.resolve()
        check_disk(self.base)
        check_disk(SHORT_BASE)
        self.path = Path(tempfile.mkdtemp(prefix="earph-run-", dir=self.base))
        self.owned[self.path] = identity(self.path)
        try:
            self.lease = (self.path / LEASE).open("x+")
            fcntl.flock(self.lease, fcntl.LOCK_EX)
            self.short = Path(tempfile.mkdtemp(prefix="es-", dir=SHORT_BASE))
            self.owned[self.short] = identity(self.short)
            self.record(0, "allocated")
            work = self.path / "work"
            work.mkdir()
            self.work_fd = os.open(work, os.O_RDONLY | os.O_DIRECTORY)
            # Inspectors lock the lease file. Only the supervisor locks the work directory.
            fcntl.flock(self.work_fd, fcntl.LOCK_EX)
        except BaseException:
            self.remove()
            raise

    def record(self, pgid, phase):
        self.lease.seek(0)
        json.dump(dict(repo=str(self.repo), directory=self.owned[self.path], short=str(self.short),
                       short_id=self.owned[self.short], pgid=pgid, boot=self.boot, phase=phase), self.lease)
        self.lease.truncate()
        self.lease.flush()

    def remove(self):
        try:
            for path, original in self.owned.items():
                if os.path.lexists(path) and identity(path) != original:
                    raise RuntimeError(f"test directory was replaced; preserved {path}")
            if any(mounted_below(path) for path in self.owned):
                raise RuntimeError("test workspace contains a mount; preserved")
            if self.short is not None and self.short.exists():
                shutil.rmtree(self.short)
            if self.path is not None and self.path.exists():
                shutil.rmtree(self.path)
        finally:
            self.close_handles()

    def close_handles(self):
        if self.work_fd is not None:
            os.close(self.work_fd)
            self.work_fd = None
        if self.lease is not None:
            self.lease.close()


def group_exists(pgid):
    try:
        os.killpg(pgid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def inspect_run(path, repo, delete):
    """Only remove an unlocked private run and the exact short directory it created."""
    if not path.name.startswith("earph-run-") or not private_dir(path):
        return "unmanaged"
    try:
        fd = os.open(path / LEASE, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except (FileNotFoundError, PermissionError):
        return "unmanaged"
    except OSError as e:
        if e.errno == errno.ELOOP:
            return "unmanaged"
        raise
    with os.fdopen(fd, "rb") as lease:
        s = os.fstat(fd)
        if not stat.S_ISREG(s.st_mode) or s.st_uid != os.getuid() or s.st_size > 8192 or s.st_nlink != 1:
            return "unmanaged"
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return "active"
        try:
            m = json.load(lease)
            short = Path(m["short"])
            if (m["repo"] != str(repo) or m["directory"] != identity(path)
                    or short.parent != SHORT_BASE or not short.name.startswith("es-")
                    or not isinstance(m["pgid"], int) or m["pgid"] < 0
                    or m["phase"] not in {"allocated", "running", "drained"}):
                return "unmanaged"
            if short.is_symlink() or (short.exists() and
                    (not private_dir(short) or m["short_id"] != identity(short))):
                return "unmanaged"
        except (ValueError, TypeError, KeyError):
            return "unmanaged"
        if m["phase"] == "running" and (not m.get("boot") or m["boot"] == boot_id()):
            # A detached descendant can close the inherited lease and outlive the original group.
            return "interrupted this boot; preserved"
        if mounted_below(path) or mounted_below(short):
            return "mounted; preserved"
        if not delete:
            return "stale"
        if not os.path.samestat(os.fstat(fd), (path / LEASE).lstat()) or identity(path) != m["directory"]:
            return "changed during scan; preserved"
        if short.exists():
            if identity(short) != m["short_id"]:
                return "changed during scan; preserved"
            shutil.rmtree(short)
        shutil.rmtree(path)
        return "deleted"


def enable_subreaper():
    if sys.platform.startswith("linux"):
        libc = ctypes.CDLL(None, use_errno=True)
        if libc.prctl(36, 1, 0, 0, 0) != 0:  # PR_SET_CHILD_SUBREAPER
            raise OSError(ctypes.get_errno(), "cannot supervise orphaned test processes")


def stop_children(group):
    # Children that start a new session are adopted on Linux when their parent exits.
    adopted = Path(f"/proc/self/task/{os.getpid()}/children")
    start = time.monotonic()
    while True:
        try:
            while os.waitpid(-1, os.WNOHANG)[0] > 0:
                pass
        except ChildProcessError:
            if not group_exists(group):
                return
        sig = signal.SIGTERM if time.monotonic() - start < 1 else signal.SIGKILL
        try:
            os.killpg(group, sig)
        except ProcessLookupError:
            pass
        except PermissionError:
            # macOS refuses a group that holds only exited processes. Wait for their parent to reap them.
            pass
        if adopted.exists():
            for pid in adopted.read_text().split():
                try:
                    os.kill(int(pid), sig)
                except ProcessLookupError:
                    pass
        if time.monotonic() - start > 8:
            raise RuntimeError("test subprocesses did not exit; workspace preserved")
        time.sleep(.02)


def supervise(args):
    enable_subreaper()
    caught = []
    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, lambda n, _: caught.append(n))
    run = Run(REPO, configured_base(REPO))
    budget = int(os.environ.get("EARPH_TEST_DISK_BUDGET_BYTES", 32 * GIB))
    if budget <= 0:
        raise ValueError("EARPH_TEST_DISK_BUDGET_BYTES must be positive")
    run.create()
    process = None
    try:
        work = str(run.path / "work")
        env = dict(os.environ, TMPDIR=work, TMP=work, TEMP=work, GOTMPDIR=work,
                   EARPH_TEST_WORK_ROOT=work, EARPH_TEST_SOCKET_ROOT=str(run.short),
                   EARPH_TEST_TMP_BASE=str(run.base))
        env.setdefault("GOCACHE", str(run.path / "go-cache"))
        # Cargo respects an explicitly selected cache; the default check build is disposable.
        entry = Path(args[0])
        if entry.name == "cargo" or entry.resolve() in (REPO / "scripts/check", REPO / "scripts/check-room"):
            env.setdefault("CARGO_TARGET_DIR", str(run.path / "build"))
            env.setdefault("CARGO_INCREMENTAL", "0")
        disks = [run.path, run.short]
        for key in ("CARGO_TARGET_DIR", "GOCACHE"):
            if not env.get(key) or env[key] == "off":
                continue
            cache = Path(env[key]).absolute()
            while not cache.exists():
                cache = cache.parent
            check_disk(cache)
            disks.append(cache)
        before = {p.stat().st_dev: (p, shutil.disk_usage(p).free) for p in disks}
        def space_ok():
            for p, initial in before.values():
                free = shutil.disk_usage(p).free
                if free < GIB or initial - free > budget:
                    print(f"test disk budget or 1 GiB reserve reached on {p}", file=sys.stderr)
                    return False
            return True
        if not space_ok():
            return 75
        run.record(0, "running")
        process = subprocess.Popen(args, env=env, start_new_session=True, pass_fds=(run.lease.fileno(),))
        run.record(process.pid, "running")
        while not caught:
            try:
                code = process.wait(timeout=.5)
                if code == 0 and not space_ok():
                    return 75
                return code if code >= 0 else 128 - code
            except subprocess.TimeoutExpired:
                if not space_ok():
                    return 75
        return 128 + caught[0]
    finally:
        if process is not None:
            stop_children(process.pid)
            run.record(0, "drained")
        run.remove()
