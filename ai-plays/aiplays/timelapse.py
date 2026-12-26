"""A sped-up film of a run: a picture of the game window every few seconds, sealed into clips, joined at the end."""
import os
import re
import subprocess
import threading
from pathlib import Path

from .clock import Clock
from .journal import Journal


class GameWindow:
    """The window the game is shown in: its own, or the launcher's when the game runs inside the launcher."""

    def __init__(self, port: int):
        self.port = port

    def _said(self, *command: str) -> str:
        try:
            done = subprocess.run(command, capture_output=True, text=True, timeout=10, env=self.environment())
        except (OSError, subprocess.TimeoutExpired):
            return ""
        return done.stdout

    def _game(self) -> int | None:
        try:
            listening = subprocess.run(
                ["ss", "-Hltnp", f"sport = :{self.port}"], capture_output=True, text=True, timeout=10
            ).stdout
        except (OSError, subprocess.TimeoutExpired):
            return None
        found = re.search(r"pid=(\d+)", listening)
        return int(found.group(1)) if found else None

    @staticmethod
    def _parent(pid: int) -> int:
        try:
            return int(Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[1])
        except (OSError, ValueError, IndexError):
            return 0

    def environment(self) -> dict[str, str]:
        """The game knows which screen it is on, also when this program was started from somewhere without one."""
        environment = dict(os.environ)
        try:
            pairs = Path(f"/proc/{self._game()}/environ").read_bytes().split(b"\0")
        except OSError:
            return environment
        for pair in pairs:
            key, _, value = pair.decode(errors="replace").partition("=")
            if key in ("DISPLAY", "XAUTHORITY"):
                environment[key] = value
        return environment

    def _area(self, window: str) -> int:
        lines = self._said("xdotool", "getwindowgeometry", "--shell", window).splitlines()
        sizes = dict(line.split("=", 1) for line in lines if "=" in line)
        try:
            return int(sizes.get("WIDTH", 0)) * int(sizes.get("HEIGHT", 0))
        except ValueError:
            return 0

    def find(self) -> str | None:
        pid = self._game() or 0
        for _ in range(3):
            if pid <= 1:
                break
            windows = self._said("xdotool", "search", "--onlyvisible", "--pid", str(pid)).split()
            if windows:
                return max(windows, key=self._area)
            pid = self._parent(pid)
        return None


class Camera:
    """Takes a picture of the game window, with the time played in a corner."""

    def __init__(self, window: GameWindow, width: int = 1920, height: int = 1080):
        self.window = window
        self.width = width
        self.height = height
        self._id: str | None = None

    def _picture(self, caption: str) -> str:
        size = f"{self.width}:{self.height}"
        text = caption.replace(":", "\\:")
        return (
            f"scale={size}:force_original_aspect_ratio=decrease,pad={size}:(ow-iw)/2:(oh-ih)/2,"
            f"drawtext=text='{text}':x=28:y=h-th-28:fontsize=40:fontcolor=white:box=1:boxcolor=black@0.55:boxborderw=12"
        )

    def _take(self, path: Path, caption: str) -> bool:
        dump = path.with_suffix(".xwd")
        xwd = ["xwd", "-silent", "-id", self._id, "-out", str(dump)]
        if subprocess.run(xwd, capture_output=True, timeout=20, env=self.window.environment()).returncode != 0:
            return False
        ffmpeg = ["ffmpeg", "-loglevel", "error", "-y", "-i", str(dump)]
        ffmpeg += ["-vf", self._picture(caption), "-frames:v", "1", "-q:v", "3", str(path)]
        done = subprocess.run(ffmpeg, capture_output=True, timeout=40)
        dump.unlink(missing_ok=True)
        return done.returncode == 0 and path.exists()

    def shot(self, path: Path, caption: str) -> bool:
        self._id = self._id or self.window.find()
        if not self._id:
            return False
        try:
            taken = self._take(path, caption)
        except (OSError, subprocess.TimeoutExpired):
            taken = False
        if not taken:
            self._id = None
        return taken


class Reel:
    """The clips of a run, and the film they make together."""

    def __init__(self, folder: Path):
        self.folder = folder

    def clips(self) -> list[Path]:
        return sorted(self.folder.glob("clip-*.mp4"))

    def seal(self, frames: Path) -> bool:
        clip = self.folder / f"clip-{len(self.clips()) + 1:05d}.mp4"
        unfinished = clip.with_suffix(".part.mp4")
        ffmpeg = ["ffmpeg", "-loglevel", "error", "-y", "-framerate", str(Timelapse.FPS), "-i", str(frames / "%06d.jpg")]
        ffmpeg += ["-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p", str(unfinished)]
        try:
            done = subprocess.run(ffmpeg, capture_output=True, timeout=600)
        except (OSError, subprocess.TimeoutExpired):
            return False
        if done.returncode != 0:
            return False
        unfinished.replace(clip)
        return True

    def join(self, film: Path) -> Path | None:
        clips = self.clips()
        if not clips:
            return None
        listing = self.folder / "clips.txt"
        listing.write_text("".join(f"file '{clip.resolve()}'\n" for clip in clips))
        ffmpeg = ["ffmpeg", "-loglevel", "error", "-y", "-f", "concat", "-safe", "0", "-i", str(listing)]
        ffmpeg += ["-c", "copy", "-movflags", "+faststart", str(film)]
        try:
            done = subprocess.run(ffmpeg, capture_output=True, timeout=1800)
        except (OSError, subprocess.TimeoutExpired):
            return None
        return film if done.returncode == 0 else None


class Timelapse(threading.Thread):
    """Films the run at many times its speed while it is played."""

    FPS = 30

    def __init__(self, home: Path, camera: Camera, clock: Clock, journal: Journal, speed: float = 60.0, clip: int = 300):
        super().__init__(daemon=True)
        self.film = home / "timelapse.mp4"
        self.reel = Reel(home / "timelapse")
        self.frames = self.reel.folder / "frames"
        self.frames.mkdir(parents=True, exist_ok=True)
        self.camera = camera
        self.clock = clock
        self.journal = journal
        self.interval = speed / self.FPS
        self.clip = clip
        self._count = len(list(self.frames.glob("[0-9]*.jpg")))
        self._seeing = True
        self._done = threading.Event()

    def tick(self) -> None:
        fresh = self.frames / "fresh.jpg"
        seeing = self.camera.shot(fresh, Clock.text(self.clock.played()))
        if seeing != self._seeing:
            self.journal.add("event", f"the time-lapse {'sees the game window again' if seeing else 'cannot see the game window'}")
        self._seeing = seeing
        if not seeing:
            return
        fresh.replace(self.frames / f"{self._count:06d}.jpg")
        self._count += 1
        if self._count % self.clip == 0:
            self.seal()

    def seal(self) -> None:
        if not self._count:
            return
        if not self.reel.seal(self.frames):
            self.journal.add("event", "the time-lapse could not make a clip of its pictures; they are kept")
            return
        for frame in self.frames.glob("*.jpg"):
            frame.unlink()
        self._count = 0

    def run(self) -> None:
        while not self._done.wait(self.interval):
            self.tick()

    def finish(self) -> Path | None:
        self._done.set()
        if self.is_alive():
            self.join()
        self.seal()
        return self.reel.join(self.film)
