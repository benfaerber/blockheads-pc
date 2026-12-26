import csv
import json
import threading
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

from .clock import Clock
from .game import Game, GameError, Vitals
from .journal import Journal


@dataclass
class Alarm:
    """Something worth telling the player once, when it starts."""

    text: str
    test: Callable[[Vitals], bool]
    raised: bool = False

    def rising(self, vitals: Vitals) -> bool:
        was, self.raised = self.raised, self.test(vitals)
        return self.raised and not was


class Caretaker(threading.Thread):
    """Watches the game beside the player: keeps it running, keeps the camera on the blockhead, keeps the numbers."""

    COLUMNS = ["played", "x", "y", "health", "fullness", "energy", "happiness", "asleep", "idle", "paused", "holding"]

    def __init__(self, game: Game, journal: Journal, clock: Clock, home: Path, interval: float = 5.0, follow_every: int = 12):
        super().__init__(daemon=True)
        self.game = game
        self.journal = journal
        self.clock = clock
        self.interval = interval
        self.follow_every = follow_every
        self._stats = home / "stats.csv"
        self._state = home / "state.json"
        self._done = threading.Event()
        self._lock = threading.Lock()
        self._pending: list[str] = []
        self._latest: Vitals | None = None
        self._ticks = 0
        self._was_asleep = False
        self._alarms = [
            Alarm("{name} is starving (fullness {fullness:.2f})", lambda v: v.fullness < 0.15),
            Alarm("{name} is badly hurt (health {health:.2f})", lambda v: v.health < 0.4),
        ]
        if not self._stats.exists():
            self._row(self.COLUMNS)

    def _row(self, values: list) -> None:
        with self._stats.open("a", newline="") as out:
            csv.writer(out).writerow(values)

    def note(self, text: str) -> None:
        self.journal.add("event", text)
        with self._lock:
            self._pending.append(text)

    def take_events(self) -> list[str]:
        with self._lock:
            events, self._pending = self._pending, []
        return events

    @property
    def latest(self) -> Vitals | None:
        return self._latest

    def remember(self, **state) -> None:
        known = json.loads(self._state.read_text()) if self._state.exists() else {}
        known.update(state)
        self._state.write_text(json.dumps(known, indent=2))

    def tick(self) -> None:
        self._ticks += 1
        self.remember(played=round(self.clock.played(), 1))
        try:
            vitals = self.game.vitals()
        except GameError as error:
            if self._latest is not None or self._ticks == 1:
                self.note(f"the game cannot be reached: {error}")
            self._latest = None
            return
        if self._latest is None and self._ticks > 1:
            self.note("the game answers again")
        self._latest = vitals
        self._row([round(self.clock.played(), 1), *[getattr(vitals, column) for column in self.COLUMNS[1:]]])
        self._keep_going(vitals)
        self._was_asleep = vitals.asleep
        for alarm in self._alarms:
            if alarm.rising(vitals):
                self.note(alarm.text.format(**vitals.as_dict()))

    def _keep_going(self, vitals: Vitals) -> None:
        try:
            if vitals.paused:
                self.game.resume()
                self.note("the game was in its pause menu and was resumed")
            if self._was_asleep and not vitals.asleep:
                self.game.close_panels()
            if self._ticks % self.follow_every == 1:
                self.game.follow()
        except GameError as error:
            self.journal.add("event", f"the caretaker could not steer the game: {error}")

    def run(self) -> None:
        self.tick()
        while not self._done.wait(self.interval):
            self.tick()

    def finish(self) -> None:
        self._done.set()
        if self.is_alive():
            self.join()
