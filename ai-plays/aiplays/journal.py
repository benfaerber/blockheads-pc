import json
import threading
import time
from collections import Counter, deque
from pathlib import Path

from .clock import Clock


class Journal:
    """Everything that happened, one JSON object per line: thoughts, actions, results and events."""

    def __init__(self, path: Path, clock: Clock, keep: int = 300):
        self.path = path
        self._clock = clock
        self._lock = threading.Lock()
        self._tail: deque[dict] = deque(maxlen=keep)
        self._counts: Counter[str] = Counter()
        if path.exists():
            self._replay()

    def _replay(self) -> None:
        for line in self.path.read_text().splitlines():
            try:
                self._remember(json.loads(line))
            except ValueError:
                continue

    def _remember(self, entry: dict) -> None:
        self._tail.append(entry)
        self._counts[entry.get("kind", "?")] += 1

    def add(self, kind: str, text: str, **data) -> dict:
        entry = {"at": round(time.time(), 1), "played": round(self._clock.played(), 1), "kind": kind, "text": text}
        if data:
            entry["data"] = data
        with self._lock:
            self._remember(entry)
            with self.path.open("a") as out:
                out.write(json.dumps(entry) + "\n")
        return entry

    def tail(self, count: int, kinds: tuple[str, ...] | None = None) -> list[dict]:
        with self._lock:
            entries = [e for e in self._tail if kinds is None or e["kind"] in kinds]
        return entries[-count:]

    def counts(self) -> dict[str, int]:
        with self._lock:
            return dict(self._counts)
