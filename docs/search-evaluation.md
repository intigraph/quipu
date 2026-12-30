# Judged search evaluation

Run `just search-eval test` for the offline CI subset. Five synthetic query classes
exercise the runner against captured responses with hand-calculated grades. These
are runner regression tests, **not** embedding quality or server performance tests.
No network, model download, or operational corpus is needed.

For retrieval measurements, restore a consistent database backup and its archived
packs into an isolated directory. Adjust restored pack paths, record that change,
and use the same model, tokenizer, embedding dimension, sequence length and search
configuration as the serving build. Bind the server to a literal loopback address.
The runner refuses remote origins and redirects. Do not forward its port to a live
service. Disable automatic writes/backfill and freeze the corpus for the run.

```sh
just search-eval run --suite golden.json \
  --endpoint http://127.0.0.1:3031 \
  --corpus-sha256 "${CORPUS_SHA256:?}" \
  --snapshot-at "${SNAPSHOT_AT:?}" --expected-sha "${SERVER_SHA:?}" \
  --output baseline.json
```

Use paths relative to the repository root or absolute paths in the isolated
directory. Set `CORPUS_SHA256` from the restored database, `SNAPSHOT_AT` to
the UTC backup time and `SERVER_SHA` to the expected clean build revision.
The runner checks the digest length (64 characters) and records the supplied
timestamp verbatim. It checks the revision and clean flag against `/version`
before evaluation and requires the same version response afterward.

The suite schema is illustrated in `tests/fixtures/search-eval/suite.json`.
Each query carries class, provenance, judgment rationale, and entity relevance
(grades 0–3). Optional `prefixes` expand response entity prefixes; optional query
`params` carry search settings without overriding query text or limit. Keep real
traffic, operational entity identifiers, judgments and raw responses in the
appropriate private evidence repository, never in a public fixture.

Freeze judgments **before** examining the baseline ranking. Record the assessor,
sampling method, source timestamp/session, relevant evidence and limitations.
A positive-only seed set is incomplete: its recall measures labeled positives,
not every relevant entity in the corpus. Unjudged hits score zero. Inspect both
positive misses and unjudged high-ranked candidates before treating a later
score improvement as general retrieval quality; version any revised judgments
and recompute every compared baseline. Do not tune on a claimed held-out set.

Reports retain ordered entities and scores, effective requests, suite/corpus
hashes, clean server identity, UTC time, per-query results, and class aggregates.
Metrics use exponential gain nDCG@10, positive-label recall@20, and reciprocal
rank truncated at 20 (MRR@20). Class/overall quality scores are macro averages.
The runner performs one unmeasured warmup per query and three timed repetitions
by default. Latency percentiles use nearest rank over all measured repetitions,
and include HTTP plus JSON parsing. They describe the isolated host, not live
production latency. HTTP errors, malformed responses, duplicate entities,
non-finite scores, changing versions and unstable ordered scores fail the run.

Use `--compare reference.json` to require identical requests, corpus, judgments,
and ordered entity/score pairs for an unchanged semantic regression arm. This
strict gate deliberately refuses a changed request: comparisons that introduce
new parameters such as `alpha=1` need a separately documented request equivalence
check before claiming semantic compatibility. Keep diagnostic comparisons across
corpus refreshes separate from regression gates.

## Context-admission replay

Ranking metrics do not measure the agent-facing context gate. A proposed change
to admission (`quipu-context/v1`) is measured offline with a judged replay
before it is served:

```sh
just search-eval admission /private/path/admission-suite.json
```

The suite (`schema: "quipu-admission-replay/v1"`) holds, per query, the search
`input`, the captured `/search` `response` with its diagnostic `results`, and
`relevance` grades (0–3) keyed by candidate entity. The replay re-runs the real
admission code for every variant over the same rows. Variants are which row
decides (the top row, as served, or the first passing row in the top 3, 5 or 20)
and the lexical subject rule (the first query term, as served, or term coverage alone).
Rows with a passing cosine need no term overlap in either variant.
A capture whose stored `context.reason` is a string that the served rule does
not reproduce is refused. The check runs only when `context.reason` is present
as a string: a capture without it, or with an edit elsewhere that leaves the
served decision unchanged, is not detected. Require `context.reason` in every
capture when replay fidelity matters; the check narrows, but cannot exclude,
stale or edited captures.

