#!/usr/bin/env python3
"""Watches the game while a run is going and starts it again when it stops answering or sits behind a popup.

Run it in a tmux session of its own. Every 15 s it asks the game for its state; after a minute without an answer,
and only while the harness is running, it restarts the game with tools/restart_game.py and leaves the playing AI a
message. With --popup-button it also looks at the newest time-lapse picture: a game that stays dimmed behind a popup
for two minutes is restarted too, at most once in half an hour. It prints what it does, one line each.
"""
import argparse
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
sys.path.insert(0, str(Path(__file__).resolve().parent))
from aiplays.control import ROOT, Run  # noqa: E402
from restart_game import Restart  # noqa: E402
from watch_popups import PopupWatch  # noqa: E402


class Watchdog:
    FROZE = "The game froze and was restarted. The world is as it was a moment before the freeze; look around and carry on."
    COVERED = "A popup covered the game and the game was restarted to clear it. The world is as it was a moment before; look around and carry on."

    def __init__(self, restart: Restart, runs: Path, every: float = 15.0, patience: int = 4, popups: PopupWatch | None = None):
        self.restart = restart
        self.runs = runs
        self.every = every
        self.patience = patience
        self.popups = popups
        self.dim_patience = 8
        self.popup_rest = 1800.0
        self.fresh = 60.0

    @staticmethod
    def _say(text: str) -> None:
        print(f"{time.strftime('%Y-%m-%d %H:%M:%S')} {text}", flush=True)

    def _answers(self) -> bool:
        status = [self.restart.runner, "agent", "--port", str(self.restart.port), "status"]
        try:
            return subprocess.run(status, capture_output=True, timeout=30).returncode == 0
        except (OSError, subprocess.TimeoutExpired):
            return False

    def _covered(self) -> bool | None:
        """Whether a fresh picture shows the game dimmed behind a popup; None without a fresh picture."""
        picture = self.popups.newest() if self.popups else None
        if not picture or time.time() - picture.stat().st_mtime > self.fresh:
            return None
        return self.popups.dimmed(picture)

    def _restart(self, run: Run, why: str, message: str) -> None:
        self._say(f"{why}: restarting it")
        said = self.restart.run()
        self._say(said)
        if "runs again" in said:
            run.say(message)

    def watch(self) -> None:
        self._say("watching the game")
        silent, dim, uncovered = 0, 0, float("-inf")
        while True:
            time.sleep(self.every)
            run = Run.latest(self.runs)
            if not run or not run.pid():
                silent = dim = 0
                continue
            silent = 0 if self._answers() else silent + 1
            if silent >= self.patience:
                self._restart(run, "the game has not answered for a minute", self.FROZE)
                silent = dim = 0
                continue
            covered = self._covered()
            if covered is not None:
                dim = dim + 1 if covered else 0
            if dim >= self.dim_patience and time.monotonic() - uncovered > self.popup_rest:
                self._restart(run, "the game has been dimmed behind a popup for two minutes", self.COVERED)
                uncovered, dim = time.monotonic(), 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("blockhead", help="the name of the run's blockhead, to make sure the right world opens")
    parser.add_argument("--port", type=int, default=47651)
    parser.add_argument("--config", type=Path, default=Path.home() / ".config/blockheads-pc/launcher.toml")
    parser.add_argument("--runner", default="/usr/bin/bhpc-run")
    parser.add_argument("--home", type=Path, default=Path.home() / ".cache/aiplays-game")
    parser.add_argument("--runs", type=Path, default=ROOT / "runs")
    parser.add_argument("--popup-button", help="also clear popups: the pause button in the time-lapse picture, left,top,width,height")
    options = parser.parse_args()
    restart = Restart(options.port, options.blockhead, options.config, options.runner, options.home)
    button = tuple(int(part) for part in options.popup_button.split(",")) if options.popup_button else None
    Watchdog(restart, options.runs, popups=PopupWatch(options.runs, button) if button else None).watch()
