import json
import os
import unittest
from pathlib import Path
from unittest import mock

from aiplays.__main__ import Launch
from aiplays.clock import Clock
from aiplays.experiment import Backoff, Experiment
from aiplays.journal import Journal
from aiplays.player import Action, Player

from .test_parts import FakeGame, Scratch

FAKE = str(Path(__file__).with_name("fake_claude.py"))


class FakeClaude(Scratch):
    def setUp(self):
        super().setUp()
        self.record = self.home / "calls.jsonl"
        patch = mock.patch.dict(os.environ, {"FAKE_CLAUDE_RECORD": str(self.record), "CLAUDECODE": "1"})
        patch.start()
        self.addCleanup(patch.stop)

    def mode(self, mode: str) -> None:
        os.environ["FAKE_CLAUDE_MODE"] = mode
        self.addCleanup(os.environ.pop, "FAKE_CLAUDE_MODE", None)

    def calls(self) -> list[dict]:
        return [json.loads(line) for line in self.record.read_text().splitlines()]


class PlayerTest(FakeClaude):
    def player(self, **options) -> Player:
        self.journal = Journal(self.home / "j.jsonl", Clock(100))
        return Player(self.home, self.journal, "RULES", {"blockheads": {"command": "x"}}, claude=FAKE, **options)

    def test_a_shift_fills_the_journal_and_keeps_the_session(self):
        player = self.player(model="sonnet", effort="low", budget=2.0)
        outcome = player.shift("begin", Clock(100))
        self.assertTrue(outcome.ok and outcome.spoke)
        self.assertEqual((player.session, player.spent), ("session-1", 0.25))
        kinds = [(e["kind"], e["text"]) for e in self.journal.tail(9)]
        self.assertEqual(kinds, [("thought", "I will walk to the tree."), ("action", "go 10 20"), ("result", "queued")])
        call = self.calls()[0]
        self.assertEqual(call["prompt"], "begin")
        self.assertIsNone(call["claudecode"])
        argv = call["argv"]
        self.assertEqual(argv[-2:], ["--tools", ""])
        self.assertEqual(argv[argv.index("--system-prompt") + 1], "RULES")
        self.assertEqual(argv[argv.index("--max-budget-usd") + 1], "2.00")
        self.assertNotIn("--resume", argv)
        player.shift("more", Clock(100))
        again = self.calls()[1]["argv"]
        self.assertEqual(again[again.index("--resume") + 1], "session-1")
        self.assertEqual(again[again.index("--max-budget-usd") + 1], "2.00")
        self.assertEqual(player.spent, 0.5)
        player.forget_session()
        player.shift("afresh", Clock(100))
        fresh = self.calls()[2]["argv"]
        self.assertNotIn("--resume", fresh)
        self.assertEqual(fresh[fresh.index("--max-budget-usd") + 1], "1.50")
        self.assertEqual(player.spent, 1.25)
        self.assertEqual(json.loads((self.home / "mcp.json").read_text()), {"mcpServers": {"blockheads": {"command": "x"}}})

    def test_failures_stalls_and_the_end_of_time_are_told_apart(self):
        self.mode("fails")
        outcome = self.player().shift("begin", Clock(100))
        self.assertEqual((outcome.ok, outcome.reason, outcome.spoke), (False, "usage limit reached", False))
        self.mode("hangs")
        self.assertEqual(self.player(stall=0.5).shift("begin", Clock(100)).reason, "nothing came from the AI for 0 s")
        self.assertEqual(self.player().shift("begin", Clock(0.5)).reason, "the time is up")

    def test_the_budget_ends_the_run(self):
        outcome = self.player(budget=0.2).shift("begin", Clock(100))
        self.assertTrue(outcome.budget_spent)

    def test_a_missing_result_is_a_failure(self):
        self.mode("quits")
        outcome = self.player().shift("begin", Clock(100))
        self.assertEqual(outcome.reason, "claude ended without a result (exit code 3)")

    def test_actions_read_like_commands(self):
        self.assertEqual(Action({"name": "mcp__notebook__write_notes", "input": {"text": "x"}}).text(), "write notes")
        self.assertEqual(Action({"name": "mcp__blockheads__select", "input": {"slot": 3}}).text(), "select 3")
        self.assertEqual(Action({"name": "mcp__notebook__read_notes"}).text(), "read notes")


