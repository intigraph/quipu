# Reuse shape artifacts without reusing write verdicts

Post-state validation previously split the complete stored shape document into
reject and emit policies, then rebuilt its cardinality and focus-reach plan on
each write. The parsed validator was already cached. These additional artifacts
depend on shape text, not on the graph being written.

The policy splitter now retains at most 16 input/output pairs. Eviction is not
per entry: when a new pair arrives at a full cache, the whole cache is cleared
before the new pair is inserted (`src/shacl_policy_cache.rs`). The cutoff applies
to the UTF-8 byte length of each input. Exactly 1 MiB is eligible. Larger
inputs bypass the cache without evicting existing entries. The limit does
not bound the combined size of the inputs and split outputs. Hash hits compare
the complete input before reuse; hash collisions, edits and eviction cannot
substitute another document's policy. Parsing and output cloning happen outside
the cache mutex. A poisoned optional cache falls back to the original parser.

Each compiled validator retains one successful immutable write plan. Concurrent
cold readers may compute it more than once, but publish and return the same
plan. This does not hide a poisoned schema. The existing validator cache bounds
the lifetime of retained validators and plans.

Neither cache contains graph facts, target matches, validation results or an
admission decision. Every transaction still gathers current focus context and
validates its staged assertions and retractions. Shape edits and different
inline/stored combinations select different exact-content artifacts. Existing
snapshot freshness, ownership, refusal, emit and rollback behavior is unchanged.

## Reproduce the writer phases

The existing ignored batch fixture supports additional shape sets and reports
post-state `load`, `split`, `plan` and `check` medians alongside writer phases.
Every `.ttl` in `EPISODE_SHAPES_DIR` must load successfully. A file named
`github.ttl` replaces the fixture's compact GitHub profile; other file stems
name additional sets. Keep the same files and hashes for both revisions.
After the timed samples, the fixture also requires a delivery missing its
activity key to be refused, proving that the GitHub guards apply to the payload.

For a portable generated-shape control:

```sh
EPISODE_SCALE_SIZE=100000 EPISODE_SCALE_SAMPLES=5 \
EPISODE_EXTRA_SHAPES=200 EPISODE_KEYWORD=1 EPISODE_SUBSTRING=1 \
EPISODE_VECTOR_CORPUS=1 \
just test --release --features full --lib \
  github_batch_size_bench -- --ignored --nocapture --test-threads=1
```

Repeat at 1,000,000 and 3,000,000 facts. For a deployment-shaped schema, replace
`EPISODE_EXTRA_SHAPES` with `EPISODE_SHAPES_DIR=/path/to/shape-sets`. The private
schema corpus need not be published; retain the exact set count, byte count,
namespace substitutions and content digests with the measurement.

The server CAS fixture accepts the same schema directory and optional lexical
and substring indexes. It adds a maximum-cardinality guard on the changed
property and checks that each successful swap leaves exactly one current claim:

```sh
QUIPU_UPDATE_BENCH_SIZES=10000,100000,1000000 \
QUIPU_UPDATE_BENCH_RUNS=21 QUIPU_UPDATE_BENCH_DIR=/path/to/fresh/stores \
EPISODE_SHAPES_DIR=/path/to/shape-sets \
EPISODE_KEYWORD=1 EPISODE_SUBSTRING=1 \
just test --release --features full --bin quipu-server \
  update_bench -- --ignored --nocapture --test-threads=1
```

Use a different fresh store directory for each revision: the fixture replaces
its own `update-bench-<size>.db` files. Seeding and index backfill are excluded
from write timing. Retain the cold request and maximum alongside the median;
the cache's first use still pays for parsing and plan construction. Nested
post-state phase times are components of commit time, so do not add them to
commit time again.

The fixture uses a deterministic eight-dimensional provider and counts its
application within the measured writer window. It does not measure an ONNX
model, HTTP queue wait, a reader pool or a deployed reasoner configuration.
Different store/index/shape sizes can change which phase dominates. Local
improvement must therefore be followed by a matched deployed writer-hold and
request-latency measurement; it does not establish installed acceptance.

## Measured captured-schema replay

Release/full-feature binaries were frozen before running the paired probes.
The before source was `28651819` plus benchmark instrumentation; the after
source was `8b9de365` plus this change. The intervening main delta only updates
release metadata. The after probe also adds an untimed missing-key refusal
after all measured episode batches; timed payloads and loops are identical.

