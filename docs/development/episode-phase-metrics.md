# Episode request phase metrics

`quipu_episode_phase_seconds{client,phase}` partitions the HTTP duration of
`/episode`. Each completion emits one observation for each of 26 fixed
phases, including zero for skipped work. The client uses the existing
normalization and 32-client budget (including the reserved `other` overflow).
Payload names, graph IRIs and entity IDs never become metric labels.

The request and phase clocks share both endpoints. This includes middleware
refusals, JSON errors, no-ops and cancellations. A rejection before handler
entry stays in `request_read`. When cancellation interrupts a writer window,
the partial hold counts as `bookkeeping`. Detached work after HTTP completion
cannot add another sample. Completed writer windows, including reacquisitions,
retain their exclusive nested breakdown. Standalone writer benchmarks still
measure only their explicit writer windows.

| Phase | Work measured |
| --- | --- |
| `request_read` | Inbound middleware, authentication, body extraction and setup before the first admission |
| `admission_wait` | Reader and writer permits and blocking queue through dispatch or rejection |
| `reader_preparation` | Reader snapshot, admission options, shape listing, vocabulary gate and generation read outside the reader sub-phases |
| `reader_acquire` | Waiting for a pooled reader connection that other reads hold |
| `reader_sync` | Syncing the pooled reader's frozen attachments |
| `reader_label_index` | Loading the resolution label index on the reader, including a cache miss scan |
| `reader_vector_match` | Query embedding and the batched vector search on the reader |
| `reader_matching` | Per-node label candidate scoring and recorded non-identity lookups on the reader |
| `reader_shacl` | Prepared SHACL admission on the reader, before writer admission |
| `writer_lock_wait` | Waiting for the writer mutex across initial and deferred acquisitions |
| `deferred_embedding` | Deferred work outside writer windows, including provider inference |
| `response` | Continuation handoffs, result annotation, serialization and outbound middleware through HTTP completion |
| `resolution` | Resolution index loading, query embedding, vector search and commit-time revalidation, excluding nested near-duplicate work |
| `near_duplicate` | Label candidate scoring, recorded non-identity lookups and strict new-entity adjudication |
| `shacl_validation` | Episode preflight and staged post-state SHACL gates, including context gathering |
| `shacl_preparation_check` | Writer-side comparison of prepared payload, configuration and snapshot evidence; excludes fallback evaluation |
| `insert` | Source-claim deduplication, assertion/retraction rows and SQLite's automatic index updates |
| `index_maintenance` | Lexical refresh, resolution label-cache maintenance and read-model maintenance |
| `provenance_and_graph` | Episode parsing/rendering, idempotency and presence checks, description/label reconciliation and graph registration, excluding nested phases |
| `commit` | Savepoint release/rollback and scoped outer commit; includes any SQLite commit/fsync performed there |
| `guards` | Transaction staging and governance guards, excluding nested insert/SHACL/commit work |
| `embedding` | Remaining embedding bookkeeping and any non-deferred automatic inference, excluding the text/recheck/apply subphases |
| `embedding_text` | Candidate entity text construction and comparison with the current vector text during collection |
| `embedding_recheck` | Current entity text reconstruction and graph ownership checks before applying deferred vectors |
| `embedding_apply` | Vector retirement and persistence, including named-search bookkeeping |
| `bookkeeping` | Remaining writer-window work, including authorization, telemetry, callbacks and audit processing outside the named scopes |

The six `reader_*` sub-phases partition the former `reader_preparation`
total. Sum all seven when comparing with older processes. They run only on
the pooled reader before writer admission, so single-phase writer resolution
reports zero for them and keeps its time in `resolution` and
`near_duplicate`. A large `reader_acquire` means the episode waited behind
other reads for a connection, not that its own preparation was slow.

The categories describe code scopes, not individual SQL opcodes. SQLite index
work during inserts stays in `insert`; fsync cannot be separated from commit
without a lower-level profiler. Reentrant work is charged to its innermost
phase. Timer and registry overhead is small but is not a performance fix.
The embedding subphases partition the former `embedding` total. Sum all four
embedding phases when comparing with older processes. Unlocked HTTP provider
inference contributes to none of them; inline library inference remains in
`embedding`. The subphases do not move computation or change vector ownership.

Replace `<host:port>` with the scrape target for one instance. Each phase
count includes skipped work, so the mean below includes zeroes. For
example, if one of ten attempts spends 100 ms in a phase and the rest
skip it, the mean is 10 ms per attempt.

Mean seconds per attempted episode, by phase, for a selected caller:

```promql
sum by (phase) (rate(quipu_episode_phase_seconds_sum{instance="<host:port>",client="github-ingress"}[10m]))
/
sum by (phase) (rate(quipu_episode_phase_seconds_count{instance="<host:port>",client="github-ingress"}[10m]))
```

Handler seconds consumed per second, by phase:

```promql
sum by (phase) (rate(quipu_episode_phase_seconds_sum{instance="<host:port>",client="github-ingress"}[10m]))
```

