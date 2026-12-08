# ABOUTME: Check that silence insertion preserves both stereo channels through the final frame.
# ABOUTME: Reject gaps, repeated audio, changed tails and nonzero output during a hold.
import array
from pathlib import Path
import struct
import tempfile
import unittest

from compare import capture, inserted_silence


class RecorderStatus(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = Path(directory.name)
        self.status = self.directory / "rec-exit"
        self.report = self.directory / "run.txt"
        self.continuity = ("input: gaps 0 overlaps 0\noutput: gaps 0 overlaps 0\n"
                           "overruns_delta 0\nmax_output_clients_seen 2\n")
        # One stereo float32 frame in the same RIFF layout as loopcheck.
        wav = struct.pack("<4sI4s4sIHHIIHH4sIff", b"RIFF", 44, b"WAVE", b"fmt ", 16,
                          3, 2, 48000, 384000, 8, 32, b"data", 8, 0.25, -0.25)
        (self.directory / "capture.wav").write_bytes(wav)

    def test_completion_status_overrides_success_in_recorder_output(self):
        self.report.write_text(self.continuity + "exit 0\n")
        for status in (b"23\n", b"0", b""):
            with self.subTest(status=status):
                self.status.write_bytes(status)
                with self.assertRaisesRegex(ValueError, "Recorder failed"):
                    capture(self.directory)
        self.status.write_bytes(b"0\n")
        self.assertEqual(list(capture(self.directory)), [0.25, -0.25])

    def test_historical_capture_uses_the_last_exit_status(self):
        self.report.write_text("exit 23\nexit 0\n" + self.continuity)
        self.assertEqual(list(capture(self.directory)), [0.25, -0.25])
        self.report.write_text("exit 0\nexit 23\n" + self.continuity)
        with self.assertRaisesRegex(ValueError, "Recorder failed"):
            capture(self.directory)

    def test_comparison_refuses_a_recorder_still_writing_its_status(self):
        (self.directory / "rec-exit.tmp").write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "still running"):
            capture(self.directory)
        self.report.write_text(self.continuity + "exit 0\n")
        with self.assertRaisesRegex(ValueError, "still running"):
            capture(self.directory)


class PauseRecording(unittest.TestCase):
    def setUp(self):
        self.first = array.array("f", [1.0, -1.0]).tobytes()
        self.last = array.array("f", [0.25, -0.125]).tobytes()
        self.quiet = bytes(8)
        self.control = self.first + self.quiet + self.last

    def test_pause_inside_music_or_before_its_first_sample(self):
        held = self.first + self.quiet * 5 + self.last
        self.assertEqual(inserted_silence(self.control, held), 4 * 8)
        self.assertEqual(inserted_silence(self.control, self.control), 0)

    def test_replay_missing_final_frame_or_changed_channel(self):
        for recorded in (self.first + self.control, self.control[:-8], self.control[:-4] + bytes(4)):
            with self.subTest(recorded=recorded):
                with self.assertRaisesRegex(ValueError, "Playback changed"):
                    inserted_silence(self.control, recorded)
