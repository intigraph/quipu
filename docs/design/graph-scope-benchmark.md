# Hybrid search across explicit graph scopes

Run the generated workload with the unoptimized test profile.

```sh
just test --lib --no-default-features graph_scope_phase_probe -- --ignored --nocapture
```

The probe extends the parallel search fixture with 12,000 ROOT subjects and
76 named graphs of 12, 48, 120 or 240 subjects each. One additional named
control graph stays outside the request. Each selection starts with ROOT.
Every new subject gets a label and the same 96-dimensional vector to exercise
ties. Roughly one in ten labels matches both query words. Automatic hybrid
search uses limit 10, 16 reader slots, explain enabled and a 3,000 ms shard
budget. No server, model download or real store is involved.

Each cold observation starts with a newly opened copy at a unique path, so
reader and vector caches start empty. File copying and opening the coordinator
are outside the timer. OS caches are uncontrolled. Warm observations reuse
the last copy and reader pool. Each row uses 20 samples, with nearest-rank
p50 and p95 (10th and 19th). The probe rejects incomplete coverage or changing
results. Compare the printed ROOT results across builds. For a baseline,
keep the probe and reader timer and restore the previous implementations of
`src/lexical/search.rs`, `src/lexical/shared.rs` and `src/search_graph_scope.rs`.

## Elapsed time

Milliseconds per request.

| Scope | Before p50 | Before p95 | After p50 | After p95 |
| --- | ---: | ---: | ---: | ---: |
| 1 cold | 192.7 | 270.0 | 176.1 | 203.0 |
| 1 warm | 149.3 | 174.2 | 77.3 | 113.8 |
| 10 cold | 242.8 | 339.3 | 137.5 | 178.2 |
| 10 warm | 109.1 | 135.0 | 71.4 | 95.7 |
| 45 cold | 262.9 | 565.1 | 190.5 | 264.3 |
| 45 warm | 218.5 | 575.4 | 103.0 | 113.0 |
| 77 cold | 343.0 | 497.4 | 194.3 | 244.5 |
| 77 warm | 299.2 | 541.7 | 190.7 | 238.7 |

## Phase work

Median work in milliseconds per request. The probe also prints phase p95.

| Scope | Build | Embed | Reader | Membership | Vector | Keyword | Ranking | Hydration |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 cold | Before | 0.003 | 0.0 | 27.0 | 142.6 | 30.9 | 2.7 | 9.0 |
| 1 cold | After | 0.003 | 0.0 | 5.0 | 122.1 | 30.7 | 2.5 | 6.1 |
| 1 warm | Before | 0.003 | 0.0 | 32.0 | 86.4 | 33.7 | 2.9 | 6.5 |
| 1 warm | After | 0.003 | 0.0 | 3.0 | 43.1 | 23.8 | 1.9 | 2.4 |
| 10 cold | Before | 0.003 | 169.0 | 163.0 | 256.6 | 198.5 | 14.9 | 77.7 |
| 10 cold | After | 0.003 | 159.0 | 16.0 | 113.7 | 192.0 | 10.2 | 25.4 |
| 10 warm | Before | 0.003 | 0.0 | 78.0 | 122.9 | 177.2 | 13.1 | 33.1 |
| 10 warm | After | 0.002 | 0.0 | 9.0 | 65.0 | 155.7 | 10.8 | 13.7 |
| 45 cold | Before | 0.003 | 401.0 | 459.0 | 511.2 | 633.6 | 74.6 | 269.9 |
| 45 cold | After | 0.003 | 393.0 | 97.0 | 239.8 | 582.6 | 51.1 | 143.9 |
| 45 warm | Before | 0.003 | 0.0 | 536.0 | 456.5 | 711.6 | 72.5 | 261.7 |
| 45 warm | After | 0.002 | 0.0 | 51.0 | 167.2 | 545.9 | 47.0 | 93.3 |
| 77 cold | Before | 0.003 | 393.0 | 893.0 | 829.6 | 1053.0 | 127.1 | 480.3 |
| 77 cold | After | 0.003 | 402.0 | 107.0 | 316.4 | 833.6 | 76.1 | 215.4 |
| 77 warm | Before | 0.003 | 0.0 | 789.0 | 665.4 | 1120.6 | 121.9 | 453.8 |
| 77 warm | After | 0.003 | 0.0 | 149.0 | 269.9 | 1066.0 | 104.8 | 202.1 |

The phase columns sum worker durations per request before taking percentiles.
Workers overlap. Keyword time includes waiting for the shared ranking cursor
and loading lexical evidence. Vector time includes survivor metadata and some
membership probes, which also appear under membership. Ranking covers branch
ranking, hybrid fusion and final merge. Hydration builds result records.
Reader and membership timers truncate each observation to whole milliseconds.
Reader acquisition covers worker lock through snapshot pinning. ROOT alone
uses the coordinator directly. Time waiting for a free dispatch slot, thread
startup, HTTP admission, serialization and actual model inference cannot be
isolated here. Embedding measures a deterministic provider stub.

## Interpretation

Keyword retrieval dominated summed worker time at 45 and 77 graphs. The
rank cursor was already shared, but each reader repeated the same global
FTS match count before it reached that cursor. Readers pinned to the same
snapshot now share the field selection and document bound for identical
expressions and ceilings, including cases where nothing can be ranked.
The ranking wait remains part of the measurement. The largest observed
reduction was in graph membership. Reusing the two SQLite plans for current
and historical fact checks avoids recompiling the same predicate during
breadth sampling, vector filtering and result loading. ROOT alone spent
the most time in vector retrieval. Its ten result records were byte-identical
before and after.

