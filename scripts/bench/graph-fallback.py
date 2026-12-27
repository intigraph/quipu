"""Measure what one commit costs an all-graph keyword search under eight cores.

calibrate BINARY DIR  size the generated store on undisturbed searches only
run DIR               run the frozen comparison
report DIR            render saved samples and a bounded conclusion
"""

import hashlib
import json
import math
import os
import statistics
import subprocess
import sys
import time
from pathlib import Path

GRAPHS, SLOTS, TURNS = 195, 16, 6
# PROBE_COMMIT_EVERY: never, before the first attachment, and every 16 of them.
CASES = {"none": 0, "one": 1, "repeated": 16}
TARGET_MS = (150, 250)
SIZES = [12_000, 48_000, 120_000, 240_000, 480_000]
START_LOAD, STOP_LOAD = 8, 12


def host():
    load = float(Path("/proc/loadavg").read_text().split()[1])
    building = False
    for comm in Path("/proc").glob("[0-9]*/comm"):
        try:
            building |= comm.read_text().strip() in {"rustc", "cargo"}
        except OSError:
            continue  # The process ended between listing and reading.
    return load, building


def admit(limit, state=host):
    load, building = state()
    if load >= limit or building:
        raise SystemExit(f"host is busy: load5 {load}, Rust build running: {building}")


def digest(binary):
    return hashlib.sha256(Path(binary).read_bytes()).hexdigest()


def batch(binary, case, root):
    env = dict(os.environ, PROBE_GRAPHS=str(GRAPHS), PROBE_SLOTS=str(SLOTS),
               PROBE_ROOT=str(root), PROBE_COMMIT_EVERY=str(CASES[case]))
    start = time.monotonic()
    output = subprocess.check_output(
        [binary, "graph_fallback_quota_probe", "--ignored", "--nocapture"],
        env=env, text=True)
    rows = [json.loads(line.split("SAMPLE ", 1)[1])
            for line in output.splitlines() if "SAMPLE " in line]
    check(case, rows)
    return rows, time.monotonic() - start


def full(row):
    return row.get("partial") is False and row.get("counts") == {"complete": GRAPHS}


def check(case, rows):
    """Refuse a batch that did not test what its name says."""
    if [r["cache"] for r in rows] != ["cold"] + ["warm"] * 5:
        raise ValueError(f"missing samples for {case}")
    for row in rows:
        if row["quota"] != "800000 100000":
            raise ValueError("wrong quota")
        if row.get("bounded"):
            raise ValueError("the store exceeds the ranking bound")
        scans = [row[k] for k in ("commits", "attached", "independent", "shared")]
        if case == "none" and not (full(row) and scans == [0, GRAPHS, 0, 1]):
            raise ValueError(f"the control did not share one complete scan: {scans}")
        if case == "one" and row["commits"] != 1 or case == "repeated" and row["commits"] < 1:
            raise ValueError(f"wrong commit count for {case}: {row['commits']}")


def choose(measure):
    """First size whose undisturbed warm median lands in the target window."""
    tried = []

    def attempt(root):
        ms, seconds = measure(root)
        tried.append(dict(root=root, warm_median_ms=ms))
        return ms, dict(root=root, warm_median_ms=ms, batch_seconds=seconds, tried=tried)

    low = 0
    for high in SIZES:
        ms, chosen = attempt(high)
        if ms >= TARGET_MS[0]:
            break
        low = high
    for _ in range(5):
        if TARGET_MS[0] <= ms <= TARGET_MS[1]:
            return chosen
        if ms < TARGET_MS[0] and low == SIZES[-1]:
            break
        middle = (low + high) // 2
        ms, chosen = attempt(middle)
        if ms < TARGET_MS[0]:
            low = middle
        else:
            high = middle
    if TARGET_MS[0] <= ms <= TARGET_MS[1]:
        return chosen
    raise SystemExit(f"no store size reaches {TARGET_MS} ms: {tried}")


