# ABOUTME: Exercise package staging with expired and abandoned workspace leases.
# ABOUTME: Verify the producer publishes by hard link and leaves the inherited workspace untouched.
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from active_test_workspace import active_workspace
from package_stage import package_stage
from test_workspace import REPO, Run


def publish(output):
    with package_stage(output) as stage:
        candidate = Path(stage) / "candidate"
        candidate.write_bytes(b"package")
        os.link(candidate, output)
        print(json.dumps({"supervised": active_workspace(), "work": str(Path(stage).parent)}))


class PackageStageTest(unittest.TestCase):
    def test_stage_on_the_destination_device(self):
        with tempfile.TemporaryDirectory() as temporary:
            destination = Path(temporary)
            other_device = Path("/dev/shm")
            if not other_device.is_dir() or other_device.stat().st_dev == destination.stat().st_dev:
                self.skipTest("a second filesystem is required")
            output = destination / "package"
            env = dict(os.environ, EARPH_TEST_TMP_BASE=str(other_device), EARPH_TEST_WORK_ROOT="")
            result = subprocess.run([sys.executable, "-B", __file__, "--publish", str(output)],
                                    env=env, text=True, capture_output=True, check=True)
            observation = json.loads(result.stdout)
            self.assertTrue(observation["supervised"])
            self.assertEqual(Path(observation["work"]).parent.parent, destination)
            self.assertEqual(list(destination.iterdir()), [output])

    def test_recover_an_expired_or_abandoned_workspace(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            abandoned = Run(REPO, base)
            abandoned.create()
            abandoned.close_handles()
            self.addCleanup(abandoned.remove)
            for case, old_root in [("expired", base / "gone"), ("abandoned", abandoned.path)]:
                with self.subTest(case=case):
                    output = base / case
                    env = dict(os.environ, EARPH_TEST_TMP_BASE=str(base / "runs"),
                               EARPH_TEST_WORK_ROOT=str(old_root / "work"),
                               EARPH_TEST_SOCKET_ROOT=str(abandoned.short), TMPDIR=str(old_root / "work"))
                    result = subprocess.run([sys.executable, "-B", __file__, "--publish", str(output)],
                                            env=env, text=True, capture_output=True)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    observation = json.loads(result.stdout)
                    self.assertTrue(observation["supervised"])
                    self.assertTrue(Path(observation["work"]).is_relative_to(base / "runs"))
                    self.assertEqual(output.read_bytes(), b"package")
                    self.assertEqual(list((base / "runs").iterdir()), [])


if __name__ == "__main__":
    if sys.argv[1:2] == ["--publish"]:
        publish(Path(sys.argv[2]))
    else:
        if not active_workspace():
            launcher = REPO / "scripts/test-workspace"
            os.execv(launcher, [str(launcher), "--", sys.executable, "-B", *sys.argv])
        unittest.main()
