import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Callable


class Overlay:
    """A local web page for the recording: the AI's thoughts, the blockhead's state and the clock."""

    PAGE = Path(__file__).with_name("overlay.html")

    def __init__(self, port: int, feed: Callable[[], dict]):
        overlay = self

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                if self.path.split("?")[0] == "/feed.json":
                    overlay._send(self, "application/json", json.dumps(feed()).encode())
                else:
                    overlay._send(self, "text/html; charset=utf-8", Overlay.PAGE.read_bytes())

            def log_message(self, *args):
                pass

        self._server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)

    @staticmethod
    def _send(handler: BaseHTTPRequestHandler, kind: str, body: bytes) -> None:
        handler.send_response(200)
        handler.send_header("Content-Type", kind)
        handler.send_header("Cache-Control", "no-store")
        handler.send_header("Content-Length", str(len(body)))
        handler.end_headers()
        handler.wfile.write(body)

    @property
    def address(self) -> str:
        return f"http://127.0.0.1:{self._server.server_address[1]}/"

    def start(self) -> None:
        self._thread.start()

    def finish(self) -> None:
        self._server.shutdown()
        self._server.server_close()
