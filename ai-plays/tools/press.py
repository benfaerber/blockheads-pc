#!/usr/bin/env python3
"""Presses a point of the game as a mouse click would, also while the screen is locked.

The point is given as it is seen in a 1920x1080 time-lapse picture. Works for a game shown in the launcher's window:
the press goes down the pipe on which the launcher sends the game its input (`move`, `button` lines).
"""
import argparse
import struct
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from aiplays.timelapse import GameWindow  # noqa: E402


class Press:
    def __init__(self, port: int, picture: tuple[int, int] = (1920, 1080)):
        self.window = GameWindow(port)
        self.picture = picture

    def _stage(self, pid: int) -> tuple[int, int]:
        """The size of the game's picture inside the launcher's window, from the head of the file it draws into."""
        words = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
        frames = words[words.index(b"--embed") + 1].decode()
        with open(frames, "rb") as head:
            return struct.unpack_from("<II", head.read(32), 24)

    def _window(self) -> tuple[int, int]:
        said = subprocess.run(
            ["xdotool", "getwindowgeometry", "--shell", self.window.find() or ""],
            capture_output=True, text=True, env=self.window.environment(),
        ).stdout
        sizes = dict(line.split("=", 1) for line in said.splitlines() if "=" in line)
        return int(sizes["WIDTH"]), int(sizes["HEIGHT"])

    def point(self, x: float, y: float, pid: int) -> tuple[float, float]:
        wide, high = self._window()
        stage_wide, stage_high = self._stage(pid)
        scale = min(self.picture[0] / wide, self.picture[1] / high)
        in_window_x = (x - (self.picture[0] - wide * scale) / 2) / scale
        in_window_y = (y - (self.picture[1] - high * scale) / 2) / scale
        return in_window_x - (wide - stage_wide) / 2, in_window_y - (high - stage_high)

    def press(self, x: float, y: float) -> str:
        pid = self.window._game()
        if not pid:
            return "no game is listening on that port"
        at_x, at_y = self.point(x, y, pid)
        pipe = f"/proc/{pid}/fd/0"
        for line in (f"move {at_x:.0f} {at_y:.0f}", f"button 0 1 {at_x:.0f} {at_y:.0f} 0", f"button 0 0 {at_x:.0f} {at_y:.0f} 0"):
            with open(pipe, "w") as out:
                out.write(line + "\n")
            time.sleep(0.2)
        return f"pressed {at_x:.0f},{at_y:.0f} of the game's picture"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("x", type=float)
    parser.add_argument("y", type=float)
    parser.add_argument("--port", type=int, default=47651)
    parser.add_argument("--dry", action="store_true", help="only say where the press would go")
    options = parser.parse_args()
    press = Press(options.port)
    if options.dry:
        print(press.point(options.x, options.y, press.window._game()))
    else:
        print(press.press(options.x, options.y))
