#!/usr/bin/env python3
"""Cuts a highlight reel out of a run's time-lapse: chosen moments, slowed down, each with its words on the picture.

    python3 tools/highlight_reel.py runs/<folder> [--board FILE] [--out FILE]

The storyboard (runs/<folder>/highlights.json unless --board names another) lists the moments: the time played, and
the captions shown one after the other, each with a kind (title, goal, ask, win, oops, trouble, ai), its text and
how many seconds it stays. A moment is as long as its captions together. "slow" is how many times slower than the
time-lapse the picture runs, "lead" how many seconds of play before the moment it starts.
"""
import argparse
import json
import subprocess
import sys
from bisect import bisect_left
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
sys.path.insert(0, str(Path(__file__).resolve().parent))
from aiplays.timelapse import Reel, Timelapse  # noqa: E402
from thoughts_film import Captions, Clip, FilmClock  # noqa: E402


class Caption:
    """Words on the picture for some seconds, and who says them."""

    LABELS = {
        "goal": ("THE HUMAN", "&H00D7FF&"),
        "ask": ("THE HUMAN ASKS", "&H00D7FF&"),
        "win": ("THE AI", "&H8BE37C&"),
        "oops": ("THE AI  -  OOPS", "&H707AFF&"),
        "trouble": ("THE AI  -  TROUBLE", "&H707AFF&"),
        "ai": ("THE AI", "&HFFD38F&"),
    }

    def __init__(self, kind: str, text: str, seconds: float):
        self.kind = kind
        self.text = text
        self.seconds = seconds

    @property
    def style(self) -> str:
        return "Card" if self.kind == "title" else "Said"

    def marked(self) -> str:
        words = Captions.plain(self.text).replace("\n", "\\N")
        if self.kind == "title":
            return words
        label, colour = self.LABELS[self.kind]
        return "{\\fs19\\b1\\c" + colour + "}" + label + "\\N{\\r}" + words


class Moment:
    """A stretch of the run worth showing: when it was, and what is written over it."""

    def __init__(self, played: float, captions: list[Caption]):
        self.played = played
        self.captions = captions

    @property
    def seconds(self) -> float:
        return sum(caption.seconds for caption in self.captions)

    @staticmethod
    def clock(text: str) -> float:
        hours, minutes, seconds = (float(part) for part in text.split(":"))
        return hours * 3600 + minutes * 60 + seconds

    @classmethod
    def of(cls, entry: dict) -> "Moment":
        captions = [Caption(said["kind"], said["text"], float(said.get("seconds", 8))) for said in entry["captions"]]
        return cls(cls.clock(entry["at"]), captions)


class Storyboard:
    """The moments of a reel in order, and how the picture is paced."""

    def __init__(self, moments: list[Moment], slow: float = 3.0, lead: float = 60.0):
        self.moments = moments
        self.slow = slow
        self.lead = lead

    @classmethod
    def of_file(cls, path: Path) -> "Storyboard":
        board = json.loads(path.read_text())
        moments = [Moment.of(entry) for entry in board["moments"]]
        return cls(moments, float(board.get("slow", 3)), float(board.get("lead", 60)))

    def captions(self) -> str:
        lines, start = [], 0.0
        for moment in self.moments:
            for caption in moment.captions:
                end = start + caption.seconds
                stamps = f"{Captions.stamp(start + 0.15)},{Captions.stamp(end - 0.15)}"
                lines.append(f"Dialogue: 0,{stamps},{caption.style},,0,0,0,,{caption.marked()}\n")
                start = end
        return self.HEAD + "".join(lines)

    HEAD = """[Script Info]
ScriptType: v4.00+
PlayResX: 1280
PlayResY: 720
WrapStyle: 0
ScaledBorderAndShadow: yes

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Said,DejaVu Sans,29,&H00FFFFFF,&H0,&H38100C0A,&H0,0,0,0,0,100,100,0,0,3,9,0,2,190,190,30,1
Style: Card,DejaVu Sans,54,&H00FFFFFF,&H0,&H38100C0A,&H0,1,0,0,0,100,100,1,0,3,16,0,5,90,90,0,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
"""


