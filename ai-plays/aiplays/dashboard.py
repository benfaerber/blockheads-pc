"""`python3 -m aiplays.dashboard`: a page for the phone with the game as it looks now, the clock and the AI's thoughts."""
import argparse
import json
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from .control import ROOT, Run


class Said:
    """What the AI thought and what happened in a run, kept in step with its journal as the journal grows.

    Each entry carries `n`, its place in the run, which is what the page counts back from."""

    KINDS = ("thought", "event")

    def __init__(self):
        self._path: Path | None = None
        self._read = 0
        self._entries: list[dict] = []

    def _catch_up(self, path: Path) -> None:
        if path != self._path:
            self._path, self._read, self._entries = path, 0, []
        try:
            with path.open("rb") as journal:
                journal.seek(self._read)
                fresh = journal.read()
        except OSError:
            return
        whole = fresh[: fresh.rfind(b"\n") + 1]
        self._read += len(whole)
        for line in whole.decode(errors="replace").splitlines():
            try:
                entry = json.loads(line)
            except ValueError:
                continue
            if entry.get("kind") in self.KINDS:
                place = {"n": len(self._entries), "played": entry.get("played", 0)}
                self._entries.append({**place, "kind": entry["kind"], "text": entry.get("text", "")})

    def latest(self, path: Path, count: int) -> list[dict]:
        self._catch_up(path)
        return self._entries[-count:]

    def before(self, path: Path, place: int | None, count: int) -> list[dict]:
        """The `count` entries that came just before the entry at `place` (the end without one), oldest first."""
        self._catch_up(path)
        end = len(self._entries) if place is None else max(0, min(place, len(self._entries)))
        return self._entries[max(0, end - count) : end]


class Dashboard:
    """Serves the state of the newest run to other devices; the harness itself only listens on this computer."""

    PAGE = Path(__file__).with_name("dashboard.html")

    def __init__(self, runs: Path, host: str, port: int, overlay: str = "http://127.0.0.1:47800/"):
        self.runs = runs
        self.overlay = overlay
        self._picture: bytes | None = None
        self._said = Said()
        dashboard = self

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                path, _, query = self.path.partition("?")
                if path == "/feed.json":
                    dashboard._send(self, "application/json", dashboard.feed())
                elif path == "/thoughts.json":
                    dashboard._send(self, "application/json", dashboard.older(urllib.parse.parse_qs(query)))
                elif path == "/picture.jpg":
                    dashboard._send(self, "image/jpeg", dashboard.picture())
                else:
                    dashboard._send(self, "text/html; charset=utf-8", Dashboard.PAGE.read_bytes())

            def log_message(self, *args):
                pass

        self._server = ThreadingHTTPServer((host, port), Handler)

    @staticmethod
    def _send(handler: BaseHTTPRequestHandler, kind: str, body: bytes | None) -> None:
        handler.send_response(200 if body is not None else 404)
        handler.send_header("Content-Type", kind)
        handler.send_header("Cache-Control", "no-store")
        handler.send_header("Content-Length", str(len(body or b"")))
        handler.end_headers()
        handler.wfile.write(body or b"")

    @property
    def address(self) -> str:
        host, port = self._server.server_address[:2]
        return f"http://{host}:{port}/"

    def _played(self) -> float:
        run = Run.latest(self.runs)
        try:
            return float(json.loads((run.home / "state.json").read_text()).get("played", 0.0))
        except (AttributeError, OSError, ValueError):
            return 0.0

    def _journal(self) -> Path | None:
        run = Run.latest(self.runs)
        return run.home / "journal.jsonl" if run else None

    def older(self, query: dict[str, list[str]]) -> bytes:
        """The thoughts and events before a place in the run, for the page's way back through it."""
        journal = self._journal()
        try:
            place = int(query["before"][0]) if "before" in query else None
            count = min(200, max(1, int(query.get("count", ["40"])[0])))
        except ValueError:
            place, count = None, 40
        entries = self._said.before(journal, place, count) if journal else []
        return json.dumps({"entries": entries}).encode()

    def feed(self) -> bytes:
        try:
            with urllib.request.urlopen(f"{self.overlay}feed.json", timeout=3) as reply:
                feed = json.loads(reply.read())
        except (OSError, ValueError):
            played = self._played()
            feed = {"state": "no run is going", "played": played, "total": played or 1, "vitals": None, "counts": {}}
        actions = [entry for entry in feed.get("entries", []) if entry.get("kind") == "action"]
        journal = self._journal()
        feed["entries"] = (self._said.latest(journal, 15) if journal else []) + actions[-1:]
        return json.dumps(feed).encode()

    def picture(self) -> bytes | None:
        """The newest picture of the time-lapse; the one before stays when the pictures have just become a clip."""
        run = Run.latest(self.runs)
        frames = sorted((run.home / "timelapse" / "frames").glob("[0-9]*.jpg")) if run else []
        try:
            self._picture = frames[-1].read_bytes()
        except (IndexError, OSError):
            pass
        return self._picture

    def serve(self) -> None:
        self._server.serve_forever()

    def finish(self) -> None:
        self._server.shutdown()
        self._server.server_close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(prog="python3 -m aiplays.dashboard", description="The run on a page for the phone.")
    parser.add_argument("--host", default="127.0.0.1", help="the address to listen on, such as this computer's Tailscale address")
    parser.add_argument("--port", type=int, default=47810)
    parser.add_argument("--runs", type=Path, default=ROOT / "runs", help="where runs are kept")
    parser.add_argument("--overlay", default="http://127.0.0.1:47800/", help="the harness's overlay page")
    options = parser.parse_args()
    dashboard = Dashboard(options.runs, options.host, options.port, options.overlay)
    print(f"dashboard: {dashboard.address}", flush=True)
    try:
        dashboard.serve()
    except KeyboardInterrupt:
        pass
