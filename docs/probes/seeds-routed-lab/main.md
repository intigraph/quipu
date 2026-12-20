# Exact-main Seeds isolation qualification

The final disposable lab brief passes at Quipu
`3a4717b47e68522e03b99540c283001b645e0958` with Seeds 0.33.0 at
`e6c9ace61e207f6c29d2e6b150bc92abfe91ced4`. Both were built from these
exact sources, with Quipu `full` and Seeds `native,shacl`, locked dependencies,
and debug profiles. No production configuration or application source changed.

[results.json](results.json) contains raw commands, replies, binary and probe
identities, all samples, publication replies, readbacks and preflight evidence.
The run began on 2026-12-03 at 05:08 UTC. Before starting, `pgrep -a cargo`
returned exit 1 with empty output and the lab volume had 100 GiB available.
The same process check was empty after completion. This task ran no build or
validation alongside the probe. Other shared-host workloads were not controlled.
Temporary servers and stores were removed by the harness.

| Check | Result |
| --- | --- |
| Exact Quipu and Seeds pins | PASS |
| Create IDs, revisions, update, stale CAS, show, list, close | PASS |
| Claim races | PASS: one exit 0 and one exit 4 on each server |
| Dependency add/remove and readiness decisions | PASS |
| Comments and parent join | PASS: identical nonempty comments; six facts each |
| Seeds search | PASS: byte-identical client stdout |
| Substring contract | PASS: 20/20 each, identical JSON bodies and v6 headers |
| Routed history contract | PASS: exit 2, `history_unsupported_routed`; legacy exit 0 |
| Unavailable owner | PASS: 503 `incomplete-read` |
| Unauthorized graph / unbounded GRAPH | PASS: 403 / 400 |
| Timed pair and publication ratio | PASS |
| History parity | NOT RUN: the brief requires the explicit routed refusal |
| Full batch/provenance ordering and crash/replay proof | NOT RUN |
| Production rollout | NOT RUN |

Each arm published 20,000 synthetic ROOT facts and started 20 concurrent item
updates inside its publication interval. Both publications returned HTTP 200,
count 20,000, and both subsequent ROOT readbacks counted 20,000 facts.

| Arm | Idle p50/p95 s | Loaded p50/p95 s | Successes | ROOT publish s | Updates finished during publish |
| --- | --- | --- | --- | --- | --- |
| Legacy | 0.239 / 0.267 | 98.362 / 98.371 | 20/20 | 97.190 | 0/20 |
| Routed | 0.388 / 0.447 | 5.013 / 5.482 | 20/20 | 103.448 | 20/20 |

Routed publication took 1.064386 times legacy, below the 1.25 limit. Routed
loaded p95 was 5.57% of legacy p95, and every routed update completed before
publication ended. The legacy publication exceeded the required 30 seconds.
This single isolated pair qualifies the stated lab thresholds; it does not
establish production capacity or a general latency distribution.

## Reproduce and verify

Use the existing `acceptance.py` command in the [probe README](README.md) with
the exact pins above, after finishing both builds and recording the disk and
process preflight. Do not run validation concurrently with timing. Record the
preflight under `preflight` and the final Cargo observation under
`postflight_cargo` in the result file. Physical binary paths in this artifact
are normalized to `$BIN` and `$SEEDS_BIN`; the lab store is `$LAB`.

```sh
just --command python3 docs/probes/seeds-routed-lab/verify_main.py
just --command python3 docs/probes/seeds-routed-lab/verify_current.py
just --command python3 -m unittest discover \
  -s docs/probes/seeds-routed-lab -p 'test_*.py'
```

`verify_main.py` reads the adjacent committed `results.json` regardless of
the harness's `--output` argument. To check a local run with the same pins,
put its completed file in a separate directory as `results.json` and run
from `docs/probes/seeds-routed-lab` with that directory as the argument.

```sh
python3 -c 'import sys, pathlib, verify_main; verify_main.verify(pathlib.Path(sys.argv[1]))' /path/to/run
```

The pre-fix matrix is retained in [matrix-baseline.json](matrix-baseline.json);
its verifier still checks the earlier failed timing evidence independently.