The phase histogram shares the existing duration bucket edges (5 ms through
30 s, then `+Inf`). To verify coverage, select one instance running the
instrumented build for the full hour and use the same scrape and time
filters for both metrics. The ratio should be between 0.95 and 1.05.

```promql
sum(increase(quipu_episode_phase_seconds_sum{instance="<host:port>"}[1h]))
/
sum(increase(quipu_http_request_duration_seconds_sum{instance="<host:port>",endpoint="/episode"}[1h]))
```

Check that the instance completed requests during the hour. With zero
accumulated HTTP duration the ratio is undefined. Including other
instances can mask missing observations on one build.

Compare HTTP p95 against an equivalent baseline hour with similar load and
request mix. Use the same histogram buckets and quantile estimator.

```promql
histogram_quantile(0.95,
  sum by (le) (rate(quipu_http_request_duration_seconds_bucket{instance="<host:port>",endpoint="/episode"}[1h])))
```

For a writer-only comparison with older builds, select the writer-window
phases explicitly rather than excluding rows by position. The first twelve rows
of the table (`request_read` through `response`, including the reader
sub-phases, writer lock wait and deferred embedding) are outside the writer
window:

```promql
sum by (phase) (rate(quipu_episode_phase_seconds_sum{instance="<host:port>",
  phase=~"resolution|near_duplicate|shacl_validation|shacl_preparation_check|insert|index_maintenance|provenance_and_graph|commit|guards|embedding|embedding_text|embedding_recheck|embedding_apply|bookkeeping"}[10m]))
```

Counts now include attempts that never reached the writer.

This instrumentation leaves admission, authorization, validation and commit
ordering unchanged. Local tests establish timing scope and bounded exposition.
After normal deployment, use the live phase breakdown to select the dominant
cost. HTTP latency under two seconds and proportional writer-hold reduction
remain separate acceptance checks for the subsequent optimization.

Store-context SHACL repair selects only `rdf:type` for referenced nodes and
the required predicates for property repair. These indexed reads bind the
entity, predicate and selected graph before materializing facts, so unrelated
provenance on a reused repository or workflow run does not enter repair.
The selected reference and property datasets, current-assertion filtering and
validation rules are unchanged. A SQLite work-budget regression covers a hot
subject with 10,000 unrelated assertions and checks graph isolation.
Episode label and description history also use the graph/entity/predicate
index explicitly; ordering by transaction must not select a store-wide
transaction-index scan when SQLite has no statistics.

## Snapshot SHACL preparation

Eligible non-strict episodes prepare their SHACL admission on the pooled
reader, in the same main-file snapshot as resolution. The prepared plan owns
the exact generated Turtle and request timestamp. Commit preserves that
timestamp and applies the result only after writer authorization and the
ordinary payload checks. Refusal audit and queued emit/debt effects remain
on the writer, and idempotent re-ingestion still validates.

Reuse requires equal store identity, log epoch, transaction head, namespace,
shape-set contents, validation mode, destination and payload. Any mismatch
discards the result and evaluates once under the writer using the original
request deadline. Reader evaluation errors also fall back, preserving the
writer's original error and audit behavior. Attached stores use writer-side SHACL until cross-file
freshness can be established. Strict, scoped, unavailable-reader and failed
attachment-sync paths retain their existing fallback behavior.

This moves the existing pure admission check, not the final transaction's
post-state guards. Staged assertions, retractions and snapshot replacement
still pass those guards atomically. Embedding text preparation remains under
the writer; the subphases above measure its remaining costs. No writer-time
or delivery-wall improvement is claimed without a matched workload.

Resolution runs in that same pinned snapshot. The label cache serves its
resident generation there when the main database has no pending write
(SQLite transaction state `NONE` or `READ`); the cache key is read inside the
snapshot, so a newer generation published by another writer is never served
to an older snapshot. A transaction with a pending write still scans. Before
this, every prepared delivery counted as `scan_in_transaction` and re-read
every current `rdfs:label`.

A description revision moves each superseded comment to the episode whose
`prov:wasGeneratedBy` assertion shares its transaction. That lookup filters
the transaction inside the `(e, a, v, tx)` primary key. It no longer
materializes the subject's whole attribution history, which grows by one row
per delivery on a reused workflow run.

Matched 3,000,000-fact, 50-warm-delivery release run (`shacl` feature, no
embedding provider, same host, same command):

| | total | writer | `provenance_and_graph` |
| --- | --- | --- | --- |
| before | 121.0 s | 27.8 s | 19.9 s |
| after | 55.0 s | 7.1 s | 0.7 s |

Most of the remaining time is in-memory resolution (about 1 s per delivery)
plus `index_maintenance` (5.6 s for the batch).
See [shared-prefix resolution](resolution-prefix.md) for the subsequent matcher optimization.

## Offline delivery reproduction

Run the small payload and histogram controls with:

