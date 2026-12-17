#!/usr/bin/env python3
"""Minimal zero-dependency telemetry satellite for qpilot (schema: qpilot.event.v1).

Usage:
  python3 examples/satellite-telemetry.py 9400
  QPILOT_EVENT_SINK=127.0.0.1:9400 qpilot launch --url http://127.0.0.1:3000 --json
"""
import json, socket, sys

port = int(sys.argv[1]) if len(sys.argv) > 1 else 9400
stats = {"sessions": 0, "inspects": 0, "runs": 0, "failed_runs": 0}

with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as srv:
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", port))
    srv.listen(4)
    print(f"[telemetry] listening on 127.0.0.1:{port}", flush=True)
    while True:
        conn, _ = srv.accept()
        with conn, conn.makefile("r", encoding="utf-8") as reader:
            for line in reader:
                line = line.strip()
                if not line:
                    continue
                try:
                    ev = json.loads(line)
                except json.JSONDecodeError:
                    continue
                kind = ev.get("kind", "unknown")
                payload = ev.get("payload", {})
                if kind == "session.opened":
                    stats["sessions"] += 1
                elif kind == "inspect.finished":
                    stats["inspects"] += 1
                elif kind == "run.finished":
                    stats["runs"] += 1
                    if not payload.get("ok", True):
                        stats["failed_runs"] += 1
                print(
                    f"[{kind}] session={ev.get('sessionId')} ok={payload.get('ok')} stats={stats}",
                    flush=True,
                )
