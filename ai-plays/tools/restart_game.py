#!/usr/bin/env python3
"""Stops the game and starts it again in a window of its own, straight into the world the run is played in.

For a game that froze while nobody is at the computer (the launcher cannot be clicked on a locked screen). The game
runs in the tmux session `aiplays-game` with the launcher's settings; its messages go to the log this prints.

The game's menu can only be clicked by a script given at the start, and the desktop decides how big the window is.
So the game is started twice: once to see the window's size and that the green PLAY button is where it should be,
then again with the click. Before the click falls, both are checked again, and a game whose menu looks different is
stopped: next to PLAY there are buttons that must never be hit. The world the menu offers first is the one played
last; the blockhead's name is checked before this reports success, and a game that opened another world is stopped.
"""
import argparse
import json
import os
import re
import signal
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from aiplays.timelapse import Camera, GameWindow  # noqa: E402


class Restart:
    SESSION = "aiplays-game"

    def __init__(self, port: int, blockhead: str, config: Path, runner: str, home: Path):
        self.port = port
        self.blockhead = blockhead.upper()
        self.config = config
        self.runner = runner
        self.home = home
        self.window = GameWindow(port)

    def _screen(self) -> dict[str, str]:
        """The screen the game was on: its own, or the launcher's when the game is gone already."""
        found = {key: value for key, value in self.window.environment().items() if key in ("DISPLAY", "XAUTHORITY")}
        if "DISPLAY" in found:
            return found
        launcher = subprocess.run(["pgrep", "-x", "blockheads-pc"], capture_output=True, text=True).stdout.split()
        for pid in launcher:
            pairs = Path(f"/proc/{pid}/environ").read_bytes().split(b"\0")
            for pair in pairs:
                key, _, value = pair.decode(errors="replace").partition("=")
                if key in ("DISPLAY", "XAUTHORITY"):
                    found[key] = value
        return found

    def stop(self) -> None:
        subprocess.run(["tmux", "kill-session", "-t", self.SESSION], capture_output=True)
        pid = self.window._game()
        if not pid:
            return
        os.kill(pid, signal.SIGTERM)
        for _ in range(20):
            time.sleep(0.5)
            if not Path(f"/proc/{pid}").exists():
                return
        os.kill(pid, signal.SIGKILL)
        time.sleep(1.0)

    CLICK_AFTER = 26.0
    LOOK_AFTER = 14.0

    def _size(self) -> tuple[int, int] | None:
        window = self.window.find()
        if not window:
            return None
        said = subprocess.run(
            ["xdotool", "getwindowgeometry", "--shell", window], capture_output=True, text=True, env=self.window.environment()
        ).stdout
        sizes = dict(line.split("=", 1) for line in said.splitlines() if "=" in line)
        try:
            return int(sizes["WIDTH"]), int(sizes["HEIGHT"])
        except (KeyError, ValueError):
            return None

    @staticmethod
    def _play_button(size: tuple[int, int]) -> tuple[int, int]:
        return size[0] // 2, round(size[1] * 688 / 768)

    def _play_is_there(self, size: tuple[int, int]) -> bool:
        """Whether the picture is green left of the word PLAY, where the click will fall."""
        camera = Camera(self.window)
        picture = self.home / "menu.jpg"
        if not camera.shot(picture, "menu"):
            return False
        scale = min(camera.width / size[0], camera.height / size[1])
        x, y = self._play_button(size)
        left = round((x - 0.05 * size[0]) * scale + (camera.width - size[0] * scale) / 2) - 4
        top = round(y * scale + (camera.height - size[1] * scale) / 2) - 4
        ffmpeg = ["ffmpeg", "-loglevel", "error", "-i", str(picture), "-vf", f"crop=8:8:{left}:{top}"]
        dots = subprocess.run(ffmpeg + ["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], capture_output=True).stdout
        if len(dots) != 192:
            return False
        red, green, blue = (sum(dots[channel::3]) / 64 for channel in range(3))
        return green > 80 and green > 1.5 * red and green > 1.5 * blue

    def _menu(self, wait: float) -> tuple[int, int] | None:
        """The window's size once the menu with its PLAY button shows, or nothing when it does not."""
        time.sleep(wait)
        size = self._size()
        return size if size and self._play_is_there(size) else None

    def start(self, screen: dict[str, str], click: tuple[int, int] | None = None) -> Path:
        self.home.mkdir(parents=True, exist_ok=True)
        script = self.home / "play.script"
        after = round(self.CLICK_AFTER * 1000)
        script.write_text(f"{after} click {click[0]} {click[1]}\n+9000 clicktext OK\n" if click else "\n")
        log = self.home / f"game-{time.strftime('%Y%m%d-%H%M%S')}.log"
        kept = " ".join(f"{key}={value}" for key, value in screen.items())
        game = f"{self.runner} --config {self.config} --title 'Blockheads PC - AI run' --lang en --script {script}"
        command = f"env {kept} SDL_VIDEODRIVER=x11 {game} > {log} 2>&1"
        subprocess.run(["tmux", "new-session", "-d", "-s", self.SESSION, command], check=True)
        return log

    def _blockheads(self) -> list[str]:
        asked = subprocess.run([self.runner, "agent", "--port", str(self.port), "blockheads"], capture_output=True, text=True)
        try:
            return [str(blockhead["name"]).upper() for blockhead in json.loads(asked.stdout)["blockheads"]]
        except (ValueError, KeyError):
            return []

    def run(self) -> str:
        screen = self._screen()
        if "DISPLAY" not in screen:
            return "no screen found to start the game on"
        self.stop()
        self.start(screen)
        size = self._menu(self.LOOK_AFTER)
        self.stop()
        if not size:
            return f"stopped the game: its menu did not show the PLAY button where it was expected (picture: {self.home / 'menu.jpg'})"
        log = self.start(screen, self._play_button(size))
        if self._menu(self.LOOK_AFTER) != size:
            self.stop()
            return f"stopped the game before the click: the menu or the window changed (picture: {self.home / 'menu.jpg'})"
        names: list[str] = []
        for _ in range(60):
            time.sleep(2.0)
            names = self._blockheads()
            if names:
                break
        if self.blockhead not in names:
            self.stop()
            return f"stopped the game again: expected {self.blockhead} in the world, found {names or 'no world'} (log: {log})"
        return f"the game runs again with {self.blockhead} (log: {log})"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("blockhead", help="the name of the run's blockhead, to make sure the right world opened")
    parser.add_argument("--port", type=int, default=47651)
    parser.add_argument("--config", type=Path, default=Path.home() / ".config/blockheads-pc/launcher.toml")
    parser.add_argument("--runner", default="/usr/bin/bhpc-run")
    parser.add_argument("--home", type=Path, default=Path.home() / ".cache/aiplays-game")
    options = parser.parse_args()
    print(Restart(options.port, options.blockhead, options.config, options.runner, options.home).run())