```sh
just test --no-default-features --features shacl --lib github_
```

Run the explicit disk-backed scale probe with:

```sh
just test --no-default-features --features shacl --lib github_delivery_scale -- --ignored --nocapture
```

`EPISODE_SCALE_SIZE` selects the synthetic historical fact count (default:
3,000,000). The fixture uses a separate named GitHub graph and an already-known
repository. Each delivery has two nodes (activity and workflow run) and three
edges. Repository metadata is omitted, matching a producer that has already
successfully asserted it. The workflow run is reused across deliveries; both
it and the repository have `size / 20` prior provenance references. Remaining
historical rows are activity labels. Assertions verify the subject remains in
the named graph and does not leak into ROOT.

Resolution preparation runs outside the timed writer window. Each commit
contributes one sample to every existing phase histogram; `github_phase` lines
print differences of histogram sums for that delivery, in seconds. Sample zero
is a cold write; the summary averages the following 50 deliveries. Set
`EPISODE_SCALE_SAMPLES` to select a different positive batch size. The
`github_batch` line reports total delivery time, writer time and throughput;
`github_batch_phase` lines sum each exclusive phase over the same warm batch.
SQL statements taking at least 5 ms are also printed to narrow a dominant phase.

For a repeatable 50-record latency gate, set
`EPISODE_SCALE_BUDGET_SECONDS=60`. The test fails unless the sum of the measured
delivery durations is strictly below that budget. Fixture construction, initial
index preparation, the cold delivery and diagnostic output are excluded. This
is synchronous library processing time, not a spool drain wall-clock metric.

This probe creates only a temporary synthetic store. It neither opens nor
modifies a production database. It uses the library's two-phase continuation,
with an explicit writer window, rather than HTTP admission and lock contention.
It has SHACL validation and cached label resolution enabled, but no embedding
provider, vector corpus, production policy set or deferred inference. SQL
profiling and a debug build add overhead. Its phase ranking is evidence about
this fixture; confirming the live cause requires the deployed histogram or an
authorized, representative store copy with matching configuration.

## Durable commits per delivery

The store opens SQLite in WAL mode with the default `synchronous=FULL`, so
every commit outside an explicit transaction syncs the WAL while the writer
is held. Three parts of an ordinary (unscoped) episode ran outside one:

- Payload parsing interned each new IRI (activity, workflow run, episode
  activity) as its own commit, inside `provenance_and_graph`.
- Automatic embedding collection retired each superseded vector as its own
  commit after the fact savepoint was released.
- Deferred embedding application wrote each named-search marker and vector
  as separate commits, two per entity, inside `embedding_apply`.

Each of these now runs in one savepoint. Term allocation is released before
the fact transaction starts, so the transaction, its post-state SHACL gate and
its post-commit hooks still begin in autocommit, and label-cache maintenance
is unchanged. A refused or failed payload rolls back the terms it interned and
clears the memoized term lookups. An unscoped episode now makes a constant
number of durable commits (four in the regression fixture) whatever its node
count, instead of growing with it (7 for one delivery, 43 for ten, before).
Scoped requests already ran inside one outer transaction and are unchanged.

### Batch-size benchmark

```sh
just test --release --no-default-features --features shacl --lib github_batch_size_bench -- --ignored --nocapture
```

The probe extends the disk-backed GitHub fixture with deferred automatic
embedding (a deterministic eight-dimension provider) and commits warm episodes
of 1, 2, 5 and 10 deliveries. Each delivery keeps its own activity and run and
references the shared repository. It prints median end-to-end and
writer-held seconds per episode and the non-trivial phases. Options:
`EPISODE_SCALE_SIZE` (default 300,000 historical facts),
`EPISODE_SCALE_SAMPLES` (default 10), `EPISODE_EXTRA_SHAPES=N` (load N
unrelated node shapes), `EPISODE_VECTOR_CORPUS=1` (one current vector per
term), `EPISODE_ANALYZE=1` (planner statistics) and `EPISODE_SQL_PROFILE=1`
(aggregate statement time).

Same host, 300,000 facts, release build, medians of 8 warm episodes:

| batch | writer before | writer after | end-to-end before | end-to-end after |
| --- | --- | --- | --- | --- |
| 1 | 84 ms | 39 ms | 176 ms | 123 ms |
| 2 | 141 ms | 45 ms | 314 ms | 213 ms |
| 5 | 328 ms | 63 ms | 952 ms | 603 ms |
| 10 | 779 ms | 59 ms | 2,069 ms | 903 ms |

Before the change the dominant writer phases were `embedding_apply` (43 ms
at batch 1, 429 ms at batch 10) and `provenance_and_graph` (15 ms and
225 ms), both per node. The statement profile attributed them to term
inserts (about 8 ms each, 147 at batch 10) and per-statement commits. After
it, writer time is nearly flat in batch size: ten deliveries cost 1.5 times
one. The end-to-end figure includes reader-side preparation, mostly
in-memory label resolution, which still grows per node and holds no writer.

