import json
import os
import sys
import time
from pathlib import Path

from .caretaker import Caretaker
from .clock import Clock
from .game import Game, GameError
from .inbox import Inbox
from .journal import Journal
from .notebook import Notebook
from .overlay import Overlay
from .player import Outcome, Player
from .timelapse import Camera, GameWindow, Timelapse


class Backoff:
    def __init__(self, first: float, longest: float):
        self.first = first
        self.longest = longest
        self._next = first

    def reset(self) -> None:
        self._next = self.first

    def take(self) -> float:
        pause, self._next = self._next, min(self.longest, self._next * 2)
        return pause


class Briefing:
    """What the player is told when a shift starts."""

    def __init__(self, clock: Clock, notebook: Notebook, journal: Journal, caretaker: Caretaker):
        self.clock = clock
        self.notebook = notebook
        self.journal = journal
        self.caretaker = caretaker

    def _now(self) -> str:
        vitals = self.caretaker.latest
        state = vitals.sentence() if vitals else "The game is not answering at the moment"
        return f"{Clock.text(self.clock.played())} of {Clock.text(self.clock.total)} have been played. {state}."

    @staticmethod
    def _events(events: list[str]) -> str:
        return "".join(f"\n- {event}" for event in events)

    def _said(self, messages: list[str]) -> str:
        if not messages:
            return ""
        return f"\nThe person running the experiment left you a message:{self._events(messages)}"

    def opening(self, messages: list[str]) -> str:
        now = f"The experiment begins now. {self._now()}{self._said(messages)}"
        return f"{now}\nLook around, decide what to do first, and play."

    def carry_on(self, events: list[str], messages: list[str]) -> str:
        told = f"\nWhile you played, the harness noticed:{self._events(events)}" if events else ""
        now = f"You ended your turn, but the experiment goes on. {self._now()}{told}{self._said(messages)}"
        return f"{now}\nCarry on playing."

    def cut_short(self, events: list[str], messages: list[str]) -> str:
        told = f"\nThe harness noticed:{self._events(events)}" if events else ""
        now = f"Your turn was cut short, because there is a message for you. {self._now()}{told}{self._said(messages)}"
        return f"{now}\nTake it into account and carry on playing."

    def handoff(self, events: list[str], messages: list[str]) -> str:
        thoughts = [entry["text"] for entry in self.journal.tail(8, ("thought",))]
        parts = [
            f"You have been playing this world already, and your memory of it is gone. {self._now()}",
            f"Your notebook:\n{self.notebook.read() or '(empty)'}",
        ]
        if thoughts:
            parts.append(f"The last things you said:{self._events(thoughts)}")
        if events:
            parts.append(f"The harness noticed:{self._events(events)}")
        if messages:
            parts.append(self._said(messages).strip())
        parts.append("Look around, pick up where you were, and carry on playing.")
        return "\n\n".join(parts)


