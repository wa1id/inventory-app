"""A stand-in for POST /api/v1/system/backup-reports, for the local stack test.

Checks each report against the contract the platform area implements
(bearer agent token, JSON body with exactly these fields) and answers 204,
or 401/404/422 like the real endpoint would. Every accepted report is
appended to /out/reports.jsonl so the test can read them back.

    SINK_TOKEN   the agent token thuis-backup must send
"""

import datetime
import http.server
import json
import os

PATH = "/api/v1/system/backup-reports"
JOBS = {"dump", "predump", "offsite", "check", "restore_test"}
FIELDS = {"job", "status", "started_at", "finished_at", "bytes", "snapshot", "message"}
TOKEN = os.environ["SINK_TOKEN"]
OUT = "/out/reports.jsonl"


def problems(report):
    found = []
    if not isinstance(report, dict):
        return ["not an object"]
    if set(report) != FIELDS:
        found.append(f"fields {sorted(report)} != {sorted(FIELDS)}")
    if report.get("job") not in JOBS:
        found.append(f"job {report.get('job')!r}")
    if report.get("status") not in {"ok", "failed"}:
        found.append(f"status {report.get('status')!r}")
    for key in ("started_at", "finished_at"):
        value = report.get(key)
        if not isinstance(value, str) or not value.endswith("Z"):
            found.append(f"{key} {value!r} is not RFC 3339 UTC")
            continue
        try:
            datetime.datetime.fromisoformat(value.replace("Z", "+00:00"))
        except ValueError:
            found.append(f"{key} {value!r} does not parse")
    if report.get("bytes") is not None and not (
        isinstance(report["bytes"], int) and report["bytes"] >= 0
    ):
        found.append(f"bytes {report.get('bytes')!r}")
    for key in ("snapshot", "message"):
        if report.get(key) is not None and not isinstance(report[key], str):
            found.append(f"{key} {report.get(key)!r}")
    return found


class Handler(http.server.BaseHTTPRequestHandler):
    def answer(self, code, text=""):
        self.send_response(code)
        self.send_header("Content-Length", str(len(text)))
        self.end_headers()
        if text:
            self.wfile.write(text.encode())

    def do_POST(self):
        if self.path != PATH:
            return self.answer(404)
        if self.headers.get("Authorization") != f"Bearer {TOKEN}":
            return self.answer(401)
        if self.headers.get("Content-Type") != "application/json":
            return self.answer(415)
        length = int(self.headers.get("Content-Length", "0"))
        try:
            report = json.loads(self.rfile.read(length))
        except ValueError:
            return self.answer(422, "not JSON")
        found = problems(report)
        if found:
            print("REJECTED", json.dumps(report), "; ".join(found), flush=True)
            return self.answer(422, "; ".join(found))
        print("ACCEPTED", json.dumps(report), flush=True)
        with open(OUT, "a", encoding="utf-8") as out:
            out.write(json.dumps(report) + "\n")
        return self.answer(204)

    def log_message(self, *args):
        pass


http.server.ThreadingHTTPServer(("0.0.0.0", 8080), Handler).serve_forever()
