#!/usr/bin/env python3
"""Watches a run for a playing AI that stands still and prints one line for each thing it finds.

Run it in a tmux session of its own. Every 30 s it reads the game's state and the end of the run's journal. It
reports a notice of the game that stays for three minutes (out of fuel, refuses to work), a journal with nothing new
for ten minutes, the same refusal in most of the last answers, and low health: each at most once in twenty minutes.
A notice it knows the way out of is also told to the playing AI.
"""
import argparse
import json
import re
import subprocess
import sys
import time
from collections import Counter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from aiplays.control import ROOT, Run  # noqa: E402


class Stalls:
    """What is wrong with a run right now, judged from the game's state and the journal's last lines."""

    ADVICE = {
        "OUT OF FUEL": (
            "The game says the blockhead is out of fuel: a furnace, kiln or campfire has burnt all it had and its "
            "craft stands still. Call recipes on that bench to see fuel (left, and what it burns, each with a "
            "number), stand next to it and call the fuel tool with the tile, that number and a count."
        ),
    }
    REFUSAL = re.compile(r"refused|error|cannot|nothing|not |full|no ", re.IGNORECASE)

    def __init__(self, notice_patience: float = 180.0, quiet_patience: float = 600.0, answers: int = 16, refused: int = 10):
        self.notice_patience = notice_patience
        self.quiet_patience = quiet_patience
        self.answers = answers
        self.refused = refused
        self.notice = ""
        self.since = 0.0

    def lasting_notice(self, status: dict, now: float) -> str | None:
        notice = status.get("notice") or ""
        if notice.startswith("TIP"):
            notice = ""
        if notice != self.notice:
            self.notice, self.since = notice, now
        return notice if notice and now - self.since >= self.notice_patience else None

    def advice(self, notice: str) -> str | None:
        return next((text for key, text in self.ADVICE.items() if key in notice), None)

    def quiet(self, journal_changed: float, now: float) -> bool:
        return now - journal_changed >= self.quiet_patience

    def repeated_refusal(self, entries: list[dict]) -> str | None:
        texts = [entry.get("text", "") for entry in entries if entry.get("kind") == "result"][-self.answers :]
        refusals = [text for text in texts if not text.lstrip().startswith("{") and self.REFUSAL.search(text[:200])]
        if len(refusals) < self.refused:
            return None
        shape, count = Counter(re.sub(r"-?\d+", "N", text[:90]) for text in refusals).most_common(1)[0]
        return f"{count} of the last {len(texts)} answers: {shape}".replace("\n", " ")

    @staticmethod
    def weak(status: dict) -> bool:
        return isinstance(status.get("health"), (int, float)) and status["health"] < 0.3


class StallWatch:
    def __init__(self, runner: str, port: int, runs: Path, every: float = 30.0, rest: float = 1200.0):
        self.runner = runner
        self.port = port
        self.runs = runs
        self.every = every
        self.rest = rest
        self.stalls = Stalls()
        self.told: dict[str, float] = {}

    def _status(self) -> dict:
        try:
            done = subprocess.run([self.runner, "agent", "--port", str(self.port), "status"], capture_output=True, timeout=30)
            return json.loads(done.stdout) if done.returncode == 0 else {}
        except (OSError, subprocess.TimeoutExpired, ValueError):
            return {}

    @staticmethod
    def _tail(journal: Path, size: int = 200_000) -> list[dict]:
        with journal.open("rb") as file:
            file.seek(max(0, journal.stat().st_size - size))
            lines = file.read().decode("utf-8", "replace").splitlines()[1:]
        entries = []
        for line in lines:
            try:
                entries.append(json.loads(line))
            except ValueError:
                continue
        return entries

    def _report(self, kind: str, text: str) -> bool:
        now = time.monotonic()
        if now - self.told.get(kind, float("-inf")) < self.rest:
            return False
        self.told[kind] = now
        print(f"{time.strftime('%Y-%m-%d %H:%M:%S')} {kind}: {text}", flush=True)
        return True

    def look(self, run: Run) -> None:
        now = time.time()
        status = self._status()
        journal = run.home / "journal.jsonl"
        notice = self.stalls.lasting_notice(status, now)
        if notice and self._report("notice", f"the game has said this for minutes: {notice}"):
            advice = self.stalls.advice(notice)
            if advice:
                run.say(advice)
                self._report("told", "the playing AI was told the way out")
        if self.stalls.quiet(journal.stat().st_mtime, now):
            self._report("quiet", "the journal has had nothing new for ten minutes")
        refusal = self.stalls.repeated_refusal(self._tail(journal))
        if refusal:
            self._report("refused", refusal)
        if self.stalls.weak(status):
            self._report("health", f"health is {status['health']}")

    def watch(self) -> None:
        print(f"{time.strftime('%Y-%m-%d %H:%M:%S')} watching for stalls", flush=True)
        while True:
            time.sleep(self.every)
            run = Run.latest(self.runs)
            if run and run.pid():
                self.look(run)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--port", type=int, default=47651)
    parser.add_argument("--runner", default="/usr/bin/bhpc-run")
    parser.add_argument("--runs", type=Path, default=ROOT / "runs")
    options = parser.parse_args()
    StallWatch(options.runner, options.port, options.runs).watch()
