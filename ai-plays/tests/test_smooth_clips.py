import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "tools"))
from smooth_clips import Smoothing, Stutter  # noqa: E402


class SmoothingTest(unittest.TestCase):
    def test_a_clip_of_repeats_stutters(self):
        with tempfile.TemporaryDirectory() as folder:
            smoothing = Smoothing(Path(folder), below=0.6)
            self.assertTrue(smoothing.stutters(12, 300))
            self.assertFalse(smoothing.stutters(297, 300))
            self.assertFalse(smoothing.stutters(0, 0))
            self.assertEqual(smoothing.run(), [])

    def test_the_clock_is_left_out_and_put_back(self):
        mending = Stutter(Path("clip-00001.mp4")).mending()
        self.assertIn("drawbox=0:980:300:100:black:fill,mpdecimate", mending)
        self.assertIn("framerate=fps=30", mending)
        self.assertTrue(mending.endswith("[b]crop=300:100:0:980[c];[s][c]overlay=0:980:eof_action=repeat[v]"))


if __name__ == "__main__":
    unittest.main()
