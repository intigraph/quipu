# Isolated ROOT publish comparison

PR #1452's review requested an isolated rerun because its earlier routed
publication overlapped native validation. This synthetic loopback lab run on
2026-12-03 completed after both builds ended, with no build or validation job
running alongside the probe in this task. Other host workloads were not
controlled. No production configuration or data was changed.

## Original PR head

- Quipu: `734a80e6200ca8fda71d1102b87d3cf2a9a92a31`, debug, `full` features.
- Seeds: `e6c9ace61e207f6c29d2e6b150bc92abfe91ced4`, debug, `native,shacl`.
- Upstream probe: `d8e1f384fa937fced6d68d1a6272172b255677e1`, from #1451.
- Exact binary and probe-file SHA-256 hashes, commands, replies and all raw
  samples: [timed evidence](root-isolated-baseline.json).
- Initial vocabulary query, observed committed ROOT coordinates and HTTP
  outcomes: [capture evidence](root-isolated-baseline-capture.json).

| Mode | ROOT publish s | Update successes | Update p50 s | Update p95 s | Finished during publish |
| --- | ---: | ---: | ---: | ---: | ---: |
| Legacy | 88.985170 | 20/20 | 90.557620 | 90.809448 | 0/20 |
| Routed | 106.678586 | 20/20 | 5.924287 | 6.587376 | 20/20 |

All 20 updates started during their respective publication. Both publications
returned 200 and both readbacks contained 20,000 facts. The unavailable-owner
control still returned 503 `incomplete-read`. Routed publication was 1.198836
times legacy, within the review's 1.25 limit. This single pair passes the
requested threshold; it does not establish a general performance distribution.
The earlier 393 s run does not reproduce here. The review made exponential
backoff conditional on failing this isolated comparison, so retry timing is
unchanged. Retry classification now shares exact diagnostics with the capture
producers rather than accepting any message with a matching suffix.

## Reproduce

Copy `acceptance.py`, `probe.py`, `matrix.py` and `witness.py` from the upstream
probe pin into a private directory. Build both source pins first, then stop
builds and validation before running:

```sh
just --command python3 docs/probes/seeds-routed-lab/root_capture.py \
  --probe-dir PRIVATE_PROBE --capture-output capture.json \
  --binaries PRIVATE_QUIPU_BIN --seeds-client PRIVATE_SEEDS_BIN/sd \
  --seeds-sha e6c9ace61e207f6c29d2e6b150bc92abfe91ced4 \
  --quipu-sha 734a80e6200ca8fda71d1102b87d3cf2a9a92a31 \
  --output timed.json
```
