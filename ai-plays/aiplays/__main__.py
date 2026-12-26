import argparse
import json
import shutil
import time
from pathlib import Path

from .experiment import Experiment
from .game import Game

ROOT = Path(__file__).resolve().parent.parent


class Launch:
    """The command line."""

    def __init__(self, argv: list[str] | None = None):
        parser = argparse.ArgumentParser(prog="python3 -m aiplays", description="Let an AI play The Blockheads.")
        parser.add_argument("--hours", type=float, default=12.0, help="how long the AI plays (default 12)")
        parser.add_argument("--port", type=int, default=47651, help="the game's AI control port (default 47651)")
        parser.add_argument("--runner", default="bhpc-run", help="the bhpc-run program (default: the installed one)")
        parser.add_argument("--claude", default="claude", help="the Claude Code program")
        parser.add_argument("--model", help="the model that plays (default: Claude Code's own default)")
        parser.add_argument("--effort", help="reasoning effort: low, medium, high, xhigh or max")
        parser.add_argument("--budget", type=float, help="stop when this many USD of API use are spent")
        parser.add_argument("--rules", type=Path, default=ROOT / "prompts" / "rules.md")
        parser.add_argument("--goal", type=Path, default=ROOT / "prompts" / "goal.md")
        parser.add_argument("--runs", type=Path, default=ROOT / "runs", help="where runs are kept")
        parser.add_argument("--overlay-port", type=int, default=47800, help="port of the overlay page, -1 for none")
        parser.add_argument("--timelapse", type=float, default=60.0, help="film the run at this many times its speed (default 60, 0 for no film)")
        parser.add_argument("--continue", dest="resume", type=Path, help="carry on an interrupted run in this folder")
        self.options = parser.parse_args(argv)

    def _program(self, name: str) -> str:
        return shutil.which(name) or name

    def experiment(self) -> Experiment:
        options = self.options
        home = (options.resume or options.runs / time.strftime("%Y%m%d-%H%M%S")).resolve()
        prompt = f"{options.rules.read_text().strip()}\n\n## Your goal\n{options.goal.read_text().strip()}\n"
        return Experiment(
            home,
            Game(self._program(options.runner), options.port),
            options.hours,
            prompt,
            claude=self._program(options.claude),
            model=options.model,
            effort=options.effort,
            budget=options.budget,
            overlay_port=None if options.overlay_port < 0 else options.overlay_port,
            timelapse=options.timelapse or None,
        )

    def run(self) -> int:
        experiment = self.experiment()
        print(f"run folder: {experiment.home}")
        if experiment.overlay:
            print(f"overlay:    {experiment.overlay.address}")
        try:
            summary = experiment.run()
        except KeyboardInterrupt:
            print(f"\nstopped; carry on with: python3 -m aiplays --continue {experiment.home}")
            return 130
        print(json.dumps(summary, indent=2))
        return 0


if __name__ == "__main__":
    raise SystemExit(Launch().run())
