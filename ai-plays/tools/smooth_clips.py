#!/usr/bin/env python3
"""Smooths the clips of a run's time-lapse in which the camera got the same picture again and again.

    python3 tools/smooth_clips.py runs/<folder> [--below SHARE]

A window that hands back a stale picture (the game shown inside the launcher did) leaves a clip with a few
different pictures among hundreds of repeats, which plays as a stutter. Such a clip is made again with its
different pictures dissolving into each other while the clock in the corner keeps ticking. The clip as it was
filmed is kept in timelapse/originals, and the new one keeps its file time, which the film tools read.
"""
import argparse
import os
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from aiplays.timelapse import Reel, Timelapse  # noqa: E402


class Stutter:
    """Judges and mends one clip. The clock's corner is left out of the judging and put back afterwards."""

    CLOCK = "300:100:0:980"
    SAME = "mpdecimate=hi=400:lo=200:frac=0.02"

    def __init__(self, clip: Path):
        self.clip = clip

    def _without_clock(self) -> str:
        width, height, x, y = self.CLOCK.split(":")
        return f"drawbox={x}:{y}:{width}:{height}:black:fill,{self.SAME}"

    def pictures(self) -> tuple[int, int]:
        """How many of the clip's pictures differ from the one before, and how many there are."""
        ffmpeg = ["nice", "ffmpeg", "-hide_banner", "-i", str(self.clip), "-an", "-f", "null", "-"]
        counts = []
        for looked in ([], ["-vf", self._without_clock()]):
            said = subprocess.run(ffmpeg[:5] + looked + ffmpeg[5:], capture_output=True, text=True).stderr
            counts.append(int((re.findall(r"frame= *(\d+)", said) or ["0"])[-1]))
        return counts[1], counts[0]

    def mending(self) -> str:
        x, y = self.CLOCK.split(":")[2:]
        dissolve = f"framerate=fps={Timelapse.FPS}:interp_start=0:interp_end=255:scene=100,tpad=stop_mode=clone:stop=-1"
        return (
            f"[0:v]split[a][b];[a]{self._without_clock()},{dissolve}[s];"
            f"[b]crop={self.CLOCK}[c];[s][c]overlay={x}:{y}:eof_action=repeat[v]"
        )

    def mend(self, kept: Path, pictures: int) -> bool:
        mended = self.clip.with_suffix(".smooth.mp4")
        ffmpeg = ["nice", "ffmpeg", "-loglevel", "error", "-y", "-i", str(self.clip), "-filter_complex", self.mending()]
        ffmpeg += ["-map", "[v]", "-frames:v", str(pictures), "-c:v", "libx264", "-preset", "veryfast", "-crf", "20"]
        ffmpeg += ["-pix_fmt", "yuv420p", str(mended)]
        if subprocess.run(ffmpeg, capture_output=True).returncode != 0:
            mended.unlink(missing_ok=True)
            return False
        filmed = self.clip.stat()
        kept.mkdir(exist_ok=True)
        self.clip.replace(kept / self.clip.name)
        mended.replace(self.clip)
        os.utime(self.clip, (filmed.st_atime, filmed.st_mtime))
        return True


class Smoothing:
    """Goes through a run's clips and mends those that stutter."""

    def __init__(self, run: Path, below: float = 0.6):
        self.reel = Reel(run / "timelapse")
        self.kept = self.reel.folder / "originals"
        self.below = below

    def stutters(self, different: int, pictures: int) -> bool:
        return pictures > 0 and different < self.below * pictures

    def run(self) -> list[str]:
        told = []
        for clip in self.reel.clips():
            if (self.kept / clip.name).exists():
                continue
            stutter = Stutter(clip)
            different, pictures = stutter.pictures()
            if self.stutters(different, pictures):
                done = stutter.mend(self.kept, pictures)
                told.append(f"{clip.name}: {different} of {pictures} pictures differ, {'smoothed' if done else 'left as it was'}")
        return told


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("run", type=Path)
    parser.add_argument("--below", type=float, default=0.6, help="smooth a clip when less than this share of its pictures differ")
    args = parser.parse_args()
    print("\n".join(Smoothing(args.run, args.below).run()) or "no clip stutters")
    return 0


if __name__ == "__main__":
    sys.exit(main())
