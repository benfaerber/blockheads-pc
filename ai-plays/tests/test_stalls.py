import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "tools"))
from watch_stalls import Stalls  # noqa: E402


class StallsTest(unittest.TestCase):
    def test_a_notice_counts_once_it_has_stayed(self):
        stalls = Stalls(notice_patience=180)
        fuel = {"notice": "CHRISTOPHER IS OUT OF FUEL."}
        self.assertIsNone(stalls.lasting_notice(fuel, 1000))
        self.assertIsNone(stalls.lasting_notice(fuel, 1100))
        self.assertEqual(stalls.lasting_notice(fuel, 1180), "CHRISTOPHER IS OUT OF FUEL.")
        self.assertIn("fuel tool", stalls.advice("CHRISTOPHER IS OUT OF FUEL."))
        self.assertIsNone(stalls.advice("CHRISTOPHER REFUSES TO WORK DUE TO EXHAUSTION."))

    def test_tips_and_changing_notices_do_not_count(self):
        stalls = Stalls(notice_patience=180)
        self.assertIsNone(stalls.lasting_notice({"notice": "TIP: WARP IN ANOTHER BLOCKHEAD"}, 0))
        self.assertIsNone(stalls.lasting_notice({"notice": "TIP: WARP IN ANOTHER BLOCKHEAD"}, 500))
        self.assertIsNone(stalls.lasting_notice({"notice": "A"}, 600))
        self.assertIsNone(stalls.lasting_notice({"notice": "B"}, 900))
        self.assertIsNone(stalls.lasting_notice({"notice": None}, 2000))

    def test_quiet_and_weak(self):
        stalls = Stalls(quiet_patience=600)
        self.assertFalse(stalls.quiet(1000, 1500))
        self.assertTrue(stalls.quiet(1000, 1600))
        self.assertTrue(Stalls.weak({"health": 0.2}))
        self.assertFalse(Stalls.weak({"health": 0.9}))
        self.assertFalse(Stalls.weak({}))

    def test_the_same_refusal_again_and_again(self):
        stalls = Stalls(answers=6, refused=4)
        fine = {"kind": "result", "text": '{\n  "queued": true\n}'}
        refused = [{"kind": "result", "text": f"nothing to do at x={x} y=5, or cannot reach it"} for x in range(4)]
        thought = {"kind": "thought", "text": "nothing works"}
        self.assertIsNone(stalls.repeated_refusal([fine, fine, fine, *refused[:3], thought]))
        found = stalls.repeated_refusal([fine, fine, *refused, thought])
        self.assertEqual(found, "4 of the last 6 answers: nothing to do at x=N y=N, or cannot reach it")


if __name__ == "__main__":
    unittest.main()
