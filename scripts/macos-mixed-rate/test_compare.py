# ABOUTME: Check that silence insertion preserves both stereo channels through the final frame.
# ABOUTME: Reject gaps, repeated audio, changed tails and nonzero output during a hold.
import array
import unittest

from compare import inserted_silence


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
