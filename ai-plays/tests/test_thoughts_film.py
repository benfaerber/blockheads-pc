import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "tools"))
from thoughts_film import Captions, Clip, FilmClock, Thought  # noqa: E402


class ThoughtTest(unittest.TestCase):
    def test_marks_and_line_breaks_go(self):
        thought = Thought(5.0, "**Got them!**\nThe `age_minutes` are  shown.")
        self.assertEqual(thought.text, "Got them! The age_minutes are shown.")

    def test_a_long_thought_is_cut_at_a_word(self):
        self.assertEqual(Thought(0, "one two three four").cut(9), "one two ...")
        self.assertEqual(Thought(0, "one two").cut(9), "one two")


class FilmClockTest(unittest.TestCase):
    def test_pictures_run_up_to_the_moment_a_clip_was_sealed(self):
        clock = FilmClock([Clip(1000.0, 30), Clip(1060.0, 30)], apart=2.0, fps=30)
        self.assertEqual(clock.length, 2.0)
        self.assertEqual(clock.seconds(0), 0.0)
        self.assertEqual(clock.seconds(1000.0), 29 / 30)
        self.assertEqual(clock.seconds(1058.0), 58 / 30)
        self.assertEqual(clock.seconds(5000.0), 2.0)

    def test_a_clip_sealed_soon_after_the_last_holds_closer_pictures(self):
        clock = FilmClock([Clip(1000.0, 30), Clip(1015.0, 30)], apart=2.0, fps=30)
        self.assertGreater(clock.taken[30], 1000.0)


class CaptionsTest(unittest.TestCase):
    def test_each_thought_shows_until_the_next(self):
        clock = FilmClock([Clip(1000.0, 300)], apart=2.0, fps=30)
        thoughts = [Thought(500.0, "first {one}"), Thought(700.0, "second"), Thought(700.0, "at once"), Thought(900.0, "last")]
        text = Captions(clock).text(thoughts)
        self.assertIn("0:00:00.00,0:00:10.00,Title", text)
        self.assertIn("0:00:01.63,0:00:04.97,Now,,0,0,0,,{\\clip(0,540,960,720)}first (one)", text)
        self.assertNotIn("}second", text.replace("{\\c&HFFFFFF&}", ""))
        self.assertIn("first (one)\\N\\Nsecond\\N\\N{\\c&HFFFFFF&}at once", text)
        self.assertIn("0:00:08.30,0:00:10.00,Now", text)

    def test_a_faster_film_has_earlier_captions(self):
        clock = FilmClock([Clip(1000.0, 300)], apart=2.0, fps=30)
        text = Captions(clock, faster=2.0).text([Thought(900.0, "last")])
        self.assertIn("0:00:04.15,0:00:05.00,Now", text)

    def test_stamp(self):
        self.assertEqual(Captions.stamp(3725.5), "1:02:05.50")


if __name__ == "__main__":
    unittest.main()