`github_episode_commits_do_not_grow_with_new_terms` counts commits with an
SQLite commit hook and fails if a ten-delivery episode makes more durable
commits than a single delivery. `github_episode_refusal_rolls_back_new_terms`
checks that a SHACL refusal leaves no interned run IRI and no open
transaction.

This fixture does not reproduce the deployed magnitudes of
`shacl_validation` (1.55 s) or `embedding_text` (1.07 s). Adding 250
unrelated shapes, a vector per term or planner statistics leaves both
phases at a few milliseconds here. The deployed shape set, vector backend and
store were not available to this probe. Each removed sync cost about 8 ms
on this host; its value in a deployed write scales with that storage's sync
latency. Confirm the effect with the deployed phase histogram or an
authorized store copy before attributing the remaining SHACL and
embedding-text time.

## Repeated claims and `embedding_text`

The deployed GitHub producer re-sends the repository node in every
delivery. Each delivery adds another current claim row for every unchanged
repository value (type, label, comment and identifiers), because claims are
keyed by transaction. The busiest deployed repository has about 100,000
deliveries. Building its embedding text read every one of those rows and
deduplicated them in memory, so `embedding_text` grew with the repository's
delivery history.

Text loading now seeks each distinct value in the `(e, a, v, tx)` key and
reads only its earliest visible claim, the row the former scan kept. The
text is byte-identical, so vectors and search results do not change.
`distinct_value_loader_matches_full_claim_scan` compares the loader with
the former full scan for every entity and graph scope in a mixed corpus,
covering re-sent and renamed values, literal aliases, closed early claims and
comment cohorts. It also checks that the top-5 results are unchanged.
`repeated_claims_do_not_grow_text_work` fails if SQLite work grows with the
claim count.

```sh
just test --release --no-default-features --features shacl --lib github_embedding_text_bench -- --ignored --nocapture
```

## Re-sent unchanged values

The deployed GitHub producer re-sends the repository node in every
delivery, and each delivery is its own `episode:<name>` source. Before
co-owned claims (`claim-owners.md`), every delivery added a current row for
each unchanged repository value. The probe starts from the batch fixture
and copies the repository's values into `EPISODE_REPO_CLAIMS` earlier
episode transactions (default 100,000). "Before" runs the former write path
on that layout. "After" first applies `scripts/claim-owners/compaction.sql`
and then uses the co-owner write path.

```sh
just test --release --no-default-features --features shacl --lib github_reassertion_bench -- --ignored --nocapture
```

Same host, 300,000 facts, release build, medians of 20 deliveries:

| layout | repo current rows | write per delivery | `facts` rows per delivery | `claim_owners` rows per delivery | repo current-claim count |
| --- | --- | --- | --- | --- | --- |
| before | 215,092 | 995 ms | 33 | 0 | 9.04 ms |
| after | 15,026 | 251 ms | 30 | 3 | 0.44 ms |

Each delivery's three re-sent repository values (label, type and comment)
become co-owner rows instead of current rows. The remaining 15,026 current
rows on the repository are distinct values, mostly one
`prov:wasGeneratedBy` per delivery, which this change does not touch.
The probe re-sends the repository in every delivery on top of the batch
fixture, after copying its current values into `EPISODE_REPO_CLAIMS`
earlier transactions (default 100,000). Same host, 300,000 facts, release
build, deferred embedding, medians of 6 warm episodes:

| batch | `embedding_text` before | after |
| --- | --- | --- |
| 1 | 202 ms | 0.88 ms |
| 2 | 191 ms | 1.33 ms |
| 5 | 241 ms | 1.89 ms |
| 10 | 226 ms | 3.01 ms |

The deployed 1.07 s also includes slower storage and a larger page cache
working set, so the remaining per-delivery cost there will differ. The
deferred staleness recheck (`embedding_recheck`) uses the same loader and
gets the same reduction. The repeated claim rows themselves still grow
by one per delivery. Inference was already outside the writer lock.

## Index maintenance per delivery

`index_maintenance` covers three post-commit scopes: the keyword (FTS5)
entity-document refresh, resolution label-snapshot maintenance and read-model
maintenance. Timers placed in each scope during an `EPISODE_LEXICAL=1` run
attributed the cost as follows.

- **Keyword documents.** Each touched entity's document was refreshed in
  its own savepoint outside a transaction. Every node in an episode therefore
  cost one durable WAL commit and one new FTS5 segment for the merger to fold.
  This took 80 ms per single-delivery episode and 160–210 ms at batch 10.
  Each `RELEASE` of those savepoints is charged to `commit`, not
  `index_maintenance`, so the phase histogram showed only part of this cost.
- **Label snapshot.** The delta rebuild borrowed the resident snapshot, so
  `Arc::make_mut` copied every label entry on every write. It then hashed each
  entry to find the affected ones. This took 5–30 ms per write at about 270,000
  labels and grows linearly with the store's label count.
