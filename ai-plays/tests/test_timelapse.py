import shutil
import subprocess
import unittest
from pathlib import Path

from aiplays.clock import Clock
from aiplays.control import Remote
from aiplays.experiment import Experiment
from aiplays.journal import Journal
from aiplays.timelapse import Camera, GameWindow, Reel, Timelapse

from .test_parts import FakeGame, Scratch
from .test_run import FAKE, FakeClaude


class FakeCamera(Camera):
    """Paints a plain picture where the real camera would photograph the game window."""

    def __init__(self):
        super().__init__(GameWindow(1), 64, 48)
        self.blind = False
        self.captions: list[str] = []

    def shot(self, path: Path, caption: str) -> bool:
        if self.blind:
            return False
        self.captions.append(caption)
        paint = ["ffmpeg", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "color=c=green:s=64x48"]
        subprocess.run(paint + ["-vf", self._picture(caption), "-frames:v", "1", str(path)], check=True)
        return True


@unittest.skipUnless(shutil.which("ffmpeg"), "ffmpeg is needed for the time-lapse")
class TimelapseTest(Scratch):
    def timelapse(self, **options) -> Timelapse:
        self.camera = FakeCamera()
        self.journal = Journal(self.home / "j.jsonl", Clock(100))
        return Timelapse(self.home, self.camera, Clock(100, played=3725), self.journal, **options)

    def frames(self, film: Path) -> int:
        count = ["ffprobe", "-v", "error", "-count_frames", "-select_streams", "v:0"]
        count += ["-show_entries", "stream=nb_read_frames", "-of", "csv=p=0", str(film)]
        return int(subprocess.run(count, capture_output=True, text=True, check=True).stdout.strip())

    def test_pictures_become_clips_and_clips_become_the_film(self):
        timelapse = self.timelapse(speed=60, clip=3)
        self.assertEqual(timelapse.interval, 2.0)
        for _ in range(7):
            timelapse.tick()
        self.assertEqual(len(timelapse.reel.clips()), 2)
        self.assertEqual(len(list(timelapse.frames.glob("*.jpg"))), 1)
        self.assertEqual(self.camera.captions[0], "1:02:05")
        film = timelapse.finish()
        self.assertEqual(film, self.home / "timelapse.mp4")
        self.assertEqual(self.frames(film), 7)
        self.assertEqual(list(timelapse.frames.glob("*.jpg")), [])

    def test_a_window_that_is_gone_is_told_once_and_pictures_left_behind_are_used(self):
        timelapse = self.timelapse(clip=50)
        timelapse.tick()
        self.camera.blind = True
        timelapse.tick()
        timelapse.tick()
        self.camera.blind = False
        timelapse.tick()
        events = [entry["text"] for entry in self.journal.tail(9, ("event",))]
        self.assertEqual(events, ["the time-lapse cannot see the game window", "the time-lapse sees the game window again"])
        later = Timelapse(self.home, self.camera, Clock(100), self.journal, clip=50)
        later.tick()
        self.assertEqual(self.frames(later.finish()), 3)

    def test_nothing_filmed_makes_no_film(self):
        timelapse = self.timelapse()
        self.camera.blind = True
        timelapse.tick()
        self.assertIsNone(timelapse.finish())
        self.assertIsNone(Reel(self.home / "nowhere").join(self.home / "film.mp4"))

    def test_a_game_that_is_not_there_has_no_window(self):
        window = GameWindow(1)
        self.assertIsNone(window.find())
        self.assertFalse(Camera(window).shot(self.home / "x.jpg", "0:00:00"))
        self.assertEqual(GameWindow._parent(-5), 0)


@unittest.skipUnless(shutil.which("ffmpeg"), "ffmpeg is needed for the time-lapse")
class FilmedRunTest(FakeClaude):
    def test_a_run_ends_with_its_film(self):
        home = self.home / "runs" / "20260101-000000"
        experiment = Experiment(
            home, FakeGame(), 2.5 / 3600, "RULES", claude=FAKE, overlay_port=None, rest=0.05, timelapse=6, camera=FakeCamera()
        )
        summary = experiment.run()
        self.assertEqual(summary["timelapse"], str(home / "timelapse.mp4"))
        self.assertTrue((home / "timelapse.mp4").exists())
        said = Remote(["--runs", str(self.home / "runs"), "film"]).run()
        self.assertIn(f"the time-lapse so far: {home / 'timelapse.mp4'}", said)
        (home / "timelapse" / "clip-00001.mp4").unlink()
        self.assertIn("there is no time-lapse yet", Remote(["--runs", str(self.home / "runs"), "film"]).run())
