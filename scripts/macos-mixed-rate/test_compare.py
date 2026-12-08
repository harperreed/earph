# ABOUTME: Check that silence insertion preserves both stereo channels through the final frame.
# ABOUTME: Reject gaps, repeated audio, changed tails and nonzero output during a hold.
import array
import copy
import json
from pathlib import Path
import struct
import tempfile
import unittest

from compare import capture, compare, inserted_silence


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


class ZeroGainRecording(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.straight = Path(root.name) / "straight"
        self.zero = Path(root.name) / "settled-zero"
        self.straight.mkdir()
        self.zero.mkdir()
        formats = {"source_hz": 44100, "device_hz": 48000}
        self.control = {"case": "straight", "source_sha256": "a" * 64, "formats": formats,
                        "source_frames": 88200, "end": {"source_position_frames": 88200}}
        self.trial = dict(copy.deepcopy(self.control), case="settled-zero", timebase=[1, 1], pause_return_ns=500000000,
                          paused={"transport": "paused", "source_position_frames": 22050},
                          held={"transport": "paused", "source_position_frames": 22050, "software_gain_zero": True},
                          resumed={"transport": "playing", "source_position_frames": 54000,
                                   "software_gain_zero": True, "muted": False})
        audio = struct.pack("<ff", .25, -.25) * 24000 + bytes(8 * 48000)
        header = struct.pack("<4sI4s4sIHHIIHH4sI", b"RIFF", 36 + len(audio), b"WAVE", b"fmt ",
                             16, 3, 2, 48000, 384000, 8, 32, b"data", len(audio))
        (self.zero / "capture.wav").write_bytes(header + audio)
        (self.zero / "times.csv").write_text("direction,host_time,frames\ninput,0,72000\n")
        (self.zero / "run.txt").write_text("input: gaps 0 overlaps 0\noutput: gaps 0 overlaps 0\n"
                                           "overruns_delta 0\nmax_output_clients_seen 2\n")
        (self.zero / "rec-exit").write_bytes(b"0\n")

    def run_comparison(self):
        for directory, trace in ((self.straight, self.control), (self.zero, self.trial)):
            (directory / "trace.json").write_text(json.dumps(trace))
        return compare(self.straight, self.zero)

    def test_resume_advances_within_the_source_while_the_recording_stays_quiet(self):
        result = self.run_comparison()
        self.assertEqual(result["source_frames_advanced_after_resume"], 31950)
        self.assertEqual(result["verified_silent_frames_from_confirmed_pause_to_capture_end"], 48000)
        for position in (22049, 22050, 88201):
            with self.subTest(position=position):
                self.trial["resumed"]["source_position_frames"] = position
                with self.assertRaisesRegex(ValueError, "Resume"):
                    self.run_comparison()

    def test_both_matching_runs_must_use_the_mixed_rates(self):
        for trace in (self.control, self.trial):
            trace["formats"]["source_hz"] = 48000
        with self.assertRaisesRegex(ValueError, "44.1 kHz"):
            self.run_comparison()

    def test_resume_uses_the_held_position_after_gain_reconfiguration(self):
        self.trial["paused"]["source_position_frames"] = 309888
        self.trial["held"]["source_position_frames"] = 305289
        self.trial["resumed"]["source_position_frames"] = 328320
        for trace in (self.control, self.trial):
            trace["source_frames"] = 749700
            trace["end"]["source_position_frames"] = 749700
        self.assertEqual(self.run_comparison()["source_frames_advanced_after_resume"], 23031)

    def test_control_reaches_eof(self):
        self.control["end"] = {"source_position_frames": 88199}
        with self.assertRaisesRegex(ValueError, "EOF"):
            self.run_comparison()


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