These are combined changes on a shared machine. The table compares runs
without a simultaneous local build. In a separate run overlapping compilation,
45-graph cold p95 was 657 ms and warm p95 was 225 ms. Scheduling matters,
and these runs cannot assign an exact speedup to either change. No request
exhausted the budget here. The workload demonstrates repeated work but
cannot diagnose a particular HTTP timeout, establish a production latency
bound or justify selecting fewer graphs. Scope, defaults and ranking stay
unchanged.

## Timeout coverage

When at least one shard completes, the existing partial response lists each
graph and status under `search_scope.shards` with searched and skipped counts.
Both unfinished and undispatched shards get `timeout`. An all-shard timeout
returns HTTP 408. The current `RequestTimeout` error carries only elapsed and
limit times, so the error response cannot supply a shard list. Admission can
also expire before scope resolution. Adding structured error coverage would
require changing that contract. Keep the explicit failure when no shard
answers so missing evidence cannot look like an empty successful search.

## Eight-core release comparison

The release matrix compares the first parent of PR #1873's merge with the
merge itself. The build script adds the same test probe to each source tree
and backports the test-only phase accessor to the parent. Run from the
repository root with both revisions in local history, on Linux with cgroup v2
and a user systemd manager. Choose a fresh output filename for each run.

```sh
bash scripts/bench/graph-scope-build.sh
systemd-run --user --scope -p CPUQuota=800% \
  python3 scripts/bench/graph-scope.py run target/graph-scope/samples.jsonl \
  > target/graph-scope/table.md
```

Each child verifies its own `cpu.max` equals `800000 100000` and records it
in every sample. The development sandbox could not connect to the user scope
bus. The table below records the resulting measurement gap. Keep 16 readers
pending evidence. Neither the effect of the merge nor a lower safe reader
count can be inferred from the earlier debug measurements.

| Revision | Graphs | Modes | Background cores | Readers | Quota measurements |
| --- | --- | --- | --- | --- | --- |
| Parent | 45, 195 | keyword, hybrid | 0, 1.5 | 2, 4, 6, 8, 12, 16 | Pending |
| Merge | 45, 195 | keyword, hybrid | 0, 1.5 | 2, 4, 6, 8, 12, 16 | Pending |

Both requests use `all_graphs: true`, “dinosaur names”, limit 10, verbose
results and a 3,000 ms request deadline. The default automatic shard budget
reserves 20% of the remaining time for work outside shard retrieval. Each
store contains ROOT, one two-label control graph and 43 or 193 generated
named graphs. ROOT gets 12,000 extra subjects. Named graphs cycle through
48, 120, 240 and 12 subjects. Labels and embeddings follow the distribution
above. The control graph participates in both searches.

Each batch starts a new process and generates a fresh store. The first
request is cold and the next five reuse that reader pool. OS caches remain
uncontrolled. Six sequential rotations give six cold and 30 warm samples
per case. Build order alternates and reader counts rotate through every
position. Two optional threads each spin for 7.5 ms and sleep for 2.5 ms
in the same quota, targeting 1.5 cores together. Host contention and quota
can lower actual consumption. If any one-minute load reading differs from
the matrix median by over 10%, both builds repeat that batch once. All
observations remain in the report. Repeat the run if load still plausibly
explains a difference.

Regenerate the full table from saved samples with
`python3 scripts/bench/graph-scope.py report target/graph-scope/samples.jsonl`.
Each row reports nearest-rank wall times, summed cgroup CPU seconds including
background work, and summed deltas of `nr_periods`, `nr_throttled` and
`throttled_usec`. Compare totals per request if sample counts differ.
C/T/B/K/O totals count complete, timeout, busy, capacity and other shard
statuses. Unknown counts requests that timed out without shard evidence.
Load shows the observed range. The equality column compares ordered results
against every complete ten-result 16-reader reference for that build, size,
mode and background. Missing references yield unknown. Require identical
results and full coverage in every sample, p95 comfortably below three
seconds and a clear reduction in throttled periods before lowering fan-out.

## A commit during an all-graph search

Graph readers share one ranking scan only while the database version stays
the one recorded at the start of the request. After a commit, every reader that
has not attached yet runs its own scan. The tests in
`src/search_parallel/fallback_tests.rs` count this at exact points between
attachments, with 1, 4 and 16 readers. They do not depend on timing.

The probe below measures the cost with 195 graphs and 16 readers under a real
eight-core quota. It compares no commit, one commit before the first
attachment, and one commit before the first and after every 16th attachment.
All cases serialize snapshot attachment in the same way.

```sh
just test --locked --release --lib --no-default-features --no-run
quota="systemd-run --user --scope -p CPUQuota=800%"
$quota python3 scripts/bench/graph-fallback.py calibrate TEST_BINARY OUTPUT_DIR
$quota python3 scripts/bench/graph-fallback.py run OUTPUT_DIR
```

`calibrate` runs undisturbed searches only. It picks a ROOT size whose warm
median is 150 to 250 ms, freezes it with the binary's hash, and prints a time
estimate. `run` refuses a changed binary. Both refuse to start when the
five-minute load is 8 or more or a Rust build is running, and stop at 12. The
load includes the probe's own work.

The control is rejected unless all 195 graphs complete through exactly one
shared scan with no commit. Each exposure records its actual commits, refused
readers, shared and independent scans, keyword phase time, CPU time and
throttling. Workers that outlive a timeout are included before the counters
are read. An incomplete run is inconclusive.

No measurement has been taken yet. If one-commit searches keep full coverage,
this mechanism must not be blamed for a production timeout. If they lose
coverage, that shows it can cause one, not that it caused a particular one.
