#!/usr/bin/env python3
"""Prints a line when the game's screen stays dimmed, as it is behind a popup that waits for an answer.

Made for a Monitor of the operator's Claude Code session: each line wakes the operator, who looks at the picture and
presses the right button with tools/press.py. It reads the newest picture of the newest run's time-lapse (1920x1080)
and looks at the pause button in the top left corner, which is white on blue in play and grey behind a popup.
Needs ffmpeg. The place of the button is that of a game shown in the launcher's window, not full screen.
"""
import argparse
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from aiplays.control import ROOT, Run  # noqa: E402


class PopupWatch:
    def __init__(self, runs: Path, button: tuple[int, int, int, int], bright: int = 200):
        self.runs = runs
        self.button = button
        self.bright = bright

    def newest(self) -> Path | None:
        run = Run.latest(self.runs)
        frames = sorted((run.home / "timelapse" / "frames").glob("[0-9]*.jpg")) if run else []
        return frames[-1] if frames else None

    def dimmed(self, picture: Path) -> bool | None:
        left, top, width, height = self.button
        ffmpeg = ["ffmpeg", "-loglevel", "error", "-i", str(picture), "-vf", f"crop={width}:{height}:{left}:{top},format=gray"]
        try:
            grey = subprocess.run(ffmpeg + ["-frames:v", "1", "-f", "rawvideo", "-"], capture_output=True, timeout=20).stdout
        except (OSError, subprocess.TimeoutExpired):
            return None
        return max(grey) < self.bright if grey else None

    def watch(self, seconds: float, every: float = 3.0, needed: int = 3, again: float = 120.0) -> None:
        end = time.monotonic() + seconds
        streak, told = 0, 0.0
        while time.monotonic() < end:
            picture = self.newest()
            dimmed = self.dimmed(picture) if picture else False
            if dimmed is not None:
                streak = streak + 1 if dimmed else 0
            if streak >= needed and time.monotonic() - told > again:
                print(f"the game's screen is dimmed, a popup may be waiting: {picture}", flush=True)
                told = time.monotonic()
            if streak == 0:
                told = 0.0
            time.sleep(every)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--runs", type=Path, default=ROOT / "runs")
    parser.add_argument("--seconds", type=float, default=1780.0, help="how long to watch")
    parser.add_argument("--button", default="6,82,38,36", help="the pause button in the picture: left,top,width,height")
    options = parser.parse_args()
    PopupWatch(options.runs, tuple(int(part) for part in options.button.split(","))).watch(options.seconds)
