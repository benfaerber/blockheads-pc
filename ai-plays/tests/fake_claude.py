#!/usr/bin/env python3
"""Stands in for the claude program: records how it was called and prints a canned stream."""
import json
import os
import sys
import time

record = os.environ["FAKE_CLAUDE_RECORD"]
mode = os.environ.get("FAKE_CLAUDE_MODE", "plays")
calls = sum(1 for _ in open(record)) if os.path.exists(record) else 0
with open(record, "a") as out:
    out.write(json.dumps({"argv": sys.argv[1:], "prompt": sys.stdin.read(), "claudecode": os.environ.get("CLAUDECODE")}) + "\n")


def say(event):
    print(json.dumps(event), flush=True)


say({"type": "system", "subtype": "init", "session_id": "session-1"})
if mode == "quits":
    sys.exit(3)
if mode == "hangs":
    time.sleep(60)
if mode == "fails":
    say({"type": "result", "subtype": "error_during_execution", "is_error": True, "result": "usage limit reached"})
    sys.exit(1)
say({"type": "assistant", "message": {"content": [
    {"type": "text", "text": "I will walk to the tree."},
    {"type": "tool_use", "id": "t1", "name": "mcp__blockheads__go", "input": {"x": 10, "y": 20, "wait_seconds": 30}},
]}})
say({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": "queued"}]}]}})
print("not json", flush=True)
say({"type": "result", "subtype": "success", "is_error": False, "result": "done", "total_cost_usd": 0.25 * (calls + 1)})