class RunTimes:
    """Turns a time played into the moment on the wall clock, as the journal recorded both."""

    def __init__(self, journal: Path):
        self.played: list[float] = []
        self.at: list[float] = []
        for line in journal.read_text(errors="replace").splitlines():
            try:
                entry = json.loads(line)
            except ValueError:
                continue
            if "played" in entry and "at" in entry and (not self.played or entry["played"] >= self.played[-1]):
                self.played.append(float(entry["played"]))
                self.at.append(float(entry["at"]))

    def wall(self, played: float) -> float:
        index = min(bisect_left(self.played, played), len(self.at) - 1)
        return self.at[index] + (played - self.played[index])


class HighlightReel:
    """Cuts each moment out of the time-lapse, slows it down, joins the cuts and writes the captions on them."""

    def __init__(self, run: Path, board: Storyboard):
        self.run = run
        self.board = board
        self.reel = Reel(run / "timelapse")
        self.cuts = self.reel.folder / "highlights"

    @staticmethod
    def _made(ffmpeg: list[str], folder: Path) -> bool:
        done = subprocess.run(["nice", "-n", "19", *ffmpeg], cwd=folder, capture_output=True, text=True)
        if done.returncode != 0:
            print(done.stderr.strip()[-600:], file=sys.stderr)
        return done.returncode == 0

    def _cut(self, film: Path, start: float, moment: Moment, cut: Path) -> bool:
        length = moment.seconds / self.board.slow
        pace = f"setpts={self.board.slow}*PTS,fps={Timelapse.FPS},scale=1280:720"
        ffmpeg = ["ffmpeg", "-loglevel", "error", "-y", "-ss", f"{start:.3f}", "-t", f"{length:.3f}", "-i", str(film)]
        ffmpeg += ["-vf", pace, "-an", "-frames:v", str(round(moment.seconds * Timelapse.FPS))]
        ffmpeg += ["-c:v", "libx264", "-preset", "veryfast", "-crf", "17", "-pix_fmt", "yuv420p", cut.name]
        return self._made(ffmpeg, self.cuts)

    def render(self, out: Path, crf: int = 23) -> Path | None:
        clips = self.reel.clips()
        film = self.reel.join(self.run / "timelapse.mp4") if clips else None
        if not film:
            return None
        clock = FilmClock([Clip.of_file(path) for path in clips], 2.15)
        times = RunTimes(self.run / "journal.jsonl")
        self.cuts.mkdir(exist_ok=True)
        names = []
        for index, moment in enumerate(self.board.moments):
            length = moment.seconds / self.board.slow
            start = clock.seconds(times.wall(moment.played - self.board.lead))
            cut = self.cuts / f"cut-{index:03d}.mp4"
            if not self._cut(film.resolve(), max(0.0, min(start, clock.length - length - 0.2)), moment, cut):
                return None
            names.append(cut.name)
        (self.cuts / "cuts.txt").write_text("".join(f"file '{name}'\n" for name in names))
        (self.cuts / "captions.ass").write_text(self.board.captions())
        ffmpeg = ["ffmpeg", "-loglevel", "error", "-y", "-f", "concat", "-safe", "0", "-i", "cuts.txt"]
        ffmpeg += ["-vf", "subtitles=captions.ass", "-an", "-c:v", "libx264", "-preset", "medium", "-crf", str(crf)]
        ffmpeg += ["-pix_fmt", "yuv420p", "-movflags", "+faststart", str(out.resolve())]
        return out if self._made(ffmpeg, self.cuts) else None


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("run", type=Path)
    parser.add_argument("--board", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--crf", type=int, default=23, help="x264 quality: higher is smaller and rougher")
    args = parser.parse_args()
    board = Storyboard.of_file(args.board or args.run / "highlights.json")
    film = HighlightReel(args.run, board).render(args.out or args.run / "highlights.mp4", args.crf)
    print(film or "no reel was made")
    return 0 if film else 1


if __name__ == "__main__":
    sys.exit(main())
