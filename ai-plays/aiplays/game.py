import json
import subprocess
from dataclasses import asdict, dataclass


class GameError(Exception):
    pass


@dataclass(frozen=True)
class Vitals:
    name: str
    x: int
    y: int
    health: float
    fullness: float
    energy: float
    happiness: float
    asleep: bool
    idle: bool
    paused: bool
    holding: str

    @classmethod
    def from_status(cls, status: dict) -> "Vitals":
        return cls(
            name=str(status.get("name", "?")),
            x=int(status.get("x", 0)),
            y=int(status.get("y", 0)),
            health=float(status.get("health", 0)),
            fullness=float(status.get("fullness", 0)),
            energy=float(status.get("energy", 0)),
            happiness=float(status.get("happiness", 0)),
            asleep=bool(status.get("asleep", False)),
            idle=bool(status.get("idle", False)),
            paused=bool(status.get("game_paused", False)),
            holding=str(status.get("holding", "nothing")),
        )

    def as_dict(self) -> dict:
        return asdict(self)

    def sentence(self) -> str:
        state = "asleep" if self.asleep else "idle" if self.idle else "busy"
        return (
            f"{self.name} is at {self.x},{self.y}, {state}, holding {self.holding}; "
            f"health {self.health:.2f}, fullness {self.fullness:.2f}, energy {self.energy:.2f}, "
            f"happiness {self.happiness:.2f}"
        )


class Game:
    """The running game, reached through the bhpc-run agent command line."""

    def __init__(self, runner: str, port: int, timeout: float = 20.0):
        self.runner = runner
        self.port = port
        self.timeout = timeout

    def mcp_command(self) -> list[str]:
        return [self.runner, "agent", "--port", str(self.port), "mcp"]

    def ask(self, *words: str) -> str:
        command = [self.runner, "agent", "--port", str(self.port), *words]
        try:
            done = subprocess.run(command, capture_output=True, text=True, timeout=self.timeout)
        except (OSError, subprocess.TimeoutExpired) as error:
            raise GameError(str(error)) from error
        if done.returncode != 0:
            raise GameError(done.stderr.strip() or f"exit code {done.returncode}")
        return done.stdout

    def _json(self, *words: str) -> dict:
        try:
            return json.loads(self.ask(*words))
        except ValueError as error:
            raise GameError(f"unreadable answer to {' '.join(words)}: {error}") from error

    def vitals(self) -> Vitals:
        return Vitals.from_status(self._json("status"))

    def inventory(self) -> dict[str, int]:
        held: dict[str, int] = {}
        for slot in self._json("inventory").get("slots", []):
            item = str(slot.get("item", "?"))
            held[item] = held.get(item, 0) + int(slot.get("count", 1))
        return held

    def resume(self) -> None:
        self.ask("resume")

    def follow(self) -> None:
        self.ask("follow")

    def close_panels(self) -> None:
        self.ask("close")
