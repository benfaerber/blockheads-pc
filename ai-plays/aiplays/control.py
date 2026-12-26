"""`python3 -m aiplays.control`: start, watch, talk to and stop a run from another terminal or session."""
import argparse
import csv
import json
import os
import shlex
import signal
import subprocess
import sys
import time
from pathlib import Path

from .clock import Clock
from .inbox import Inbox
from .timelapse import Reel

ROOT = Path(__file__).resolve().parent.parent


class Run:
    """One run folder, seen from outside the harness."""

    def __init__(self, home: Path):
        self.home = home

    @classmethod
    def latest(cls, runs: Path) -> "Run | None":
        journals = list(runs.glob("*/journal.jsonl"))
        return cls(max(journals, key=lambda journal: journal.stat().st_mtime).parent) if journals else None

    def pid(self) -> int | None:
        try:
            pid = int((self.home / "harness.pid").read_text())
            os.kill(pid, 0)
        except (OSError, ValueError):
            return None
        return pid

    def _entries(self, kind: str, count: int) -> list[str]:
        lines = (self.home / "journal.jsonl").read_text().splitlines()
        entries = [json.loads(line) for line in lines if line.strip()]
        return [f"{Clock.text(entry['played'])} {entry['text']}" for entry in entries if entry["kind"] == kind][-count:]

    def _blockhead(self) -> str:
        stats = self.home / "stats.csv"
        rows = list(csv.DictReader(stats.read_text().splitlines())) if stats.exists() else []
        if not rows:
            return "no word from the game yet"
        last = rows[-1]
        doing = "asleep" if last["asleep"] == "True" else "idle" if last["idle"] == "True" else "busy"
        return (
            f"at {last['x']},{last['y']}, {doing}, holding {last['holding']}; health {last['health']}, "
            f"fullness {last['fullness']}, energy {last['energy']}, happiness {last['happiness']}"
        )

    def report(self) -> str:
        state_file = self.home / "state.json"
        state = json.loads(state_file.read_text()) if state_file.exists() else {}
        pid = self.pid()
        running = f"running (pid {pid})" if pid else f"not running; carry on with: python3 -m aiplays --continue {self.home}"
        lines = [
            f"run folder: {self.home}",
            running,
            f"played {Clock.text(state.get('played', 0))}, spent {state.get('spent', 0):.2f} USD as Claude Code reports it",
            f"blockhead: {self._blockhead()}",
            "last thoughts:",
            *[f"- {thought}" for thought in self._entries("thought", 5)],
            "last actions:",
            *[f"- {action}" for action in self._entries("action", 3)],
        ]
        return "\n".join(lines)

    def say(self, text: str) -> None:
        Inbox(self.home / "inbox.md").leave(text)

    def film(self) -> Path | None:
        return Reel(self.home / "timelapse").join(self.home / "timelapse.mp4")

    def stop(self) -> bool:
        pid = self.pid()
        if pid:
            os.kill(pid, signal.SIGINT)
        return pid is not None


class Remote:
    """The command line: start a run in a tmux session of its own, then ask about it, talk to the AI or stop it."""

    SESSION = "aiplays"
    DASHBOARD = "aiplays-dashboard"
    DASHBOARD_PORT = 47810

    def __init__(self, argv: list[str] | None = None, tmux: str = "tmux", settle: float = 3.0, tailscale: str = "tailscale"):
        parser = argparse.ArgumentParser(prog="python3 -m aiplays.control", description="Remote control of a run.")
        parser.add_argument("--runs", type=Path, default=ROOT / "runs", help="where runs are kept")
        parser.add_argument("verb", choices=["start", "status", "say", "film", "dashboard", "stop"])
        parser.add_argument("rest", nargs=argparse.REMAINDER, help="start: options of python3 -m aiplays; say: the message")
        self.options = parser.parse_args(argv)
        self.tmux = tmux
        self.settle = settle
        self.tailscale = tailscale

    def _session_exists(self, name: str = SESSION) -> bool:
        return subprocess.run([self.tmux, "has-session", "-t", name], capture_output=True).returncode == 0

    def _tailnet_address(self) -> str:
        try:
            found = subprocess.run([self.tailscale, "ip", "-4"], capture_output=True, text=True, timeout=10).stdout.split()
        except (OSError, subprocess.TimeoutExpired):
            found = []
        return found[0] if found else "127.0.0.1"

    def _dashboard(self) -> str:
        host = self._tailnet_address()
        address = f"http://{host}:{self.DASHBOARD_PORT}/"
        if self._session_exists(self.DASHBOARD):
            return f"the dashboard is on already: {address}"
        page = [sys.executable, "-m", "aiplays.dashboard", "--runs", str(self.options.runs)]
        page += ["--host", host, "--port", str(self.DASHBOARD_PORT)]
        subprocess.run([self.tmux, "new-session", "-d", "-s", self.DASHBOARD, "-c", str(ROOT), shlex.join(page)], check=True)
        time.sleep(self.settle)
        if not self._session_exists(self.DASHBOARD):
            return f"the dashboard ended at once; run it by hand to see why:\n  cd {ROOT} && {shlex.join(page)}"
        reach = "devices in your Tailscale network" if host != "127.0.0.1" else "this computer only: Tailscale gave no address"
        return f"the dashboard is on: {address} (for {reach}; switch it off with: tmux kill-session -t {self.DASHBOARD})"

    def _start(self) -> str:
        if self._session_exists():
            return f"a run is going already (tmux session {self.SESSION}); stop it first"
        harness = [sys.executable, "-m", "aiplays", "--runs", str(self.options.runs), *self.options.rest]
        kept = [f"{key}={os.environ[key]}" for key in ("PATH", "DISPLAY", "XAUTHORITY") if key in os.environ]
        command = shlex.join(["env", *kept, *harness])
        subprocess.run([self.tmux, "new-session", "-d", "-s", self.SESSION, "-c", str(ROOT), command], check=True)
        time.sleep(self.settle)
        if not self._session_exists():
            return f"the harness ended at once; run it by hand to see why:\n  cd {ROOT} && {shlex.join(harness)}"
        return f"started in tmux session {self.SESSION} (watch with: tmux attach -t {self.SESSION})\n{self._status()}"

    def _status(self) -> str:
        run = Run.latest(self.options.runs)
        return run.report() if run else f"no run in {self.options.runs} yet"

    def _say(self) -> str:
        run = Run.latest(self.options.runs)
        text = " ".join(self.options.rest).strip()
        if not run or not text:
            return "nothing sent: there is no run, or no message was given"
        run.say(text)
        return f"left for the AI's next turn: {text}"

    def _film(self) -> str:
        run = Run.latest(self.options.runs)
        film = run.film() if run else None
        return f"the time-lapse so far: {film}" if film else "there is no time-lapse yet (the first clip takes ten minutes of play)"

    def _stop(self) -> str:
        run = Run.latest(self.options.runs)
        if not run or not run.stop():
            return "no run is going"
        return f"asked the harness to stop; carry on later with: python3 -m aiplays --continue {run.home}"

    def run(self) -> str:
        return {"start": self._start, "status": self._status, "say": self._say, "film": self._film, "stop": self._stop, "dashboard": self._dashboard}[self.options.verb]()


if __name__ == "__main__":
    print(Remote().run())
