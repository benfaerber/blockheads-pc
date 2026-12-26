from pathlib import Path


class Inbox:
    """Messages from the person running the experiment, waiting for the AI's next turn."""

    def __init__(self, path: Path):
        self.path = path

    def leave(self, text: str) -> None:
        with self.path.open("a") as out:
            out.write(" ".join(text.split()) + "\n")

    def waiting(self) -> bool:
        return self.path.exists()

    def take(self) -> list[str]:
        taken = self.path.with_suffix(".taken")
        try:
            self.path.replace(taken)
        except FileNotFoundError:
            return []
        messages = [line.strip() for line in taken.read_text().splitlines() if line.strip()]
        taken.unlink()
        return messages