class Experiment:
    """One run: an AI plays one world for a set time, watched by the caretaker and shown by the overlay."""

    def __init__(
        self,
        home: Path,
        game: Game,
        hours: float,
        system_prompt: str,
        claude: str = "claude",
        model: str | None = None,
        effort: str | None = None,
        budget: float | None = None,
        overlay_port: int | None = 47800,
        rest: float = 5.0,
        timelapse: float | None = None,
        camera: Camera | None = None,
    ):
        self.home = home
        home.mkdir(parents=True, exist_ok=True)
        state = self._state()
        self.clock = Clock(hours * 3600, float(state.get("played", 0.0)))
        self.resumed = bool(state)
        self.game = game
        self.journal = Journal(home / "journal.jsonl", self.clock)
        self.notebook = Notebook(home / "notebook.md")
        self.inbox = Inbox(home / "inbox.md")
        self.caretaker = Caretaker(game, self.journal, self.clock, home)
        servers = {
            "blockheads": {"command": game.mcp_command()[0], "args": game.mcp_command()[1:]},
            "notebook": {
                "command": sys.executable,
                "args": ["-m", "aiplays.notebook", str(self.notebook.path)],
                "env": {"PYTHONPATH": str(Path(__file__).resolve().parent.parent)},
            },
        }
        self.player = Player(
            home,
            self.journal,
            system_prompt,
            servers,
            claude=claude,
            model=model,
            effort=effort,
            budget=budget,
            session=state.get("session"),
            spent=float(state.get("spent", 0.0)),
            session_spent=float(state.get("session_spent", 0.0)),
        )
        self.briefing = Briefing(self.clock, self.notebook, self.journal, self.caretaker)
        self.overlay = Overlay(overlay_port, self.feed) if overlay_port is not None else None
        self.rest = rest
        self.state = "starting"
        self.timelapse = None
        if timelapse:
            self.timelapse = Timelapse(home, camera or Camera(GameWindow(game.port)), self.clock, self.journal, timelapse)

    def _state(self) -> dict:
        path = self.home / "state.json"
        return json.loads(path.read_text()) if path.exists() else {}

    def feed(self) -> dict:
        vitals = self.caretaker.latest
        return {
            "state": self.state,
            "played": round(self.clock.played()),
            "total": round(self.clock.total),
            "vitals": vitals.as_dict() if vitals else None,
            "entries": self.journal.tail(40, ("thought", "action", "event")),
            "counts": self.journal.counts(),
        }

    def _messages(self) -> list[str]:
        messages = self.inbox.take()
        for message in messages:
            self.journal.add("event", f"the person running the experiment says: {message}")
        return messages

    def _prompt(self, opening: bool = False, cut_short: bool = False) -> str:
        messages = self._messages()
        if opening and not self.resumed:
            return self.briefing.opening(messages)
        events = self.caretaker.take_events()
        if not self.player.session:
            return self.briefing.handoff(events, messages)
        if cut_short:
            return self.briefing.cut_short(events, messages)
        return self.briefing.carry_on(events, messages)

    def _wait(self, seconds: float) -> None:
        until = time.monotonic() + min(seconds, self.clock.left())
        while time.monotonic() < until:
            time.sleep(min(1.0, max(0.0, until - time.monotonic())))

    def _play(self) -> None:
        prompt = self._prompt(opening=True)
        backoff = Backoff(30.0, 600.0)
        silent = 0
        while not self.clock.over():
            if self.caretaker.latest is None:
                self.state = "waiting for the game"
                self._wait(self.rest)
                continue
            self.state = "playing"
            outcome = self.player.shift(prompt, self.clock, self.inbox.waiting)
            self._remember()
            if outcome.budget_spent or self.clock.over():
                self.journal.add("event", outcome.reason)
                return
            if outcome.ok:
                backoff.reset()
                silent = 0
                self._wait(self.rest)
            elif outcome.cut_short:
                silent = 0
            else:
                silent = 0 if outcome.spoke else silent + 1
                self._away(outcome, backoff.take())
                if silent >= 2:
                    self.player.forget_session()
                    self._remember()
            prompt = self._prompt(cut_short=outcome.cut_short)

    def _remember(self) -> None:
        player = self.player
        self.caretaker.remember(
            session=player.session, spent=round(player.spent, 4), session_spent=round(player.session_spent, 4)
        )

    def _away(self, outcome: Outcome, pause: float) -> None:
        self.journal.add("event", f"the AI stopped: {outcome.reason}; trying again in {int(pause)} s")
        self.state = "the AI is away"
        self._wait(pause)

    def _summary(self) -> dict:
        try:
            carried = self.game.inventory()
        except GameError:
            carried = None
        vitals = self.caretaker.latest
        return {
            "played": Clock.text(self.clock.played()),
            "spent_usd": round(self.player.spent, 2),
            "counts": self.journal.counts(),
            "vitals": vitals.as_dict() if vitals else None,
            "inventory": carried,
        }

    def run(self) -> dict:
        if self.overlay:
            self.overlay.start()
        self.caretaker.start()
        pid = self.home / "harness.pid"
        pid.write_text(str(os.getpid()))
        if self.timelapse:
            self.timelapse.start()
        self.journal.add("event", f"the harness starts with {Clock.text(self.clock.left())} left to play")
        time.sleep(1.0)
        try:
            self._play()
        finally:
            self.state = "finished" if self.clock.over() else "stopped"
            self.caretaker.finish()
            summary = self._summary()
            if self.timelapse:
                film = self.timelapse.finish()
                summary["timelapse"] = str(film) if film else None
            (self.home / "summary.json").write_text(json.dumps(summary, indent=2))
            self.journal.add("event", f"the harness stops after {summary['played']}")
            if self.overlay:
                self.overlay.finish()
            pid.unlink(missing_ok=True)
        return summary