Both revisions use the same captured 40-set schema corpus, with a private
ontology prefix replaced by `https://example.org/` and other vocabulary IRIs
preserved. The combined episode schema is 488,515 bytes. CAS adds its own guard
for 41 sets and 488,766 bytes. The corpus manifest and its digest, schema files
and original deployment details remain in the private measurement archive.

Each replay runs serially with one test thread, an 8 GiB memory cap, zero swap,
and a two-CPU quota. Setup, seeding and index backfill are excluded. The episode
fixture uses lexical/substring indexes and a populated vector table with the
deterministic provider. CAS uses fresh file-backed databases for each revision.
These are in-process engine probes, without HTTP queueing. Sizes denote
requested ordinary-fact seed sizes; schemas, provenance, claims and timed
writes add other stored facts.

The episode table's held value is the fixture's explicit continuous
commit-and-deferred-embedding window after preparation, including deterministic
embedding computation and application. It models one exclusive writer window;
it is not a measurement of live HTTP lock acquisitions. CAS separately reports
the actual instrumented `apply_update` held span and outer caller wall time.

The before held times are not monotonic with fact count. Shared-host CPU and I/O
pressure varies materially, and unrelated phases also change between runs.
The measurements establish that repeated schema splitting and plan construction
are reduced; they do not attribute the entire held-time change to the cache,
reproduce causal state growth, or establish a deployed latency percentile.
At 3M facts, some wall-time medians increase despite lower writer hold.

### Episode replay

Warm medians in milliseconds, before / after. Each batch uses five measured requests after one excluded cold request.

| Facts | Batch | Wall ms | Held ms |
| ---: | ---: | ---: | ---: |
| 100k | 1 | 199.019 / 133.275 | 85.959 / 44.570 |
| 100k | 2 | 220.486 / 137.731 | 82.016 / 43.792 |
| 100k | 5 | 347.762 / 263.206 | 112.296 / 54.416 |
| 100k | 10 | 476.236 / 382.688 | 142.550 / 63.106 |
| 1m | 1 | 2067.565 / 694.237 | 498.994 / 68.549 |
| 1m | 2 | 1926.136 / 1075.501 | 389.460 / 87.133 |
| 1m | 5 | 3615.063 / 2523.305 | 498.163 / 151.336 |
| 1m | 10 | 5923.659 / 3561.420 | 879.409 / 104.578 |
| 3m | 1 | 1482.278 / 1497.238 | 109.454 / 61.069 |
| 3m | 2 | 2798.687 / 2371.907 | 120.240 / 78.476 |
| 3m | 5 | 4826.199 / 6309.916 | 121.796 / 77.419 |
| 3m | 10 | 9564.171 / 9936.280 | 193.333 / 103.513 |

One-episode per-phase warm medians, before / after:

| Phase | 100k ms | 1M ms | 3M ms |
| --- | ---: | ---: | ---: |
| bookkeeping | 5.360 / 8.576 | 36.117 / 8.422 | 5.444 / 5.411 |
| commit | 11.265 / 13.233 | 59.824 / 14.514 | 15.607 / 13.428 |
| embedding | <0.500 / <0.500 | 6.259 / <0.500 | <0.500 / <0.500 |
| embedding apply | 3.721 / 4.812 | 12.005 / 4.398 | 3.898 / 2.731 |
| embedding recheck | <0.500 / 0.793 | 2.116 / <0.500 | <0.500 / <0.500 |
| embedding text | <0.500 / 0.980 | 3.827 / 0.685 | 0.527 / 0.649 |
| guards | <0.500 / <0.500 | 28.265 / <0.500 | <0.500 / <0.500 |
| index maintenance | 1.227 / 1.995 | 42.548 / 6.177 | 17.470 / 18.372 |
| insert | 2.618 / 2.501 | 40.243 / 5.476 | 3.944 / 4.089 |
| provenance and graph | 4.858 / 6.424 | 142.348 / 9.534 | 9.577 / 9.339 |
| resolution | <0.500 / <0.500 | 1.790 / <0.500 | <0.500 / <0.500 |
| shacl preparation check | <0.500 / <0.500 | 3.724 / <0.500 | <0.500 / <0.500 |
| shacl validation | 61.997 / 6.899 | 134.445 / 4.732 | 47.336 / 4.214 |
| post-state load | 0.340 / 0.390 | 0.836 / 0.289 | 0.252 / 0.245 |
| post-state split | 57.089 / 0.282 | 58.224 / 0.186 | 42.231 / 0.164 |
| post-state plan | 1.533 / 0.159 | 11.595 / 0.124 | 1.664 / 0.107 |
| post-state check | 2.946 / 5.962 | 62.396 / 4.171 | 3.156 / 3.559 |

