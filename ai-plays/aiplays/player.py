import json
import os
import queue
import subprocess
import threading
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

from .clock import Clock
from .journal import Journal


@dataclass
class Outcome:
    """How a shift ended."""

    ok: bool
    reason: str
    spoke: bool = False
    budget_spent: bool = False
    cut_short: bool = False


class Action:
    """A tool call, worded the way the command line would be typed."""

    SHOWN = ("x", "y", "slot", "radius")

    def __init__(self, block: dict):
        self.tool = str(block.get("name", "")).split("__")[-1]
        self.input = block.get("input") or {}

    def text(self) -> str:
        if self.tool == "write_notes":
            return "write notes"
        words = [str(self.input[key]) for key in self.SHOWN if key in self.input]
        return " ".join([self.tool.replace("_", " "), *words])


class Transcript:
    """Reads claude's stream-json output and writes the journal from it."""

    def __init__(self, journal: Journal, raw: Path):
        self.journal = journal
        self.raw = raw
        self.session: str | None = None
        self.spoke = False
        self.result: dict | None = None

    def feed(self, line: str) -> None:
        with self.raw.open("a") as out:
            out.write(line if line.endswith("\n") else line + "\n")
        try:
            event = json.loads(line)
        except ValueError:
            return
        if not isinstance(event, dict):
            return
        self.session = event.get("session_id") or self.session
        handler = getattr(self, f"_on_{event.get('type')}", None)
        if handler:
            handler(event)

    @staticmethod
    def _blocks(event: dict) -> list[dict]:
        content = (event.get("message") or {}).get("content")
        return [block for block in content if isinstance(block, dict)] if isinstance(content, list) else []

    def _on_assistant(self, event: dict) -> None:
        for block in self._blocks(event):
            kind = block.get("type")
            if kind == "text" and block.get("text", "").strip():
                self.spoke = True
                self.journal.add("thought", block["text"].strip())
            elif kind == "tool_use":
                self.spoke = True
                self.journal.add("action", Action(block).text(), tool=block.get("name"), input=block.get("input"))

    def _on_user(self, event: dict) -> None:
        for block in self._blocks(event):
            if block.get("type") == "tool_result":
                self.journal.add("result", self._text(block.get("content"))[:600], error=bool(block.get("is_error")))

    @staticmethod
    def _text(content) -> str:
        if isinstance(content, str):
            return content
        if isinstance(content, list):
            return "\n".join(str(part.get("text", "")) for part in content if isinstance(part, dict))
        return ""

    def _on_result(self, event: dict) -> None:
        self.result = event


class Player:
    """The AI: a Claude Code session that can only call the game's tools and its notebook."""

    SETTINGS = ("CLAUDE_CONFIG_DIR", "CLAUDE_CODE_OAUTH_TOKEN", "CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_USE_VERTEX")

    def __init__(
        self,
        home: Path,
        journal: Journal,
        system_prompt: str,
        servers: dict,
        claude: str = "claude",
        model: str | None = None,
        effort: str | None = None,
        budget: float | None = None,
        stall: float = 900.0,
        session: str | None = None,
        spent: float = 0.0,
        session_spent: float = 0.0,
    ):
        self.home = home
        self.journal = journal
        self.system_prompt = system_prompt
        self.claude = claude
        self.model = model
        self.effort = effort
        self.budget = budget
        self.stall = stall
        self.session = session
        self.session_spent = session_spent if session else 0.0
        self._settled = spent - self.session_spent
        self._servers = home / "mcp.json"
        self._servers.write_text(json.dumps({"mcpServers": servers}, indent=2))

    @property
    def spent(self) -> float:
        return self._settled + self.session_spent

    def forget_session(self) -> None:
        self._settled += self.session_spent
        self.session_spent = 0.0
        self.session = None

    def _count(self, cost: float) -> None:
        """claude reports what a session has cost so far, so a resumed session reports a growing total."""
        self.session_spent = cost if cost >= self.session_spent else self.session_spent + cost

    def command(self) -> list[str]:
        command = [self.claude, "-p", "--output-format", "stream-json", "--verbose"]
        command += ["--system-prompt", self.system_prompt]
        command += ["--mcp-config", str(self._servers), "--strict-mcp-config", "--disable-slash-commands"]
        if self.model:
            command += ["--model", self.model]
        if self.effort:
            command += ["--effort", self.effort]
        if self.budget is not None:
            command += ["--max-budget-usd", f"{max(0.01, self.budget - self._settled):.2f}"]
        if self.session:
            command += ["--resume", self.session]
        command += ["--allowedTools", "mcp__blockheads", "mcp__notebook"]
        return command + ["--tools", ""]

    def _environment(self) -> dict[str, str]:
        own = lambda key: not key.startswith("CLAUDE") or key in self.SETTINGS
        return {key: value for key, value in os.environ.items() if own(key)}

    @staticmethod
    def _pump(stream, lines: queue.Queue) -> None:
        for line in stream:
            lines.put(line)
        lines.put(None)

    CUT_SHORT = "a message came in"

    def shift(self, prompt: str, clock: Clock, called: Callable[[], bool] = lambda: False) -> Outcome:
        transcript = Transcript(self.journal, self.home / "stream.jsonl")
        with (self.home / "claude.log").open("a") as errors:
            process = subprocess.Popen(
                self.command(),
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=errors,
                text=True,
                cwd=self.home,
                env=self._environment(),
            )
            try:
                stopped = self._follow(process, prompt, transcript, clock, called)
            finally:
                self._end(process)
        self.session = transcript.session or self.session
        return self._outcome(transcript, stopped, process.returncode)

    def _follow(self, process, prompt: str, transcript: Transcript, clock: Clock, called) -> str | None:
        process.stdin.write(prompt)
        process.stdin.close()
        lines: queue.Queue = queue.Queue()
        threading.Thread(target=self._pump, args=(process.stdout, lines), daemon=True).start()
        heard = time.monotonic()
        while True:
            if called():
                return self.CUT_SHORT
            try:
                line = lines.get(timeout=1.0)
            except queue.Empty:
                if clock.over():
                    return "the time is up"
                if time.monotonic() - heard > self.stall:
                    return f"nothing came from the AI for {int(self.stall)} s"
                continue
            if line is None:
                return None
            heard = time.monotonic()
            transcript.feed(line)

    @staticmethod
    def _end(process) -> None:
        if process.poll() is None:
            process.terminate()
        try:
            process.wait(timeout=20)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        process.stdout.close()

    def _outcome(self, transcript: Transcript, stopped: str | None, code: int | None) -> Outcome:
        result = transcript.result or {}
        self._count(float(result.get("total_cost_usd") or 0.0))
        subtype = str(result.get("subtype", ""))
        if "budget" in subtype or (self.budget is not None and self.spent >= self.budget):
            return Outcome(False, f"the budget of {self.budget} USD is spent", transcript.spoke, budget_spent=True)
        if stopped:
            return Outcome(False, stopped, transcript.spoke, cut_short=stopped == self.CUT_SHORT)
        if not result:
            return Outcome(False, f"claude ended without a result (exit code {code})", transcript.spoke)
        if result.get("is_error"):
            return Outcome(False, str(result.get("result") or subtype or "error")[:300], transcript.spoke)
        return Outcome(True, "the AI ended its turn", transcript.spoke)
