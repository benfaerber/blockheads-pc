import json
import os
import stat
import threading
from pathlib import Path

from aiplays.clock import Clock
from aiplays.control import Remote, Run
from aiplays.experiment import Experiment
from aiplays.inbox import Inbox
from aiplays.journal import Journal

from .test_parts import FakeGame, Scratch
from .test_run import FAKE, FakeClaude


class InboxTest(Scratch):
    def test_messages_wait_once(self):
        inbox = Inbox(self.home / "inbox.md")
        self.assertEqual(inbox.take(), [])
        inbox.leave("build  a tower\nby the portal")
        inbox.leave("and say hello")
        self.assertEqual(inbox.take(), ["build a tower by the portal", "and say hello"])
        self.assertEqual(inbox.take(), [])


class MessageTest(FakeClaude):
    def test_the_ai_is_told_what_was_left_for_it(self):
        home = self.home / "run"
        home.mkdir()
        Inbox(home / "inbox.md").leave("please build a tower")
        experiment = Experiment(home, FakeGame(), 2.5 / 3600, "RULES", claude=FAKE, overlay_port=None, rest=0.05)
        experiment.run()
        prompts = [call["prompt"] for call in self.calls()]
        self.assertIn("The person running the experiment left you a message:\n- please build a tower", prompts[0])
        self.assertNotIn("left you a message", prompts[1])
        events = [entry["text"] for entry in experiment.journal.tail(50, ("event",))]
        self.assertIn("the person running the experiment says: please build a tower", events)
        self.assertFalse((home / "harness.pid").exists())

    def test_a_message_cuts_a_long_turn_short(self):
        self.mode("hangs")
        home = self.home / "run"
        experiment = Experiment(home, FakeGame(), 3.5 / 3600, "RULES", claude=FAKE, overlay_port=None, rest=0.05)
        timer = threading.Timer(1.5, Inbox(home / "inbox.md").leave, ["come home"])
        timer.start()
        self.addCleanup(timer.cancel)
        experiment.run()
        calls = self.calls()
        self.assertEqual(len(calls), 2)
        self.assertNotIn("come home", calls[0]["prompt"])
        self.assertTrue(calls[1]["prompt"].startswith("Your turn was cut short, because there is a message for you."))
        self.assertIn("- come home", calls[1]["prompt"])
        self.assertIn("--resume", calls[1]["argv"])


class RemoteTest(Scratch):
    def run_folder(self) -> Path:
        home = self.home / "runs" / "20260101-000000"
        home.mkdir(parents=True)
        journal = Journal(home / "journal.jsonl", Clock(100))
        journal.add("thought", "I will dig here.")
        journal.add("action", "act 3 4")
        (home / "state.json").write_text(json.dumps({"played": 3725, "spent": 1.5}))
        (home / "stats.csv").write_text(
            "played,x,y,health,fullness,energy,happiness,asleep,idle,paused,holding\n1,3,4,1.0,0.5,0.7,0.9,False,True,False,sand\n"
        )
        return home

    def remote(self, *words: str, **options) -> Remote:
        return Remote(["--runs", str(self.home / "runs"), *words], settle=0, **options)

    def fake_tmux(self, has_session: int) -> str:
        script = self.home / "tmux"
        script.write_text(f'#!/bin/sh\necho "$@" >> {self.home}/tmux.log\n[ "$1" = has-session ] && exit {has_session}\nexit 0\n')
        script.chmod(script.stat().st_mode | stat.S_IEXEC)
        return str(script)

    def test_without_a_run_there_is_nothing_to_do(self):
        self.assertIn("no run in", self.remote("status").run())
        self.assertIn("nothing sent", self.remote("say", "hello").run())
        self.assertEqual(self.remote("stop").run(), "no run is going")

    def test_status_say_and_stop_work_on_the_newest_run(self):
        home = self.run_folder()
        report = self.remote("status").run()
        self.assertIn("not running; carry on with: python3 -m aiplays --continue", report)
        self.assertIn("played 1:02:05, spent 1.50 USD", report)
        self.assertIn("blockhead: at 3,4, idle, holding sand", report)
        self.assertIn("I will dig here.", report)
        self.assertIn("act 3 4", report)
        self.assertIn("left for the AI's next turn: go home now", self.remote("say", "go", "home", "now").run())
        self.assertEqual(Inbox(home / "inbox.md").take(), ["go home now"])
        self.assertIn("nothing sent", self.remote("say").run())
        self.assertEqual(self.remote("stop").run(), "no run is going")
        (home / "harness.pid").write_text("not a number")
        self.assertIsNone(Run(home).pid())
        (home / "harness.pid").write_text(str(os.getpid()))
        self.assertEqual(Run(home).pid(), os.getpid())

    def test_the_dashboard_listens_on_the_tailscale_address(self):
        tailscale = self.home / "tailscale"
        tailscale.write_text("#!/bin/sh\necho 100.1.2.3\necho fd7a::1\n")
        tailscale.chmod(tailscale.stat().st_mode | stat.S_IEXEC)
        said = self.remote("dashboard", tmux=self.fake_tmux(0), tailscale=str(tailscale)).run()
        self.assertEqual(said, "the dashboard is on already: http://100.1.2.3:47810/")
        said = self.remote("dashboard", tmux=self.fake_tmux(1), tailscale=str(self.home / "missing")).run()
        self.assertIn("the dashboard ended at once", said)
        log = (self.home / "tmux.log").read_text()
        self.assertIn("new-session -d -s aiplays-dashboard", log)
        self.assertIn("-m aiplays.dashboard --runs", log)
        self.assertIn("--host 127.0.0.1 --port 47810", log)

    def test_start_uses_a_tmux_session_of_its_own(self):
        self.run_folder()
        said = self.remote("start", "--hours", "12", tmux=self.fake_tmux(0)).run()
        self.assertIn("a run is going already", said)
        said = self.remote("start", "--hours", "12", "--goal", "prompts/new-world.md", tmux=self.fake_tmux(1)).run()
        self.assertIn("the harness ended at once", said)
        log = (self.home / "tmux.log").read_text()
        self.assertIn("new-session -d -s aiplays", log)
        self.assertIn("-m aiplays --runs", log)
        self.assertIn("--hours 12 --goal prompts/new-world.md", log)
