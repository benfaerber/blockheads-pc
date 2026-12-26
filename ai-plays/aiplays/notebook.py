import json
import sys
from pathlib import Path


class Notebook:
    """What the player wants to remember when its own memory of the session is gone."""

    LIMIT = 6000

    def __init__(self, path: Path):
        self.path = path

    def read(self) -> str:
        return self.path.read_text() if self.path.exists() else ""

    def write(self, text: str) -> str:
        kept = text[: self.LIMIT]
        self.path.write_text(kept)
        cut = len(text) - len(kept)
        return f"saved {len(kept)} characters" + (f"; the last {cut} did not fit and were dropped" if cut else "")


class NotebookServer:
    """The notebook as MCP tools on stdin/stdout."""

    TOOLS = [
        {
            "name": "read_notes",
            "description": "Read your notebook.",
            "inputSchema": {"type": "object", "properties": {}},
        },
        {
            "name": "write_notes",
            "description": f"Replace your notebook with this text (at most {Notebook.LIMIT} characters). "
            "It is what you start from when your memory of the session has been shortened or lost.",
            "inputSchema": {
                "type": "object",
                "properties": {"text": {"type": "string", "description": "The whole notebook."}},
                "required": ["text"],
            },
        },
    ]

    def __init__(self, notebook: Notebook):
        self.notebook = notebook

    def _call(self, params: dict) -> dict:
        name = params.get("name")
        if name == "read_notes":
            text = self.notebook.read() or "(the notebook is empty)"
        elif name == "write_notes":
            text = self.notebook.write(str(params.get("arguments", {}).get("text", "")))
        else:
            return {"content": [{"type": "text", "text": f"unknown tool {name}"}], "isError": True}
        return {"content": [{"type": "text", "text": text}]}

    def _result(self, method: str, params: dict) -> dict | None:
        if method == "initialize":
            return {
                "protocolVersion": params.get("protocolVersion", "2024-11-05"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "notebook", "version": "1"},
            }
        if method == "tools/list":
            return {"tools": self.TOOLS}
        if method == "tools/call":
            return self._call(params)
        if method == "ping":
            return {}
        return None

    def answer(self, request: dict) -> dict | None:
        if "id" not in request:
            return None
        result = self._result(str(request.get("method")), request.get("params") or {})
        if result is None:
            error = {"code": -32601, "message": f"unknown method {request.get('method')}"}
            return {"jsonrpc": "2.0", "id": request["id"], "error": error}
        return {"jsonrpc": "2.0", "id": request["id"], "result": result}

    def serve(self, lines, out) -> None:
        for line in lines:
            try:
                request = json.loads(line)
            except ValueError:
                continue
            reply = self.answer(request) if isinstance(request, dict) else None
            if reply is not None:
                out.write(json.dumps(reply) + "\n")
                out.flush()


if __name__ == "__main__":
    NotebookServer(Notebook(Path(sys.argv[1]))).serve(sys.stdin, sys.stdout)
