import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "tools"))
from highlight_reel import Caption, Moment, RunTimes, Storyboard  # noqa: E402


class CaptionTest(unittest.TestCase):
    def test_a_caption_names_who_speaks(self):
        marked = Caption("oops", "Sorry, {donkey}.", 7).marked()
        self.assertIn("THE AI  -  OOPS", marked)
        self.assertTrue(marked.endswith("\\N{\\r}Sorry, (donkey)."))
        self.assertEqual(Caption("oops", "x", 7).style, "Said")

    def test_a_title_stands_alone(self):
        title = Caption("title", "CAN AI PLAY\nTHE BLOCKHEADS?", 4)
        self.assertEqual(title.marked(), "CAN AI PLAY\\NTHE BLOCKHEADS?")
        self.assertEqual(title.style, "Card")


class StoryboardTest(unittest.TestCase):
    BOARD = {
        "slow": 2,
        "lead": 30,
        "moments": [
            {"at": "0:01:10", "captions": [{"kind": "title", "text": "TITLE", "seconds": 4}]},
            {"at": "12:00:00", "captions": [{"kind": "goal", "text": "Go on."}, {"kind": "win", "text": "Done.", "seconds": 6}]},
        ],
    }

    def board(self) -> Storyboard:
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "highlights.json"
            path.write_text(json.dumps(self.BOARD))
            return Storyboard.of_file(path)

    def test_a_moment_lasts_as_long_as_its_captions(self):
        board = self.board()
        self.assertEqual((board.slow, board.lead), (2.0, 30.0))
        self.assertEqual([moment.seconds for moment in board.moments], [4.0, 14.0])
        self.assertEqual(board.moments[1].played, 43200.0)

    def test_captions_follow_each_other(self):
        text = self.board().captions()
        self.assertIn("Dialogue: 0,0:00:00.15,0:00:03.85,Card,,0,0,0,,TITLE", text)
        self.assertIn("Dialogue: 0,0:00:04.15,0:00:11.85,Said", text)
        self.assertIn("Dialogue: 0,0:00:12.15,0:00:17.85,Said", text)

    def test_clock(self):
        self.assertEqual(Moment.clock("1:02:03"), 3723.0)


class RunTimesTest(unittest.TestCase):
    def test_a_time_played_becomes_a_time_on_the_wall(self):
        with tempfile.TemporaryDirectory() as folder:
            journal = Path(folder) / "journal.jsonl"
            rows = [{"at": 1000.0, "played": 0.0}, {"at": 1100.0, "played": 100.0}, {"at": 1900.0, "played": 200.0}]
            journal.write_text("not json\n" + "".join(json.dumps(row) + "\n" for row in rows))
            times = RunTimes(journal)
            self.assertEqual(times.wall(100.0), 1100.0)
            self.assertEqual(times.wall(190.0), 1890.0)
            self.assertEqual(times.wall(500.0), 2200.0)


if __name__ == "__main__":
    unittest.main()