def calibrate(binary, out):
    admit(START_LOAD)

    def measure(root):
        admit(STOP_LOAD)
        rows, seconds = batch(binary, "none", root)
        return statistics.median(r["ms"] for r in rows[1:]), seconds

    chosen = choose(measure)
    chosen.update(binary=str(Path(binary).resolve()), sha256=digest(binary))
    out.mkdir(parents=True, exist_ok=True)
    # Exclusive: a size cannot be replaced after an exposure has been seen.
    with (out / "calibration.json").open("x") as stream:
        json.dump(chosen, stream, indent=1)
    # An exposed search can add its three-second budget to each of six samples.
    worst = TURNS * len(CASES) * (chosen["batch_seconds"] + 6 * 3)
    print(json.dumps(chosen, indent=1))
    print(f"estimate: at most {worst / 60:.0f} min for {TURNS * len(CASES)} batches")


def schedule():
    names = list(CASES)
    for turn in range(TURNS):
        shift = turn % len(names)
        order = names[shift:] + names[:shift]
        yield from (order if turn < len(names) else reversed(order))


def run(out):
    frozen = json.loads((out / "calibration.json").read_text())
    if digest(frozen["binary"]) != frozen["sha256"]:
        raise SystemExit("the binary changed after calibration")
    admit(START_LOAD)
    with (out / "samples.jsonl").open("x") as log:
        for case in schedule():
            admit(STOP_LOAD)
            rows, _ = batch(frozen["binary"], case, frozen["root"])
            print(json.dumps(dict(case=case, rows=rows)), file=log, flush=True)


def quantiles(values):
    values = sorted(values)
    return "/".join(f"{values[math.ceil(q * len(values)) - 1]:.1f}" for q in (.5, .95, 1))


def report(entries):
    samples = {case: [] for case in CASES}
    for entry in entries:
        check(entry["case"], entry["rows"])
        samples[entry["case"]].extend(entry["rows"])
    for case, rows in samples.items():
        if len(rows) != TURNS * 6:
            raise ValueError(f"incomplete run, inconclusive: {case} has {len(rows)} samples")
    reference = samples["none"][0]["results"]
    print("| Commits | Cache | N | ms p50/p95/max | Keyword ms p50/p95/max | CPU s | Throttled s "
          "| Refused | Independent | Shared | Graphs complete/timeout/other | Failed | Same results |")
    print("|" + "---|" * 13)
    for case, every in samples.items():
        for cache in ("cold", "warm"):
            rows = [r for r in every if r["cache"] == cache]
            counts = [r.get("counts", {}) for r in rows]
            total = [sum(c.get(k, 0) for c in counts) for k in ("complete", "timeout")]
            other = sum(sum(c.values()) for c in counts) - sum(total)
            complete = [r for r in rows if full(r)]
            same = ("none complete" if not complete else
                    "yes" if all(r["results"] == reference for r in complete) else "NO")
            print("| " + " | ".join(map(str, [
                case, cache, len(rows), quantiles([r["ms"] for r in rows]),
                quantiles([r["keyword_ms"] for r in rows]),
                f"{sum(r['cpu'][0] for r in rows) / 1e6:.2f}",
                f"{sum(r['cpu'][3] for r in rows) / 1e6:.2f}",
                sum(r["eligible"] - r["attached"] for r in rows),
                sum(r["independent"] for r in rows), sum(r["shared"] for r in rows),
                "/".join(map(str, [*total, other])),
                sum(not full(r) for r in rows), same])) + " |")
    failed = sum(not full(r) for r in samples["one"])
    print()
    if failed:
        print(f"Timing reproduced: {failed} of {len(samples['one'])} one-commit searches lost "
              "coverage and no control did. This shows the mechanism can cause such a failure. "
              "It does not prove that it caused a particular production failure.")
    else:
        print("Timing NOT reproduced: every one-commit search kept full coverage. "
              "Do not attribute the production failures to this mechanism.")


def main(args):
    if len(args) == 3 and args[0] == "calibrate":
        calibrate(args[1], Path(args[2]))
    elif len(args) == 2 and args[0] in {"run", "report"}:
        out = Path(args[1])
        if args[0] == "run":
            run(out)
        with (out / "samples.jsonl").open() as stream:
            report(map(json.loads, stream))
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