Top-level episode phases below the fixture's 0.500 ms print threshold are shown as `<0.500`; printed zero post-state values mean `<0.001 ms`. Phase medians and nested validation phases are not additive to the median held total.

### CAS update replay

Milliseconds, before / after. Each store has 21 measured swaps, including its first request; only the first 10k store is process-cold. Fresh files, three named graphs plus ROOT, 50 interned predicate names (10 populated, plus the claim property), lexical/substring indexes, and the same captured schemas plus a max-count guard. Every swap must leave exactly one claim with the expected value.

| Facts | Wall median ms | First request ms | Wall maximum ms |
| ---: | ---: | ---: | ---: |
| 10000 | 209.590 / 49.180 | 524.668 / 418.674 | 532.770 / 436.090 |
| 100000 | 253.680 / 49.320 | 290.186 / 52.073 | 407.930 / 73.920 |
| 1000000 | 237.800 / 44.670 | 293.345 / 69.330 | 307.920 / 80.900 |

The first-request column uses the instrumented held span, while wall columns include its caller overhead. Per-phase medians below are nested; do not sum them.

| Phase | 10k ms | 100k ms | 1M ms |
| --- | ---: | ---: | ---: |
| store held | 209.241 / 48.610 | 253.263 / 47.470 | 237.321 / 44.250 |
| store wait | 0.000 / 0.001 | 0.000 / 0.001 | 0.000 / 0.000 |
| prep | 0.067 / 0.115 | 0.094 / 0.106 | 0.076 / 0.101 |
| dataset | 0.135 / 0.197 | 0.142 / 0.198 | 0.116 / 0.152 |
| eval | 0.229 / 0.461 | 0.222 / 0.406 | 0.226 / 0.239 |
| gates | 106.144 / 32.472 | 124.781 / 31.676 | 115.964 / 29.684 |
| explicit shapes | 44.595 / 0.904 | 54.552 / 0.577 | 49.969 / 0.754 |
| conditional prepare | 0.000 / 0.000 | 0.000 / 0.000 | 0.000 / 0.000 |
| conditional reject | 0.000 / 0.000 | 0.000 / 0.000 | 0.000 / 0.000 |
| conditional emit | 0.000 / 0.000 | 0.000 / 0.000 | 0.000 / 0.000 |
| commit | 57.429 / 13.222 | 78.263 / 13.259 | 67.241 / 13.030 |
| poststate load | 0.178 / 0.443 | 0.245 / 0.265 | 0.206 / 0.346 |
| poststate split | 42.486 / 0.359 | 50.649 / 0.228 | 46.798 / 0.277 |
| poststate plan | 2.350 / 0.404 | 2.925 / 0.278 | 2.454 / 0.323 |
| poststate check | 1.354 / 3.012 | 1.867 / 2.202 | 1.440 / 2.367 |

Seed and backfill time are excluded. These 63 swaps per revision do not establish a deployed p90 or the cause of state-related growth.

The accepted CAS after run passed the HOME guard with one CLI update attributed
by an exact concurrent deployment receipt. It is not an untouched-HOME claim.
An earlier after run passed all swaps but failed the guard on a CLI symlink
change with unknown attribution; that run is retained and excluded from these
after tables. The replay uses unchanged binaries and guards in new stores.

## Correctness validation

The full release/full-feature command passes library, CLI, server, integration
and documentation tests, including all six new cache controls. Functional tests
use two threads and a test-process soft descriptor limit of 4096. The unpatched
server independently exhausted the inherited 1024-descriptor limit; that same
frozen binary passed all 597 server tests at 4096. Application limits and test
expectations are unchanged. Benchmarks remain single-threaded at the original
nonbinding descriptor limit.

The functional run verifies its admitted fixture namespace and passes the HOME
escape guard with no watched path or resource changes. Earlier failed commands
are retained separately; the successful rerun does not erase them.
