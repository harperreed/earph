# ABOUTME: Tests the parts of the Sendspin loopback capture driver that need no Mac: head start, usage, and refusals.
# ABOUTME: Runs on any machine with Python 3.9 or later: python3 -m unittest test_loopback_capture.py
from argparse import Namespace
import contextlib
import io
import pathlib
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import loopback_capture as capture  # noqa: E402


def run(*arguments):
    """Runs the driver and returns its exit status and its error output."""
    errors = io.StringIO()
    with contextlib.redirect_stderr(errors), contextlib.redirect_stdout(io.StringIO()):
        status = capture.main(list(arguments))
    return status, errors.getvalue()


class LoopbackCapture(unittest.TestCase):
    def test_the_head_start_follows_the_pinned_server_formula(self):
        declared = {"min_buffer_ms": 200, "required_lead_time_ms": 150, "output_delay_ms": 0}
        self.assertEqual(capture.server_send_ahead_us(declared), 200_000)
        # A device latency of 160 ms raises both declared values.
        declared = {"min_buffer_ms": 360, "required_lead_time_ms": 310, "output_delay_ms": 0}
        self.assertEqual(capture.server_send_ahead_us(declared), 360_000)
        declared = {"min_buffer_ms": 100, "required_lead_time_ms": 150, "output_delay_ms": 20}
        self.assertEqual(capture.server_send_ahead_us(declared), 170_000)
        declared = {"min_buffer_ms": 0, "required_lead_time_ms": 0, "output_delay_ms": 0}
        self.assertEqual(capture.server_send_ahead_us(declared), 50_000)

    def test_recorder_failure_overrides_success_text(self):
        job = pathlib.Path(__file__).with_name("rec-job.sh")
        with tempfile.TemporaryDirectory() as directory:
            out = pathlib.Path(directory)
            recorder = out / "recorder"
            recorder.write_text("#!/bin/sh\necho 'previous device check: exit 0'\nexit 23\n")
            recorder.chmod(0o700)
            result = subprocess.run(["bash", job, out, "1", recorder])
            self.assertEqual(result.returncode, 23)
            self.assertEqual((out / "rec-exit").read_bytes(), b"23\n")
            self.assertIn("previous device check: exit 0", (out / "run.txt").read_text())
            with self.assertRaises(capture.Failure) as failed:
                capture.wait_for_recorder(out, 0)
            self.assertEqual(failed.exception.status, 4)

    def test_recorder_log_cannot_finish_a_running_job(self):
        with tempfile.TemporaryDirectory() as directory:
            out = pathlib.Path(directory)
            (out / "run.txt").write_text("exit 0\n")
            with self.assertRaises(capture.Failure) as waiting:
                capture.wait_for_recorder(out, 0)
            self.assertEqual(waiting.exception.status, 1)
            job = pathlib.Path(__file__).with_name("rec-job.sh")
            recorder = out / "recorder"
            (out / "rec-exit").write_text("23\n")
            recorder.write_text(
                "#!/bin/sh\n"
                'test ! -e "$(dirname "$3")/rec-exit" || exit 17\n'
                'test -f "$(dirname "$3")/rec-exit.tmp" || exit 18\n'
                "echo 'previous device check: exit 23'\n"
            )
            recorder.chmod(0o700)
            subprocess.run(["bash", job, out, "1", recorder], check=True)
            capture.wait_for_recorder(out, 0)
            self.assertEqual((out / "rec-exit").read_bytes(), b"0\n")

    def test_usage_errors_exit_with_status_2_and_show_the_usage(self):
        for arguments in ([], ["bogus", "--root", "/"], ["--bogus"], ["run", "--root", "/"], ["analyze", "name"]):
            status, errors = run(*arguments)
            self.assertEqual(status, 2, arguments)
        self.assertIn("usage: loopback_capture.py", errors)
        self.assertEqual(run("--help")[0], 0)

    def test_a_work_folder_that_others_can_read_is_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            pathlib.Path(directory).chmod(0o755)
            status, errors = run("--root", directory, "run", "name")
            self.assertEqual(status, 3)
            self.assertIn("mode 700", errors)

    def test_analyze_names_a_missing_run(self):
        with tempfile.TemporaryDirectory() as directory:
            status, errors = run("--root", directory, "analyze", "absent")
            self.assertEqual(status, 3)
            self.assertIn("run.json", errors)

    def test_recorder_covers_preambles_and_send_ahead_for_each_transition(self):
        for mode, gap_seconds, cut, expected in (
            ("end", 1.5, False, 300), ("clear", 1, True, 119),
            ("clear", 2, False, 242), ("gap", 2, False, 242),
        ):
            with self.subTest(mode=mode, cut=cut):
                options = Namespace(streams=3, seconds=3, transition=mode,
                    preamble_frames=30 * capture.RATE, lead_us=60_000_000)
                self.assertEqual(capture.recording_seconds(options, gap_seconds, cut), expected)

    def test_recorder_rounds_a_fractional_second_up(self):
        options = Namespace(streams=1, seconds=3, transition="end",
            preamble_frames=1, lead_us=None)
        self.assertEqual(capture.recording_seconds(options, 1.5, False), 19)

    def test_negative_preamble_is_refused_before_setup(self):
        with tempfile.TemporaryDirectory() as directory:
            status, error = run("--root", directory, "--earph", sys.executable,
                "--helper", sys.executable, "run", "negative", "--preamble-frames", "-1")
            self.assertEqual(status, 2)
            self.assertIn("--preamble-frames", error)


if __name__ == "__main__":
    unittest.main()