The report gives, per variant, queries admitted, the grade of the first
admitted row (query precision), row precision, recall over queries with any
relevant candidate, the queries gained and lost against the served rule, and
`first_admitted` per query so the judge can grade exactly the rows a decision
turns on. Unjudged admitted rows are counted separately and never assumed
relevant. Set `QUIPU_ADMISSION_REPORT` to also write the report to a file.
Captures contain operational text; keep them with other private evidence.

## Matched latency windows

`just search-eval latency windows.json` checks one synthetic pair of 24-hour
latency windows, `legacy` and `candidate`. It reads that file only and never
contacts a server or a metrics store. Run its tests with
`just search-eval latency-test`.

[The passing fixture](../tests/fixtures/latency-windows/matched.json) shows the
format. Each window lists 24 hours. An hour has its UTC `start`, the full
commit SHA that served it, the number of `requests` per class, and the
cumulative `buckets` counted within that hour. Bucket edges are the ones
`/metrics` exports. Legacy counts must already exclude neighborhood requests.
The check cannot verify that they do.

The check rejects a file when:

- an hour, a bucket or a whole window is missing, or an hour has zero samples
- a window is not exactly 24 consecutive hours
- the 48 hours do not all share one revision
- the same hour in the two windows has a different start or different request
  counts for any class. Counts must be equal, so load is matched too
- the p95 of any hour in either window is 1 s or more

Each hour is judged separately because a fast day can hide a slow hour. The
report also gives the p95 of the pooled day. Both are interpolated within a
bucket the way Prometheus does it, so they are estimates. Files with missing or
malformed hours get no p95 at all.

Hours must be consecutive but may start at any minute, as long as both windows
use the same starts. There is no minimum sample size: an hour with one request
passes. That is enough for synthetic files but too weak for real traffic.

The command exits 0 on pass, 1 on reject and 2 if the file is not readable
JSON. A pass says the check accepts that synthetic file. It is not evidence
about a running server and does not authorize shadow or canary traffic. Files
must be marked `"synthetic": true`. The marker is a declaration that the check
cannot verify.

## Paired agent controls

Run `just search-eval agents` on a clean checkout. This opt-in Rust test uses
in-memory ROOT stores and the existing search and context admission code.
No search feature is enabled by the harness outside the test. To retain local
JSONL, pipe stdout through `grep '^{' > runs.jsonl` with shell pipefail enabled.
Keep only aggregate results in published reports.

The frozen [synthetic fixtures](../tests/fixtures/agent-search/) use separate
projects. Development uses architecture in April. Shipping in August was used once for the
[frozen comparison](paired-neighborhood-trials.md). Use fresh projects for
future evaluation.
The recipe computes SHA-256 for all three fixtures and checks them against
the byte-for-byte copies in `tests/fixtures/agent-search/frozen-v1/`.
Keep that snapshot unchanged. The default run works in source archives
and shallow clones. To compare against a different reference, set
`AGENT_SEARCH_REV` to a locally available Git revision containing all three
fixtures. A missing reference or a single changed byte fails the run.
Record the reference and printed hashes before tuning. The runner never
parses or scores the holdout. Anyone with repository
access can read the synthetic data. Keep actual blind test data elsewhere.

Fact arrays contain proof ID, subject, predicate, object (an @ prefix marks
a reference), optional inclusive start and exclusive end dates in UTC.
Task arrays contain ID, query, valid date, exact answer, required proof IDs
and optional second query. Null means explicit abstention. The focused
follow-up has a supplied hypothesis and is scored separately from the original
question. The policy task fixes the deployment date as input. Each reader
materializes the valid slice before indexing, so this measures retrieval on
that slice and does not test historical index implementation. The two schema
axioms travel as proof attachments for replacement decisions.

Each task runs global keyword, cosine and hybrid (RRF k=60, alpha=0.5) at
limit 20 in alternating order. The deterministic term vector and extractive
reader are offline controls. Only admitted subjects supply proof packets.
The reader follows the replacement, deployment or handoff predicates. A cost
goal cannot substitute for a measured change. A win requires the exact answer
and every required citation from delivered valid evidence, or abstention on
the negative task. Partial coverage and budget violations score zero.
A broken search contract aborts the experiment.

