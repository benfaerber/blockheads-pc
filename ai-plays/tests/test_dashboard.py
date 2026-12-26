import json
import threading
import urllib.error
import urllib.request

from aiplays.clock import Clock
from aiplays.dashboard import Dashboard
from aiplays.journal import Journal
from aiplays.overlay import Overlay

from .test_parts import Scratch


class DashboardTest(Scratch):
    def dashboard(self, overlay: str = "http://127.0.0.1:9/") -> Dashboard:
        dashboard = Dashboard(self.home / "runs", "127.0.0.1", 0, overlay)
        threading.Thread(target=dashboard.serve, daemon=True).start()
        self.addCleanup(dashboard.finish)
        return dashboard

    def get(self, dashboard: Dashboard, path: str) -> bytes:
        with urllib.request.urlopen(dashboard.address + path, timeout=5) as reply:
            return reply.read()

    def run_folder(self):
        home = self.home / "runs" / "20260101-000000"
        (home / "timelapse" / "frames").mkdir(parents=True)
        Journal(home / "journal.jsonl", Clock(100)).add("thought", "I will dig here.")
        (home / "state.json").write_text(json.dumps({"played": 75}))
        return home

    def test_without_a_run_the_page_still_answers(self):
        dashboard = self.dashboard()
        self.assertIn(b"Can AI play Blockheads?", self.get(dashboard, ""))
        feed = json.loads(self.get(dashboard, "feed.json"))
        self.assertEqual((feed["state"], feed["played"], feed["entries"]), ("no run is going", 0.0, []))
        with self.assertRaises(urllib.error.HTTPError):
            self.get(dashboard, "picture.jpg")

    def test_a_stopped_run_shows_its_time_and_its_last_picture(self):
        home = self.run_folder()
        frames = home / "timelapse" / "frames"
        (frames / "000000.jpg").write_bytes(b"first")
        (frames / "000001.jpg").write_bytes(b"second")
        dashboard = self.dashboard()
        feed = json.loads(self.get(dashboard, "feed.json"))
        self.assertEqual(feed["played"], 75)
        self.assertEqual([entry["text"] for entry in feed["entries"]], ["I will dig here."])
        self.assertEqual(self.get(dashboard, "picture.jpg?123"), b"second")
        for frame in frames.glob("*.jpg"):
            frame.unlink()
        self.assertEqual(self.get(dashboard, "picture.jpg"), b"second")

    def test_a_run_that_is_going_is_passed_on(self):
        home = self.run_folder()
        journal = Journal(home / "journal.jsonl", Clock(100))
        for number in range(30):
            journal.add("thought", f"thought {number}")
            journal.add("result", "a long answer of the game")
        with (home / "journal.jsonl").open("a") as out:
            out.write("not json\n")
        entries = [{"kind": "action", "text": "go 1 2"}, {"kind": "thought", "text": "old"}, {"kind": "action", "text": "act 3 4"}]
        overlay = Overlay(0, lambda: {"state": "playing", "played": 5, "entries": entries})
        overlay.start()
        self.addCleanup(overlay.finish)
        dashboard = self.dashboard(overlay.address)
        feed = json.loads(self.get(dashboard, "feed.json"))
        self.assertEqual((feed["state"], feed["played"]), ("playing", 5))
        texts = [entry["text"] for entry in feed["entries"]]
        self.assertEqual(texts, [f"thought {number}" for number in range(15, 30)] + ["act 3 4"])
        journal.add("thought", "one more")
        later = json.loads(self.get(dashboard, "feed.json"))
        self.assertEqual(later["entries"][-2]["text"], "one more")

    def test_earlier_thoughts_can_be_fetched_back_to_the_start(self):
        home = self.run_folder()
        journal = Journal(home / "journal.jsonl", Clock(100))
        for number in range(30):
            journal.add("thought", f"thought {number}")
            journal.add("action", "go 1 2")
        journal.add("event", "the game was restarted")
        with (home / "journal.jsonl").open("a") as out:
            out.write('{"kind": "thought", "text": "half a li')
        dashboard = self.dashboard()
        newest = json.loads(self.get(dashboard, "thoughts.json?count=3"))["entries"]
        self.assertEqual([entry["text"] for entry in newest], ["thought 28", "thought 29", "the game was restarted"])
        page = json.loads(self.get(dashboard, f"thoughts.json?count=5&before={newest[0]['n']}"))["entries"]
        self.assertEqual([entry["text"] for entry in page], [f"thought {number}" for number in range(23, 28)])
        first = json.loads(self.get(dashboard, "thoughts.json?before=0"))["entries"]
        self.assertEqual(first, [])
        odd = json.loads(self.get(dashboard, "thoughts.json?before=soon&count=many"))["entries"]
        self.assertEqual(len(odd), 32)
        past = json.loads(self.get(dashboard, "thoughts.json?before=999&count=1"))["entries"]
        self.assertEqual(past[0]["text"], "the game was restarted")

    def test_earlier_thoughts_without_a_run_are_none(self):
        dashboard = self.dashboard()
        self.assertEqual(json.loads(self.get(dashboard, "thoughts.json")), {"entries": []})
        dashboard._said.latest(self.home / "missing.jsonl", 5)
        self.assertEqual(dashboard._said.before(self.home / "missing.jsonl", 1, 5), [])
