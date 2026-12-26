#!/usr/bin/env python3
"""Renders a run's time-lapse with the playing AI's thoughts beside it, each shown at the moment it was thought.

    python3 tools/thoughts_film.py runs/<folder> [--out FILE] [--faster N] [--crf N]

The game's picture sits top left, the newest thought under it in large letters and the thoughts before it in a
column on the right. A clip's pictures were taken one every few seconds up to the moment the clip was sealed (its
file time), which is how a thought's time on the wall clock becomes a time in the film.
"""
import argparse
import json
import re
import subprocess
import sys
from bisect import bisect_left
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from aiplays.timelapse import Reel, Timelapse  # noqa: E402


class Thought:
    """One thought of the playing AI, as plain text."""

    MARKS = re.compile(r"[*`#]+")
    SPACES = re.compile(r"\s+")

    def __init__(self, at: float, text: str):
        self.at = at
        self.text = self.SPACES.sub(" ", self.MARKS.sub("", text)).strip()

    def cut(self, limit: int) -> str:
        if len(self.text) <= limit:
            return self.text
        return self.text[:limit].rsplit(" ", 1)[0] + " ..."

    @classmethod
    def of_journal(cls, journal: Path) -> list["Thought"]:
        thoughts = []
        for line in journal.read_text(errors="replace").splitlines():
            try:
                entry = json.loads(line)
            except ValueError:
                continue
            if entry.get("kind") == "thought" and entry.get("text", "").strip():
                thoughts.append(cls(float(entry["at"]), entry["text"]))
        return thoughts


class Clip:
    """A sealed clip: how many pictures it holds and when the last one was taken."""

    def __init__(self, sealed: float, pictures: int):
        self.sealed = sealed
        self.pictures = pictures

    @classmethod
    def of_file(cls, path: Path) -> "Clip":
        probe = ["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "stream=nb_frames"]
        probe += ["-of", "csv=p=0", str(path)]
        said = subprocess.run(probe, capture_output=True, text=True, timeout=60).stdout.strip()
        return cls(path.stat().st_mtime, int(said or 0))


class FilmClock:
    """Tells where in the film a moment of the run is seen."""

    def __init__(self, clips: list[Clip], apart: float, fps: int = Timelapse.FPS):
        self.fps = fps
        self.taken: list[float] = []
        before = None
        for clip in clips:
            step = apart if before is None else min(apart, (clip.sealed - before) / max(clip.pictures, 1))
            self.taken += [clip.sealed - step * (clip.pictures - 1 - index) for index in range(clip.pictures)]
            before = clip.sealed

    @property
    def length(self) -> float:
        return len(self.taken) / self.fps

    def seconds(self, at: float) -> float:
        return bisect_left(self.taken, at) / self.fps


class Captions:
    """The thoughts as subtitles: the newest large under the picture, the ones before it in a column."""

    HEAD = """[Script Info]
ScriptType: v4.00+
PlayResX: 1280
PlayResY: 720
WrapStyle: 0
ScaledBorderAndShadow: yes

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Title,DejaVu Sans,17,&H0066D9FF,&H0,&H0,&H0,1,0,0,0,100,100,1,0,1,0,0,7,976,12,16,1
Style: Feed,DejaVu Sans,14,&H00909090,&H0,&H0,&H0,0,0,0,0,100,100,0,0,1,0,0,1,976,14,14,1
Style: Now,DejaVu Sans,23,&H00FFFFFF,&H0,&H0,&H0,0,0,0,0,100,100,0,0,1,0,0,7,26,346,556,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
"""
    KEPT = 9

    def __init__(self, clock: FilmClock, faster: float = 1.0):
        self.clock = clock
        self.faster = faster

    @staticmethod
    def stamp(seconds: float) -> str:
        hundredths = round(seconds * 100)
        return f"{hundredths // 360000}:{hundredths // 6000 % 60:02d}:{hundredths // 100 % 60:02d}.{hundredths % 100:02d}"

    @staticmethod
    def plain(text: str) -> str:
        return text.replace("\\", "/").replace("{", "(").replace("}", ")")

    def _line(self, start: float, end: float, style: str, text: str) -> str:
        return f"Dialogue: 0,{self.stamp(start)},{self.stamp(end)},{style},,0,0,0,,{text}\n"

    def text(self, thoughts: list[Thought]) -> str:
        length = self.clock.length / self.faster
        starts = [self.clock.seconds(thought.at) / self.faster for thought in thoughts]
        lines = [self._line(0, length, "Title", "WHAT THE AI IS THINKING")]
        for index, thought in enumerate(thoughts):
            start = starts[index]
            end = starts[index + 1] if index + 1 < len(thoughts) else length
            if end - start < 0.01:
                continue
            earlier = [self.plain(old.cut(170)) for old in thoughts[max(0, index - self.KEPT) : index]]
            newest = "{\\c&HFFFFFF&}" + self.plain(thought.cut(170))
            lines.append(self._line(start, end, "Feed", "{\\clip(960,44,1280,720)}" + "\\N\\N".join(earlier + [newest])))
            lines.append(self._line(start, end, "Now", "{\\clip(0,540,960,720)}" + self.plain(thought.cut(330))))
        return self.HEAD + "".join(lines)


class ThoughtsFilm:
    """Joins a run's clips, makes room beside the picture and writes the thoughts into it."""

    def __init__(self, run: Path, faster: float = 1.0, crf: int = 28, apart: float = 2.15):
        self.run = run
        self.faster = faster
        self.crf = crf
        self.apart = apart
        self.reel = Reel(run / "timelapse")

    def _picture(self, captions: Path) -> str:
        pace = f"setpts=PTS/{self.faster},fps={Timelapse.FPS}," if self.faster != 1 else ""
        return f"{pace}scale=960:540,pad=1280:720:0:0:color=0x0E1116,subtitles={captions.name}"

    def render(self, film: Path) -> Path | None:
        paths = self.reel.clips()
        if not paths:
            return None
        clock = FilmClock([Clip.of_file(path) for path in paths], self.apart)
        captions = self.reel.folder / "thoughts.ass"
        captions.write_text(Captions(clock, self.faster).text(Thought.of_journal(self.run / "journal.jsonl")))
        listing = self.reel.folder / "thoughts-clips.txt"
        listing.write_text("".join(f"file '{path.resolve()}'\n" for path in paths))
        ffmpeg = ["nice", "-n", "19", "ffmpeg", "-loglevel", "error", "-y", "-f", "concat", "-safe", "0"]
        ffmpeg += ["-i", listing.name, "-vf", self._picture(captions), "-an", "-threads", "8"]
        ffmpeg += ["-c:v", "libx264", "-preset", "veryfast", "-crf", str(self.crf), "-pix_fmt", "yuv420p"]
        ffmpeg += ["-movflags", "+faststart", str(film.resolve())]
        done = subprocess.run(ffmpeg, cwd=self.reel.folder, capture_output=True, text=True)
        if done.returncode != 0:
            print(done.stderr.strip()[-600:], file=sys.stderr)
            return None
        return film


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("run", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--faster", type=float, default=1.0, help="play the time-lapse this many times faster")
    parser.add_argument("--crf", type=int, default=28, help="x264 quality: higher is smaller and rougher")
    args = parser.parse_args()
    film = ThoughtsFilm(args.run, args.faster, args.crf).render(args.out or args.run / "timelapse-thoughts.mp4")
    print(film or "no film was made")
    return 0 if film else 1


if __name__ == "__main__":
    sys.exit(main())
