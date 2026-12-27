#!/usr/bin/env python3
# ABOUTME: Exercise the test supervisor and cleanup command with real files and child processes.
# ABOUTME: Check that a failed or interrupted run leaves its neighbors intact.
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest

SCRIPTS = Path(__file__).resolve().parent
REPO = SCRIPTS.parent


class WorkspaceTests(unittest.TestCase):
    def setUp(self):
        base = Path(os.environ.get("EARPH_TEST_WORK_ROOT") or os.environ.get("EARPH_TEST_TMP_BASE") or REPO / "target/tmp")
        base.mkdir(parents=True, exist_ok=True)
        owner = tempfile.TemporaryDirectory(dir=base)
        self.addCleanup(owner.cleanup)
        self.base = Path(owner.name)
        self.env = {**os.environ, "EARPH_TEST_TMP_BASE": str(self.base)}
        self.record = self.base / "observed"
        self.cmd = [SCRIPTS / "test-workspace", "--", sys.executable, "-c"]

    def test_failure_and_signal_reap_child_and_remove_only_run_files(self):
        sentinel = self.base / "keep"
        sentinel.write_text("retained")
        record = """
import os, sys, subprocess, tempfile, pathlib, json, time
p = pathlib.Path(tempfile.mkdtemp(prefix='er-'))
(p / 'trace').write_bytes(b'x' * 10000)
child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(300)'])
pathlib.Path(sys.argv[1]).write_text(json.dumps([str(p),child.pid,os.environ['EARPH_TEST_SOCKET_ROOT']]))
if sys.argv[2] == 'wait': time.sleep(300)
sys.exit(12)
"""
        for mode in ("fail", "wait"):
            proc = subprocess.Popen(self.cmd + [record, self.record, mode], env=self.env)
            try:
                for _ in range(500):
                    if self.record.exists() or proc.poll() is not None:
                        break
                    time.sleep(.01)
                if mode == "wait":
                    proc.terminate()
                self.assertEqual(proc.wait(10), 143 if mode == "wait" else 12)
                raw, pid, short = json.loads(self.record.read_text())
                self.assertTrue(Path(raw).is_relative_to(self.base))
                self.assertFalse(Path(raw).exists())
                self.assertFalse(Path(short).exists())
                if sys.platform.startswith("linux"):
                    self.assertFalse(Path(f"/proc/{pid}").exists())
                self.record.unlink()
                self.assertEqual(list(self.base.iterdir()), [sentinel])
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait()

    def test_supervisor_waits_for_an_exited_child_that_another_process_still_owns(self):
        # macOS refuses to signal a process group that holds only exited processes.
        script = """
import os, time
ready, report = os.pipe()
if os.fork() == 0:
    exited, held = os.pipe()
    child = os.fork()
    if child == 0:
        os._exit(0)
    os.close(held)
    os.read(exited, 1)
    time.sleep(.1)
    os.setpgid(0, 0)
    os.write(report, b'x')
    time.sleep(1)
    os._exit(0)
os.read(ready, 1)
"""
        done = subprocess.run(self.cmd + [script], env=self.env, capture_output=True, text=True, timeout=15)
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        self.assertEqual(list(self.base.iterdir()), [])

    def test_cleaner_ignores_unregistered_paths_and_active_leases(self):
        sentinel = self.base / "earph-run-unmanaged"
        sentinel.mkdir()
        (sentinel / "receipt").touch()
        (self.base / "earph-run-link").symlink_to(sentinel, target_is_directory=True)
        args = [SCRIPTS / "clean-test-artifacts", "--no-sizes"]
        child = """
import os,pathlib,subprocess,sys
root=pathlib.Path(os.environ['EARPH_TEST_WORK_ROOT'])
subprocess.run(sys.argv[1:]+['--delete'],check=True)
assert root.is_dir()
"""
        subprocess.run(self.cmd + [child, *args], env=self.env, check=True)
        self.assertTrue((sentinel / "receipt").is_file())

    def test_supervisor_preserves_a_replaced_short_directory(self):
        script = """
import os, pathlib, sys
p = pathlib.Path(os.environ['EARPH_TEST_SOCKET_ROOT'])
p.rename(str(p) + '.moved')
p.mkdir(mode=0o700)
(p / 'receipt').touch()
pathlib.Path(sys.argv[1]).write_text(str(p))
"""
        proc = subprocess.run(self.cmd + [script, self.record], env=self.env, capture_output=True)
        short = Path(self.record.read_text())
        moved = short.with_name(short.name + ".moved")
        try:
            self.assertNotEqual(proc.returncode, 0)
            self.assertTrue((short / "receipt").is_file())
        finally:
            # Both directories were created for this test. Restore the recorded identity for recovery.
            if (short / "receipt").exists():
                (short / "receipt").unlink()
                short.rmdir()
            moved.rename(short)
            subprocess.run([SCRIPTS / "clean-test-artifacts", "--no-sizes", "--delete"],
                           env=self.env, check=True, stdout=subprocess.PIPE)
            if short.exists():
                short.rmdir()

    def test_dead_supervisor_preserves_run_with_detached_worker(self):
        if sys.platform.startswith("linux"):
            from test_workspace import enable_subreaper
            enable_subreaper()
        script = """
import json, os, pathlib, subprocess, sys, time
marker = pathlib.Path(os.environ['TMPDIR']) / 'er-live'
marker.touch()
child = subprocess.Popen([sys.executable,'-c','import time; time.sleep(30)'], start_new_session=True)
pathlib.Path(sys.argv[1]).write_text(json.dumps([str(marker), os.environ['EARPH_TEST_SOCKET_ROOT'],
                                                 os.getpid(), child.pid]))
time.sleep(30)
"""
        proc = subprocess.Popen(self.cmd + [script, self.record], env=self.env)
        for _ in range(500):
            if self.record.exists():
                break
            time.sleep(.01)
        marker, short, parent, child = json.loads(self.record.read_text())
        try:
            proc.kill()
            proc.wait(5)
            os.kill(parent, signal.SIGTERM)
            if sys.platform.startswith("linux"):
                os.waitpid(parent, 0)
            for _ in range(500):
                try:
                    os.killpg(parent, 0)
                except ProcessLookupError:
                    break
                time.sleep(.01)
            report = subprocess.check_output([SCRIPTS / "clean-test-artifacts", "--delete", "--no-sizes"],
                                             env=self.env, text=True)
            self.assertIn("interrupted this boot; preserved", report)
            self.assertTrue(Path(marker).exists(), report)
            os.kill(child, 0)
        finally:
            proc.kill()
            proc.wait()
            for pid in (parent, child):
                try:
                    os.kill(pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            if sys.platform.startswith("linux"):
                os.waitpid(child, 0)
            if Path(short).exists():
                Path(short).rmdir()

    def test_direct_suite_does_not_recreate_an_expired_root(self):
        expired = self.base / "finished" / "work"
        env = {**self.env, "EARPH_TEST_WORK_ROOT": str(expired)}
        case = "WorkspaceTests.test_active_workspace_requires_a_held_lease_and_its_socket_directory"
        result = subprocess.run([sys.executable, "-B", __file__, case], env=env, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(expired.parent.exists())

    def test_active_workspace_requires_a_held_lease_and_its_socket_directory(self):
        from test_workspace import LEASE, Run
        import fcntl

        run = Run(REPO, self.base)
        run.create()
        self.addCleanup(run.remove)
        work = str(run.path / "work")
        env = {**self.env, "TMPDIR": work, "EARPH_TEST_WORK_ROOT": work, "EARPH_TEST_SOCKET_ROOT": str(run.short)}
        probe = [SCRIPTS / "active_test_workspace.py"]
        self.assertEqual(subprocess.run(probe, env=env).returncode, 0)
        wrong_socket = {**env, "EARPH_TEST_SOCKET_ROOT": str(self.base)}
        self.assertEqual(subprocess.run(probe, env=wrong_socket).returncode, 1)
        outside_temp = {**env, "TMPDIR": str(self.base)}
        self.assertEqual(subprocess.run(probe, env=outside_temp).returncode, 1)
        ordinary_file = Path(work) / "file"
        ordinary_file.touch()
        with self.subTest("TMPDIR must be a directory"):
            self.assertEqual(subprocess.run(probe, env={**env, "TMPDIR": str(ordinary_file)}).returncode, 1)
        run.close_handles()
        self.assertEqual(subprocess.run(probe, env=env).returncode, 1)
        with (run.path / LEASE).open("rb") as inspector:
            fcntl.flock(inspector, fcntl.LOCK_EX)
            with self.subTest("cleanup scan holds the stale lease"):
                self.assertEqual(subprocess.run(probe, env=env).returncode, 1)

    def test_default_go_build_cache_follows_run_lifetime(self):
        env = self.env.copy()
        env.pop("GOCACHE", None)
        script = "import os; print(os.environ['GOCACHE'])"
        value = subprocess.check_output(self.cmd + [script], env=env, text=True)
        path = Path(value.strip())
        self.assertTrue(path.is_relative_to(self.base))
        self.assertFalse(path.parent.exists())

    def test_cargo_metadata_selects_a_disposable_target(self):
        env = self.env.copy()
        env.pop("CARGO_TARGET_DIR", None)
        command = [SCRIPTS / "test-workspace", "--", "cargo", "metadata", "--no-deps",
                   "--offline", "--format-version", "1"]
        report = subprocess.check_output(command, env=env, cwd=REPO)
        target = Path(json.loads(report)["target_directory"])
        self.assertTrue(target.is_relative_to(self.base))
        self.assertFalse(target.parent.exists())

    def test_ram_backed_base_refuses_to_launch(self):
        shm = Path("/dev/shm")
        if not sys.platform.startswith("linux") or not shm.is_dir():
            self.skipTest("requires Linux shared memory")
        with tempfile.TemporaryDirectory(dir=shm) as base:
            result = subprocess.run(self.cmd + ["raise AssertionError('unexpected launch')"],
                                    env={**self.env, "EARPH_TEST_TMP_BASE": base},
                                    capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("disk-backed", result.stderr)
            self.assertEqual(list(Path(base).iterdir()), [])

    def test_dry_run_preserves_stale_lease_delete_reclaims_it(self):
        create = """
import os,sys
from pathlib import Path
sys.path.insert(0,sys.argv[1])
from test_workspace import Run
r=Run(Path(sys.argv[2]),Path(sys.argv[3]))
r.create()
Path(sys.argv[4]).write_text(str(r.path))
os._exit(0)
"""
        subprocess.run([sys.executable, "-B", "-c", create, SCRIPTS, REPO, self.base, self.record], check=True)
        stale = Path(self.record.read_text())
        clean = [SCRIPTS / "clean-test-artifacts", "--no-sizes"]
        report = subprocess.check_output(clean, env=self.env, text=True)
        self.assertIn(str(stale), report)
        self.assertTrue(stale.exists())
        subprocess.run(clean + ["--delete"], env=self.env, check=True)
        self.assertFalse(stale.exists())


if __name__ == "__main__":
    from active_test_workspace import active_workspace

    if not active_workspace():
        launcher = SCRIPTS / "test-workspace"
        os.execv(launcher, [str(launcher), "--", sys.executable, "-B", *sys.argv])
    unittest.main()
