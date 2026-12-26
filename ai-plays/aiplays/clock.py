import time


class Clock:
    """Counts the seconds the experiment has been played, across restarts of the harness."""

    def __init__(self, total: float, played: float = 0.0, now=time.monotonic):
        self.total = total
        self._base = played
        self._now = now
        self._start = now()

    def played(self) -> float:
        return self._base + self._now() - self._start

    def left(self) -> float:
        return max(0.0, self.total - self.played())

    def over(self) -> bool:
        return self.left() <= 0

    @staticmethod
    def text(seconds: float) -> str:
        whole = int(seconds)
        return f"{whole // 3600}:{whole % 3600 // 60:02d}:{whole % 60:02d}"