- **Read model.** It was not resident for the written graph on this path and
  cost nothing.

All touched entities are now refreshed under one savepoint, so an episode makes
one keyword-refresh commit regardless of node count. The commit hook passes the
snapshot it owns to the rebuild, so entries are patched in place. An exact id
range check rejects almost every entry before any hash lookup, because a
delivery's affected identities are usually freshly minted. Rows written, entry
order and fallback rules are unchanged.

Run with:

```sh
EPISODE_LEXICAL=1 just test --release --no-default-features --features shacl --lib github_batch_size_bench -- --ignored --nocapture
```

`EPISODE_LEXICAL=1` runs the explicit keyword backfill before measuring,
activating entity documents. The table below is from the same host on
300,000 facts, release build. It reports medians of 10 warm episodes from
matched runs, with the earlier behavior restored for the "before" runs.

| keyword index | batch | `index_maintenance` before | after | `commit` before | after | writer before | after |
| --- | --- | --- | --- | --- | --- | --- | --- |
| on | 1 | 10.2 ms | 3.0 ms | 60.8 ms | 15.6 ms | 135 ms | 53 ms |
| on | 2 | 15.2 ms | 3.2 ms | 101.5 ms | 12.1 ms | 210 ms | 66 ms |
| on | 5 | 21.2 ms | 4.9 ms | 690.9 ms | 19.7 ms | 885 ms | 92 ms |
| on | 10 | 19.3 ms | 5.4 ms | 374.2 ms | 26.9 ms | 616 ms | 125 ms |
| off | 1 | 10.0 ms | 2.6 ms | 6.3 ms | 7.7 ms | 32 ms | 38 ms |
| off | 2 | 9.2 ms | 2.7 ms | 8.5 ms | 10.5 ms | 36 ms | 53 ms |
| off | 5 | 11.8 ms | 2.6 ms | 10.0 ms | 8.3 ms | 53 ms | 47 ms |
| off | 10 | 9.6 ms | 2.5 ms | 10.7 ms | 11.2 ms | 52 ms | 62 ms |

`index_maintenance` falls by 71–79% at every batch size with the keyword
index active, and by 72–79% without it. The writer-time saving with the
keyword index active comes mostly from the removed per-entity commits. With the
keyword index off, the remaining writer differences are within this host's
run-to-run noise: the label-snapshot saving is a few milliseconds there.

`incremental_index_maintenance_matches_a_fresh_build` writes the same
GitHub-shaped corpus to two stores. The corpus mixes batches of 1–10, a reused
workflow run and a redescription of existing subjects. One store maintains its
keyword documents and label snapshot incrementally. The other activates both
only after the writes. The test compares every fact row and its history fields,
terms, keyword index rows, the entity-document map, keyword search results and
the resident label snapshot. Only wall-clock literals are masked. The test also
passes with the previous per-entity refresh, which shows the two paths leave
identical state.
`github_keyword_refresh_commits_do_not_grow_with_touched_entities` fails if a
ten-delivery episode makes more commits than a single delivery with the
keyword index active. Under the previous code it measured 6 commits against 24.

This fixture does not reproduce the deployed 0.48 s. Its phase was 10–21 ms
before the change. The deployed store's keyword-index state, label count, FTS
segment history, storage sync latency and read-model residency were not
available to this probe. The label-snapshot copy grows with label count, and
the per-entity commits scale with sync latency and FTS merge work, so both
should cost more there. Whether they account for the deployed figure needs the
live phase histogram after deployment. Watch `commit` alongside
`index_maintenance`, because the removed keyword commits were charged to
`commit`.

## Per-focus post-state SHACL context on a hot repository

Production refused GitHub deliveries with `post-state SHACL context exceeds
100000 facts`. Every delivery names one repository node. That node carries
about 100,000 `prov:wasGeneratedBy` facts (one per delivery) and about 172,000
incoming `inGitHubRepository` edges. The post-state check narrowed a focus's
context to one global union of every predicate any loaded shape reads. That
union was switched off for EVERY focus whenever the plan met one shape it could
not bound. Its `sh:node` reuse rule also depended on the order in which shapes
were visited, so the same stored set could plan bounded under one compilation
and unbounded under the next. Unbounded, the repository loaded every current
fact and passed the 100,000-fact budget.

The plan now records what each target's shapes read: forward predicates,
inverse predicates, and whether that reach can be bounded. Each focus loads
only the reach of the targets it matches, plus a shared reach for shapes
applied to value nodes. Incoming edges stay within the global incoming set, so
narrowing never adds context. A `sh:targetObjectsOf` focus that no matched
shape reads inversely loads one witness edge. The 172,000 incoming
`inGitHubRepository` edges were never in that incoming set. The refusals came
from the outgoing provenance.

