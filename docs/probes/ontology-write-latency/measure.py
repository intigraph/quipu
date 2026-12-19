"""Scratch-store measurement: max write latency during /ontology derivation.
Usage: measure.py <mode> <port> <ontology.ttl>
  mode: inline | deferred (POST /ontology load) or materialize (the scheduled action)
Writes only to the scratch server at 127.0.0.1:<port>."""
import json, sys, threading, time, urllib.request
mode, port = sys.argv[1], int(sys.argv[2])
base = f"http://127.0.0.1:{port}"
def post(path, body, timeout=900):
    req = urllib.request.Request(base + path, json.dumps(body).encode(), {"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read())
ONT = open(sys.argv[3]).read()
stop = threading.Event(); lat = []
def writer():
    i = 0
    while not stop.is_set():
        t = time.monotonic()
        post("/knot", {"turtle": f"<urn:w:{mode}:{i}> <urn:tick> \"{i}\" ."})
        lat.append(time.monotonic() - t); i += 1
        time.sleep(0.02)
th = threading.Thread(target=writer); th.start(); time.sleep(1.0)
pre = len(lat)
t0 = time.monotonic()
if mode == "materialize":
    res = post("/ontology", {"action": "materialize"})
else:
    res = post("/ontology", {"action": "load", "name": "scratch", "turtle": ONT, "materialize": mode})
dur = time.monotonic() - t0
time.sleep(0.5); stop.set(); th.join()
during = lat[pre:]
summary = {k: res.get(k) for k in ("action", "complete", "elapsed_ms", "applied_proposals", "max_writer_batch_micros")}
mat = res.get("materialized") or {}
print(json.dumps({"mode": mode, "call_s": round(dur, 2), "writes_during": len(during),
  "max_write_s": round(max(during), 3), "p50_write_s": round(sorted(during)[len(during)//2], 4),
  "total_inferred": mat.get("total"), "resp": summary, "materialization": res.get("materialization")}))