class ExperimentTest(FakeClaude):
    def experiment(self, hours: float, **options) -> Experiment:
        return Experiment(self.home / "run", FakeGame(), hours, "RULES", claude=FAKE, overlay_port=0, rest=0.05, **options)

    def test_plays_until_the_time_is_up_and_writes_the_record(self):
        experiment = self.experiment(2.5 / 3600)
        summary = experiment.run()
        self.assertEqual(experiment.state, "finished")
        self.assertEqual(summary["inventory"], {"sand": 6})
        self.assertGreaterEqual(summary["counts"]["action"], 2)
        prompts = [call["prompt"] for call in self.calls()]
        self.assertTrue(prompts[0].startswith("The experiment begins now. 0:00:0"))
        self.assertIn("JACK is at 3,4", prompts[0])
        self.assertTrue(prompts[1].startswith("You ended your turn, but the experiment goes on."))
        home = self.home / "run"
        for name in ("journal.jsonl", "stats.csv", "state.json", "summary.json", "stream.jsonl", "mcp.json"):
            self.assertTrue((home / name).exists(), name)
        state = json.loads((home / "state.json").read_text())
        self.assertEqual(state["session"], "session-1")
        self.assertEqual(state["spent"], state["session_spent"])
        self.assertEqual(experiment.feed()["vitals"]["name"], "JACK")

    def test_a_run_is_carried_on_where_it_stopped(self):
        home = self.home / "run"
        home.mkdir()
        (home / "state.json").write_text(json.dumps({"played": 3600, "spent": 1.5}))
        (home / "notebook.md").write_text("home is at 5,6")
        Journal(home / "journal.jsonl", Clock(10)).add("thought", "I was building a tower.")
        experiment = self.experiment(1 + 2.5 / 3600)
        experiment.run()
        first = self.calls()[0]["prompt"]
        self.assertIn("your memory of it is gone. 1:00:0", first)
        self.assertIn("home is at 5,6", first)
        self.assertIn("- I was building a tower.", first)
        self.assertGreater(experiment.player.spent, 1.5)

    def test_waits_for_a_game_that_is_not_there_and_stops_at_the_budget(self):
        experiment = self.experiment(1.5 / 3600)
        experiment.game.down = True
        experiment.run()
        self.assertFalse(self.record.exists())
        spender = Experiment(self.home / "other", FakeGame(), 1, "RULES", claude=FAKE, overlay_port=None, rest=0.05, budget=0.2)
        spender.run()
        self.assertEqual(spender.state, "stopped")
        self.assertEqual(len(self.calls()), 1)

    def test_a_failing_ai_is_tried_again_later_with_a_fresh_session(self):
        self.mode("fails")
        experiment = self.experiment(3.5 / 3600)
        with mock.patch.object(Backoff, "take", return_value=0.3):
            experiment.run()
        calls = self.calls()
        self.assertGreaterEqual(len(calls), 3)
        self.assertIn("--resume", calls[1]["argv"])
        self.assertNotIn("--resume", calls[2]["argv"])
        self.assertIn("your memory of it is gone", calls[2]["prompt"])
        events = [e["text"] for e in experiment.journal.tail(50, ("event",))]
        self.assertTrue(any("the AI stopped: usage limit reached" in text for text in events))

    def test_backoff_doubles_up_to_its_limit(self):
        backoff = Backoff(30, 100)
        self.assertEqual([backoff.take() for _ in range(4)], [30, 60, 100, 100])
        backoff.reset()
        self.assertEqual(backoff.take(), 30)


class LaunchTest(FakeClaude):
    def test_the_command_line_builds_the_experiment(self):
        launch = Launch(["--hours", "0.0005", "--port", "47700", "--runs", str(self.home), "--claude", FAKE, "--overlay-port", "-1", "--model", "sonnet"])
        experiment = launch.experiment()
        self.assertIsNone(experiment.overlay)
        self.assertEqual(experiment.game.port, 47700)
        self.assertIn("## Your goal", experiment.player.system_prompt)
        self.assertEqual(experiment.player.model, "sonnet")
        self.assertEqual(experiment.clock.total, 1.8)

    def test_a_run_folder_given_from_where_one_stands_is_found_by_the_ai(self):
        os.chdir(self.home)
        self.addCleanup(os.chdir, Path(__file__).parent)
        experiment = Launch(["--continue", "old-run", "--claude", FAKE, "--overlay-port", "-1", "--timelapse", "0"]).experiment()
        self.assertEqual(experiment.home, self.home.resolve() / "old-run")
        servers = experiment.player.command()[experiment.player.command().index("--mcp-config") + 1]
        self.assertTrue(Path(servers).is_absolute())


if __name__ == "__main__":
    unittest.main()