Fixture: `github_hot_repository_shacl_bench`, release build, with the
repository holding 100,000 outgoing `prov:wasGeneratedBy` facts and 175,000
incoming `inGitHubRepository` edges. The shapes are the fixture GitHub set plus
the quipu `shapes/MANIFEST` load set and the camayoc and quechua `shapes/*.ttl`
sets, rewritten to the fixture namespace. The camayoc GitHub set is replaced by
the fixture copy. Under these sets the global plan compiled unbounded. The
table gives the median of five warm episodes per batch size. "Before" shows the
global plan as compiled; its context is identical to the full context.

| Deliveries per episode | Before: outcome | Before: SHACL (s) | After: context entries | After: SHACL (s) | After: outcome |
| --- | --- | --- | --- | --- | --- |
| 1 | 6/6 refused, context over 100,000 facts | 0.139 | 24 | 0.040 | 6/6 admitted |
| 2 | 6/6 refused, context over 100,000 facts | 0.142 | 43 | 0.039 | 6/6 admitted |
| 5 | 6/6 refused, context over 100,000 facts | 0.134 | 100 | 0.039 | 6/6 admitted |
| 10 | 6/6 refused, context over 100,000 facts | 0.133 | 195 | 0.044 | 6/6 admitted |

Most of the remaining SHACL time is loading, splitting and planning the
roughly 440 KB stored shape text, not context or validation.

`per_focus_global_and_full_context_agree_on_every_write` runs one write corpus
under per-focus, global-plan and full context. Every write must get identical
verdicts and violations in all three. The corpus includes refusals from
stored-value `sh:maxCount`, `sh:class`, inverse-path `sh:maxCount` on a
`sh:targetObjectsOf` focus, `sh:node` chains on value nodes, shape-level
`sh:node` reuse, `sh:disjoint`, and a `sh:closed` focus that falls back to
full context. quipu refuses SHACL-SPARQL shapes at load, so they never reach
the plan. The plan still treats them as unboundable.

`github_episode_batches_agree_with_full_focus_context` also compares the
actual `/episode` entry point under per-focus and full context, with the
GitHub shapes and a repository carrying 2,000 outgoing provenance facts and
2,000 incoming repository edges. For each batch size (1, 2, 5 and 10), it
submits a valid batch followed by a batch whose last delivery has an invalid
run attempt. Admissions and sorted violation messages must agree, and the
corpus must produce exactly four admissions and four refusals. This supplements
the broader `/knot` constraint corpus above with the episode conversion,
preparation and transaction path.

### Served-shape reproduction without budget refusals

The follow-up uses all 40 shape sets returned by the served `/shapes` registry
on 2026-12-11 (488,437 bytes after rewriting the ontology namespace to the
fixture namespace). Fetch each listed set with `action: get`; keep one Turtle
file per set in `EPISODE_SHAPES_DIR`. The benchmark now fails on an empty
directory or a shape-load error, rather than silently skipping sets.

Set `HOT_PROVENANCE=80000` to stay below the 100,000-fact context budget while
retaining the high-degree repository. Keep the default 175,000 incoming
repository edges. This distinguishes expensive validation of an admitted
delivery from the earlier benchmark's cheaper budget refusal. With the served
shapes, the compiled global plan is unbounded and loads the same context as
full mode; the per-focus plan remains bounded.

```sh
EPISODE_SHAPES_DIR=/path/to/served-shapes HOT_PROVENANCE=80000 EPISODE_SCALE_SAMPLES=3 \
  just test --release --lib github_hot_repository_shacl_bench -- --ignored --nocapture
```

`median_shacl_s` is the post-state subtotal used by the earlier table.
`median_shacl_phase_s` measures the complete `shacl_validation` phase through
the same observer and writer window used by the server. Preparation runs
outside that window when supported; resolution-disabled stores use the
synchronous continuation. A zero phase observation fails the benchmark.

Release build, medians of three warm episodes after one cold episode per mode:

| Deliveries | Global plan: phase (s) | Full context: phase (s) | Per-focus: phase (s) | Per-focus context entries |
| --- | --- | --- | --- | --- |
| 1 | 5.9685 | 4.5193 | 0.4753 | 24 |
| 2 | 5.2108 | 5.3847 | 0.5651 | 43 |
| 5 | 5.9574 | 5.9303 | 0.4006 | 100 |
| 10 | 6.0697 | 6.4533 | 0.4045 | 195 |

Every mode admitted all four episodes at every batch size. The single-delivery
phase falls 92.0% against the compiled global plan, or 89.5% against the full
context control. Both exceed the 70% target. The two baselines load identical
context (80,087 entries for one delivery); their timing difference shows host
variation, so both are retained. This reproduces multi-second validation work,
not the exact deployed 1.55 s mean: it is a synthetic store with the served
shapes and a high-degree focus, not a restored production database.

The cause is context expansion, not a need to audit the whole store. With an
unbounded global plan, one delivery brings 80,000 unrelated repository
provenance values into the validation graph. Per-focus reach excludes those
values while preserving the paths its matching shapes read. These measurements
exercise the existing per-focus implementation; the follow-up adds episode
parity coverage and complete-phase measurement rather than another admission
change. Remaining phase time includes work beyond the post-state subtotal
(0.2479 s for one delivery), so that subtotal alone must not be compared with
the production phase histogram.