Pair rows by task, reader and round within a frozen run. Inspect ranked IDs,
admitted IDs, reasons and proof IDs separately. Two synchronized readers use
independent stores, one warmup and five measured rounds. Repeats measure
timing and are not independent judgments. Warm nearest-rank p95 covers
per-call input construction through proof serialization. Each UTF-8 byte
of compact JSON (context, reason and full proofs) counts as one token under
the offline byte tokenizer. Repeated packets are charged again.

### Workload freeze

[Limits v2](../tests/fixtures/agent-search/limits-v2.json) fixes two concurrent
readers, at most two calls per task and 2,000 tokens **per call** including
proofs. The existing byte count above is named `compact-json-utf8-byte/v1`.
Unused tokens cannot transfer between calls. Warm p95 must be at most
1,000 ms for MCP `quipu_search` and the st and cy context readers. The
individual 1,000 ms deadline also remains in force. A late call fails its
task and sets `within_budget` to false even if `warm_p95_met` is true.

The original synthetic keyword, semantic and hybrid p95 measurements were
1.925, 2.696 and 4.033 ms respectively. These are baseline observations.
Certification awaits the first live warm measurement after flag enablement.

The v1 workload's 2,000 tokens covered the entire task. Default development
runs reuse its warmup and repeat counts only. For legacy replay only, supply
`AGENT_SEARCH_TRACE` and `AGENT_SEARCH_TRACE_SHA256` with a local redacted
sessions file and its independent checksum. This retains maximum session
overlap (1–32) and minimum allowances capped at the old task limits.
Check `token_scope` before comparing reports.

### Global development sweep

Run the development grid alone with
`cargo test --lib agent_search_tests::tuning::development_grid -- --ignored --nocapture`.
It checks the v1 development and workload snapshots, ignores external trace
settings and prints aggregates. The broader `just search-eval agents`
recipe also runs this grid.

Cross alpha 0.25, 0.5 and 0.75 with RRF k 10, 30 and 60 or weighted
normalization (k unused), branch depth 2×, 4× and 8×, top 5, 10 and 20
and one or two calls. Only one task supplies a follow-up. Compare all 216
settings with the three original controls at default depth 10×. Reverse
the order each round. Full proofs are required by the extractive reader.

For the four answerable tasks, average binary nDCG over the returned list
and recall over admitted subjects. Count unique subjects of required facts,
excluding attached schema axioms, and keep first occurrence in call order.
Supported success still requires the axioms. The table counts ten trials
per task (two readers × five rounds), with total charged bytes across all
five tasks and nearest-rank warm p95 and maximum per call in milliseconds.

| Global setting | Answerable | Abstain | nDCG | Recall | Calls | Bytes | p95 / max ms |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Keyword | 10/40 | 10/10 | .125 | .250 | 60 | 18,970 | 1.217 / 1.295 |
| Semantic | 10/40 | 10/10 | .714 | .375 | 60 | 20,830 | 1.378 / 2.285 |
| Hybrid baseline | 10/40 | 10/10 | .714 | .375 | 60 | 23,900 | 2.551 / 3.477 |
| Weighted, top 10, two calls | 10/40 | 10/10 | .714 | .375 | 60 | 23,400 | 3.496 / 3.626 |
| Weighted, top 20, two calls | 10/40 | 10/10 | .714 | .375 | 60 | 23,400 | 3.416 / 3.778 |
| Weighted, top 10, one call | 0/40 | 10/10 | .714 | .125 | 50 | 10,780 | 3.325 / 3.352 |

Keep the hybrid baseline. All 108 two-call settings tied its supported
success. All 108 one-call settings lost the only supported answer while
preserving abstention. Every setting met the synthetic limits. The weighted
examples use alpha 0.5 and depth 2×. Depths 4× and 8× tied both two-call
examples on quality and cost. Saving 500 bytes across 50 trials came with
higher observed p95. One small project with repeated timings cannot establish
a general advantage.

These development measurements cover global retrieval only. See the
[paired neighborhood trials](paired-neighborhood-trials.md) for the separate
strict comparison, development grid and single holdout result.
