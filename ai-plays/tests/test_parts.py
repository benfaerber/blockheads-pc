import io
import json
import tempfile
import unittest
import urllib.request
from pathlib import Path

from aiplays.caretaker import Caretaker
from aiplays.clock import Clock
from aiplays.game import Game, GameError, Vitals
from aiplays.journal import Journal
from aiplays.notebook import Notebook, NotebookServer
from aiplays.overlay import Overlay

STATUS = {
    "name": "JACK", "x": 3, "y": 4, "health": 1.0, "fullness": 0.5, "energy": 0.7, "happiness": 0.9,
    "asleep": False, "idle": True, "game_paused": False, "holding": "sand",
}


class Ticker:
    def __init__(self):
        self.at = 100.0

    def __call__(self) -> float:
        return self.at


class FakeGame(Game):
    def __init__(self):
        super().__init__("bhpc-run", 1)
        self.status = dict(STATUS)
        self.down = False
        self.asked: list[str] = []

    def ask(self, *words: str) -> str:
        if self.down:
            raise GameError("no game")
        self.asked.append(words[0])
        if words[0] == "inventory":
            return json.dumps({"slots": [{"slot": 0, "item": "sand", "count": 4}, {"slot": 1, "item": "sand", "count": 2}]})
        return json.dumps(self.status)


class Scratch(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name)


class ClockTest(unittest.TestCase):
    def test_counts_from_what_was_played_before(self):
        ticker = Ticker()
        clock = Clock(3600, played=600, now=ticker)
        ticker.at += 61
        self.assertEqual(clock.played(), 661)
        self.assertEqual(Clock.text(clock.played()), "0:11:01")
        self.assertFalse(clock.over())
        ticker.at += 3000
        self.assertEqual(clock.left(), 0)
        self.assertTrue(clock.over())


class GameTest(unittest.TestCase):
    def test_reads_vitals_and_adds_up_the_inventory(self):
        game = FakeGame()
        vitals = game.vitals()
        self.assertEqual((vitals.name, vitals.x, vitals.paused), ("JACK", 3, False))
        self.assertIn("JACK is at 3,4, idle, holding sand", vitals.sentence())
        self.assertEqual(game.inventory(), {"sand": 6})

    def test_a_missing_runner_is_a_game_error(self):
        with self.assertRaises(GameError):
            Game("/nonexistent/bhpc-run", 1).vitals()


class JournalTest(Scratch):
    def test_keeps_entries_counts_and_reads_an_old_file_back(self):
        clock = Clock(10)
        journal = Journal(self.home / "j.jsonl", clock)
        journal.add("thought", "hello")
        journal.add("action", "go 1 2", tool="go")
        self.assertEqual([e["text"] for e in journal.tail(5, ("action",))], ["go 1 2"])
        again = Journal(self.home / "j.jsonl", clock)
        self.assertEqual(again.counts(), {"thought": 1, "action": 1})
        self.assertEqual(again.tail(1)[0]["data"], {"tool": "go"})


class NotebookTest(Scratch):
    def test_the_server_reads_and_writes_the_notebook(self):
        server = NotebookServer(Notebook(self.home / "n.md"))
        requests = [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}},
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
            {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "read_notes"}},
            {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "write_notes", "arguments": {"text": "home 5,6"}}},
            {"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "read_notes"}},
            {"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "burn"}},
            {"jsonrpc": "2.0", "id": 7, "method": "resources/list"},
        ]
        out = io.StringIO()
        server.serve([json.dumps(r) for r in requests] + ["nonsense"], out)
        replies = {reply["id"]: reply for reply in map(json.loads, out.getvalue().splitlines())}
        self.assertEqual(sorted(replies), [1, 2, 3, 4, 5, 6, 7])
        self.assertEqual(replies[1]["result"]["protocolVersion"], "2025-06-18")
        self.assertEqual([tool["name"] for tool in replies[2]["result"]["tools"]], ["read_notes", "write_notes"])
        self.assertIn("empty", replies[3]["result"]["content"][0]["text"])
        self.assertEqual(replies[5]["result"]["content"][0]["text"], "home 5,6")
        self.assertTrue(replies[6]["result"]["isError"])
        self.assertEqual(replies[7]["error"]["code"], -32601)

    def test_a_long_notebook_is_cut(self):
        notebook = Notebook(self.home / "n.md")
        self.assertIn("dropped", notebook.write("x" * (Notebook.LIMIT + 5)))
        self.assertEqual(len(notebook.read()), Notebook.LIMIT)


class CaretakerTest(Scratch):
    def setUp(self):
        super().setUp()
        self.game = FakeGame()
        self.clock = Clock(100)
        self.journal = Journal(self.home / "j.jsonl", self.clock)
        self.caretaker = Caretaker(self.game, self.journal, self.clock, self.home)

    def test_resumes_a_paused_game_and_keeps_the_numbers(self):
        self.caretaker.tick()
        self.assertEqual(self.game.asked, ["status", "follow"])
        self.game.status["game_paused"] = True
        self.caretaker.tick()
        self.assertEqual(self.game.asked[-2:], ["status", "resume"])
        self.assertEqual(self.caretaker.take_events(), ["the game was in its pause menu and was resumed"])
        self.game.status.update(game_paused=False, asleep=True)
        self.caretaker.tick()
        self.game.status["asleep"] = False
        self.caretaker.tick()
        self.assertEqual(self.game.asked[-2:], ["status", "close"])
        self.assertEqual(self.caretaker.take_events(), [])
        rows = (self.home / "stats.csv").read_text().splitlines()
        self.assertEqual(rows[0].split(",")[:3], ["played", "x", "y"])
        self.assertEqual(len(rows), 5)
        self.assertIn("played", json.loads((self.home / "state.json").read_text()))

    def test_tells_once_about_hunger_and_about_a_lost_game(self):
        self.game.status["fullness"] = 0.1
        self.caretaker.tick()
        self.caretaker.tick()
        self.assertEqual(self.caretaker.take_events(), ["JACK is starving (fullness 0.10)"])
        self.game.down = True
        self.caretaker.tick()
        self.caretaker.tick()
        self.assertIsNone(self.caretaker.latest)
        self.game.down = False
        self.caretaker.tick()
        self.assertEqual(self.caretaker.take_events(), ["the game cannot be reached: no game", "the game answers again"])

    def test_runs_as_a_thread_until_finished(self):
        self.caretaker.interval = 0.01
        self.caretaker.start()
        self.caretaker.finish()
        self.assertIsNotNone(self.caretaker.latest)


class OverlayTest(unittest.TestCase):
    def test_serves_the_page_and_the_feed(self):
        overlay = Overlay(0, lambda: {"state": "playing"})
        overlay.start()
        self.addCleanup(overlay.finish)
        with urllib.request.urlopen(overlay.address + "feed.json") as reply:
            self.assertEqual(json.load(reply), {"state": "playing"})
        with urllib.request.urlopen(overlay.address) as reply:
            self.assertIn(b"Can AI play Blockheads?", reply.read())


if __name__ == "__main__":
    unittest.main()
