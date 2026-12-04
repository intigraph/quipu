#!/usr/bin/env python3
"""Run the pinned timed pair through a loopback-only query capture proxy."""
import argparse
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import sqlite3
import sys
import threading
import time
import urllib.error
import urllib.request


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--probe-dir", type=Path, required=True)
    parser.add_argument("--capture-output", type=Path, required=True)
    args, remaining = parser.parse_known_args()
    sys.path.insert(0, str(args.probe_dir.resolve()))
    import acceptance
    from probe import Lab

    records, proxies, threads = [], [], []
    start_server = Lab.start

    def start(lab, name, config, db):
        upstream = start_server(lab, name, config, db)
        active = threading.Event()

        def cut():
            with closing(sqlite3.connect(f"file:{db}?mode=ro", uri=True)) as conn:
                conn.execute("BEGIN")
                return {"store_id": conn.execute("SELECT store_id FROM store_identity WHERE id=1").fetchone()[0],
                        "log_epoch": conn.execute("SELECT epoch FROM log_epoch WHERE id=1").fetchone()[0],
                        "local_tx": conn.execute("SELECT COALESCE(MAX(id),0) FROM transactions").fetchone()[0]}

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                request = urllib.request.Request(upstream + self.path,
                    headers={key: value for key, value in self.headers.items()
                             if key.lower() not in ("host", "connection")})
                try:
                    response = urllib.request.urlopen(request, timeout=900)
                except urllib.error.HTTPError as error:
                    response = error
                with response:
                    answer = response.read()
                    self.send_response(response.status)
                    self.send_header("Content-Type", response.headers.get("Content-Type", "application/json"))
                self.send_header("Content-Length", str(len(answer)))
                self.end_headers()
                self.wfile.write(answer)

            def do_POST(self):
                payload = self.rfile.read(int(self.headers["Content-Length"]))
                body = json.loads(payload) if "application/json" in self.headers.get("Content-Type", "") else {}
                publication = self.path == "/knot" and "urn:publish:0>" in body.get("turtle", "")
                if publication:
                    active.set()
                row = None
                if self.path == "/query" and active.is_set():
                    row = {"server": name, "query": body, "root_cut": cut(), "utc": time.time()}
                request = urllib.request.Request(upstream + self.path, payload,
                    {key: value for key, value in self.headers.items()
                     if key.lower() not in ("host", "content-length", "connection")})
                try:
                    try:
                        response = urllib.request.urlopen(request, timeout=900)
                    except urllib.error.HTTPError as error:
                        response = error
                    with response:
                        answer, status = response.read(), response.status
                        headers = dict(response.headers)
                    if row is not None:
                        result = json.loads(answer)
                        row.update(status=status, response={key: result[key] for key in ("count", "error", "outcome") if key in result})
                        records.append(row)
                    self.send_response(status)
                    for key, value in headers.items():
                        if key.lower() not in ("transfer-encoding", "content-length", "connection"):
                            self.send_header(key, value)
                    self.send_header("Content-Length", str(len(answer)))
                    self.end_headers()
                    self.wfile.write(answer)
                finally:
                    if publication:
                        active.clear()

        proxy = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=proxy.serve_forever, daemon=True)
        proxies.append(proxy)
        threads.append(thread)
        thread.start()
        return f"http://127.0.0.1:{proxy.server_port}"

    Lab.start = start
    sys.argv = ["acceptance.py", *remaining]
    try:
        return acceptance.main()
    finally:
        for proxy in proxies:
            proxy.shutdown()
            proxy.server_close()
        for thread in threads:
            thread.join()
        args.capture_output.write_text(json.dumps(records, indent=2) + "\n")


if __name__ == "__main__":
    raise SystemExit(main())