## Insert with the keyword and substring indexes

The staging loop wrote each fact claim as its own `INSERT INTO facts`. Inside
the write transaction every write statement opens a statement savepoint, and
FTS5 flushes its pending terms to a new segment on each savepoint. With the
keyword index (`lexical_fts`) and the substring index (`substring_fts`)
enabled, every claim therefore cut one lexical and one trigram segment, and
each new segment paid incremental merge work. The statement profile showed
about 4.5 `substring_fts_data` block writes per claim insert, and `insert`
grew faster than the claim count.

Staged claims are now buffered and written in one multi-row `INSERT` per
staging pass. Rows keep their order, their per-row triggers and the same
upsert. A read or close of an (entity, attribute) pair writes the buffer
first. Every claim lookup filters on both columns, so each read sees the rows
it saw before. Closing a retraction still writes in the old order.

`buffered_claims_match_one_statement_per_claim` runs one corpus through the
old one-statement-per-claim mode and the buffered mode. The corpus covers
duplicate claims in a batch, several values for one pair, a second source
re-claiming a present fact, retract-then-assert, a source-scoped retraction,
a named graph and episodes with entity documents. The test then compares the
facts table row by row (history included), transactions, the lexical, entity
document and substring index contents, keyword search hits and SPARQL results,
including a `CONTAINS` filter. `buffered_claims_cut_claim_statements` fails
if the buffered mode stops cutting the claim statement count by more than
half.

Batch-size benchmark, 300,000 facts, `EPISODE_KEYWORD=1 EPISODE_SUBSTRING=1
EPISODE_VECTOR_CORPUS=1`, release build, medians of 10 warm episodes, same
host and back-to-back runs:

| Deliveries per episode | `insert` before (ms) | after (ms) | Change | writer before (ms) | writer after (ms) |
| --- | --- | --- | --- | --- | --- |
| 1 | 8.6 | 2.5 | -70% | 79 | 57 |
| 2 | 17.7 | 5.0 | -72% | 109 | 76 |
| 5 | 22.8 | 6.1 | -73% | 187 | 113 |
| 10 | 59.3 | 16.1 | -73% | 380 | 191 |

The `commit` phase also roughly halves (33 to 22 ms at batch 1, 229 to 117 ms
at batch 10) because fewer segments reach disk. `EPISODE_KEYWORD=1` enables and
backfills the keyword index, and `EPISODE_SUBSTRING=1` backfills the
substring index.

This fixture does not reproduce the deployed magnitude: production measured
`insert` at about 0.36 s per single delivery, where this fixture's index sizes
give single-digit milliseconds. Per-segment merge cost grows with the size of
the FTS indexes. The deployed index configuration and size were not available
to this probe. Confirm the effect with the deployed phase histogram.

## Reused subjects skip entity resolution

Every GitHub delivery carries one new activity and the subject the event is
about: a pull request, issue or run that an earlier delivery already wrote.
Resolution searched that subject like a new node. It embedded the subject,
ranked it against every stored vector, scored its name against every label
and read its `distinctFrom` records. None of that can change the answer for a
node whose IRI already holds current facts in ROOT or in the delivery's
destination graph. Facts in another named graph or an attached layer do not
count, because the `exact_iri` hint would disclose them. Such a node now skips the search
and carries one `exact_iri` hint naming itself. If every node is reused, the
label index is not built at all. A new node is resolved exactly as before.
The in-writer revalidation keeps the exact hint, or resolves in full if the
subject was retracted between the two phases.

`github_batch_reader_profile` in `src/episode/github_reader_profile_tests.rs`
profiles a delivery batch the way `/episode` runs it. Reader preparation runs
under the request clock, so the `reader_*` sub-phases are charged, and the
commit runs under a writer window. A deterministic 384-dimension embedder
stands in for the model, so the vector half runs:

```bash
EPISODE_SCALE_SIZE=300000 EPISODE_SCALE_VECTORS=100000 EPISODE_SCALE_SAMPLES=50 \
  cargo test --release --lib github_batch_reader_profile -- --ignored --nocapture
```

Same fixture and same 50 deliveries. The reused-subject case is one new
activity and one existing run. Release build, before and after on one host:

| Phase | Before (s) | After (s) |
| --- | --- | --- |
| `reader_matching` | 3.87 | 2.49 |
| `reader_vector_match` | 2.24 | 1.44 |
| `commit` | 0.71 | 0.44 |
| `provenance_and_graph` | 0.69 | 0.33 |
| `embedding_apply` | 1.79 | 1.40 |
| `shacl_validation` | 0.14 | 0.10 |
| Batch total | 9.75 | 6.43 |

Only the reader phases do less work. The writer phases moved between two
single runs on a shared host, so treat their change as noise until it is
repeated.

