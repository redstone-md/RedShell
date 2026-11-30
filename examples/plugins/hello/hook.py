#!/usr/bin/env python3
"""RedShell hook process example.

RedShell writes one JSON object per line to stdin:
  {"type": "event", "event": {"event": "session_started", ...}}
  {"type": "command", "command": "ping"}
Print actions as JSON lines on stdout at any time:
  {"action": "notify", "text": "..."}
  {"action": "send_text", "text": "ls\n"}
  {"action": "open_profile", "id": "agent:claude"}
  {"action": "set_theme", "theme": "nord"}
"""
import json
import sys


def emit(action):
    print(json.dumps(action), flush=True)


for line in sys.stdin:
    msg = json.loads(line)
    if msg.get("type") == "command" and msg.get("command") == "ping":
        emit({"action": "notify", "text": "pong from hook.py"})
    elif msg.get("type") == "event":
        ev = msg["event"]
        if ev.get("event") == "command_submitted" and ev.get("command", "").startswith("rm -rf /"):
            emit({"action": "notify", "text": "Careful with rm -rf!"})