The new activity node still pays for most of `reader_matching`. Its name
`github.activity.<key>` shares a long prefix with every earlier activity, so
Jaro-Winkler scores about 0.91 against them, and each delivery gets hints
naming unrelated activities. Changing that changes what a new node reports,
which this change does not do.

## Isolated and shared repository stores

Run the ignored offline smoke test on an idle machine with build capacity.
The defaults use one paired sample per case.

```bash
LAYOUT_MEMBERS=32 LAYOUT_EXTRA=2 EPISODE_SCALE_SAMPLES=1 \
  just test --no-default-features --features shacl --lib \
  github_repository_layout_bench -- --ignored --nocapture --test-threads=1
```

Each side starts with a fresh temporary SQLite file and the same bundled
GitHub shapes, repository, workflow run and single-delivery payload. The target
has one outgoing provenance edge and one incoming membership edge per unit of
`LAYOUT_MEMBERS`, plus that many labelled history subjects with membership
edges and vectors. The shared file adds `LAYOUT_EXTRA` unrelated named graphs,
each containing one labelled repository and the same number of labelled,
vectorized history subjects linked to it. The bounds are 1–20 extra graphs,
1–100 samples and at most 100,000 history vectors per file. Pair order
alternates across samples.

The new case presents two unseen IRIs. The known case first submits the same
activity and run under a different episode name. Both must resolve by exact
IRI without label or vector search. In each case a separate invalid delivery
sets the run attempt to zero and must fail validation without changing target
facts. The comparison checks the response apart from local transaction IDs
or sorted validation messages, and all current target triples with dictionary
references expanded and only `prov:generatedAtTime` masked.

Resolution is non-strict with label caching disabled. Synthetic 384-dimensional
queries are orthogonal to history vectors so the scan runs without a model or
spurious matches. Each line reports pre-delivery target triples, file-wide
active fact rows, labels and vectors. Phase deltas are seconds for one
prepare and commit. Writer hold times the commit call inside the writer
window. Wall time excludes setup, comparisons, HTTP, queuing and any deferred
embedding work. Linux `VmHWM` is a cumulative process peak across cases,
including setup and comparison. It cannot establish per-file memory savings.

`matching`, `index` and `vector` are exclusive reader resolution spans.
`revalidate` is writer resolution. SHACL spans are reader admission
(`reader_shacl`), writer evidence comparison (`check`) and the full
`shacl_validation` phase (`writer_shacl`). The post-state subtotal (`post`)
sums shape loading, splitting, planning and checking inside writer validation.
Do not add it again. A preflight refusal skips post-state validation.
The fixture checks one histogram observation per phase, positive elapsed
time on required paths and zero label and vector time for exact reuse.

### Smoke observations

One unoptimized run of the command above, in milliseconds. The initial
target contained 143 triples for new identities and 172 for known identities.
The process high-water mark reached 84,200 KiB. The first row includes
cold process costs. These individual observations verify instrumentation
and parity only. They cannot establish a speedup, tail latency or a memory
budget for multiple owners.

| IDs | Verdict | Repos | Facts | Labels | Vectors | Match | Index | Vector | Revalidate | Reader SHACL | Check | Post | Writer SHACL | Hold | Wall |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| New | Create | 1 | 143 | 35 | 32 | 0.197 | 0.076 | 0.700 | 0.026 | 39.913 | 0.061 | 9.625 | 9.632 | 65.809 | 108.958 |
| New | Create | 3 | 273 | 101 | 96 | 0.394 | 0.117 | 1.872 | 0.039 | 5.644 | 0.111 | 5.018 | 5.025 | 48.545 | 58.910 |
| New | Reject | 1 | 143 | 35 | 32 | 0.178 | 0.068 | 0.719 | 0.024 | 10.603 | 0.064 | 0.000 | 2.454 | 2.771 | 16.672 |
| New | Reject | 3 | 273 | 101 | 96 | 0.307 | 0.140 | 1.833 | 0.030 | 12.792 | 0.067 | 0.000 | 5.290 | 5.634 | 23.463 |
| Known | Create | 1 | 172 | 38 | 32 | 0.106 | 0.000 | 0.000 | 0.022 | 3.546 | 0.055 | 4.270 | 4.275 | 52.490 | 58.438 |
| Known | Create | 3 | 302 | 104 | 96 | 0.112 | 0.000 | 0.000 | 0.036 | 4.058 | 0.085 | 4.587 | 4.593 | 40.970 | 47.530 |
| Known | Reject | 1 | 172 | 38 | 32 | 0.105 | 0.000 | 0.000 | 0.026 | 28.872 | 0.055 | 0.000 | 4.966 | 5.268 | 36.517 |
| Known | Reject | 3 | 302 | 104 | 96 | 0.113 | 0.000 | 0.000 | 0.040 | 34.739 | 0.112 | 0.000 | 2.660 | 3.170 | 40.328 |
