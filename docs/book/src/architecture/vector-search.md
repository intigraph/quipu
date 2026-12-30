# Vector Search

> **Implementation status:** implemented. The SQLite backend (`vectors` table,
> brute-force cosine, bitemporal exclusion and hybrid search) ships in every
> build. The binaries read `vector.backend` at open and install the LanceDB
> backend when it is selected, but the release binaries are built without the
> `lancedb` feature and refuse that setting; see [LanceDB](lancedb.md). (A
> 2026-07-23 note called the setting unwired; that is no longer true.)

Quipu stores vector embeddings alongside facts and supports cosine
similarity search with temporal awareness. Two backends are available:
the default SQLite backend (brute-force) and an optional
[LanceDB backend](lancedb.md) with approximate nearest neighbor search
and predicate pushdown.

## How It Works

Each entity can have an associated embedding -- a float vector that captures
its semantic meaning. The default model, `all-MiniLM-L6-v2`, produces 384
dimensions; the SQLite table stores whatever length it is given, so the
dimension follows the configured model rather than the backend. Both backends implement the `KnowledgeVectorStore`
trait, so calling code is backend-agnostic.

The default SQLite backend stores embeddings in a `vectors` table with
bitemporal validity (same model as the fact log):

```sql
vectors(entity_id, text, embedding, valid_from, valid_to)
```

Search computes cosine similarity between a query vector and all current
embeddings, returning the top-N matches ranked by score. For larger
datasets, the [LanceDB backend](lancedb.md) provides ANN search with
predicate pushdown.

Explicit graph scopes prepare membership before selecting vector results.
Current searches read `search_graph_members`, a distinct `(graph, entity)`
projection of live assertions. SQLite triggers maintain it atomically with
fact inserts, updates and deletes, including replacements and rollback. Its
size follows the number of subjects rather than the number or width of their
assertions, avoiding cold reads through the much larger fact indexes.
The writer installs and backfills it once on open. Missing maintenance
triggers cause read-only stores to fall back to fact-index subject seeks;
the next writer open rebuilds the projection. Full-store reconstruction packs
omit its table and triggers;
the next writer rebuilds from facts instead of trusting a transported copy.
The legacy graph-owner fence classifies membership as derived state, allowing
rebuilds from retained facts while authoritative writes remain fenced.
Each assertion write pays
the extra membership lookups; there is no asynchronous invalidation window.
Indexed semantic candidates are checked against facts before admission.
Closed assertion history does not need to be scanned. Searches with `valid_at`
use a separate historical predicate, retaining the exclusive `valid_to`
boundary. This applies to ROOT, named graphs and explicit unions without an
index rebuild or backfill.

A current search then scores only the members' vectors when the scope holds
at most a quarter of the current vectors, reading each member's rows through
the current-row index. The cost of a small plane follows the plane's size,
not the store's. A larger scope, or a `valid_at` search, keeps the single
sequential scan. Subjects without embeddings do not inflate this threshold:
when necessary, an identity-only vector index scan intersects the member set
before choosing the vector path. SQLite reads owner IDs directly from
`idx_vectors_current` when available. The validity index alone would require
a table lookup for each ID. The intersection stops once enough distinct
owners qualify for a sequential scan. Both paths preserve ranking and tie
order.

The ignored `large_records_phase_probe` runs six unconditioned four-graph
hybrid requests, using a supplied embedding and a three-second shard budget.
It requires complete coverage in every run and nearest-rank p95 below two
seconds. Invoke it with `just test --release --no-default-features --lib
large_records_phase_probe -- --ignored --nocapture`. Its default fixture has
48,004 vectors at 384 dimensions. `QUIPU_SEARCH_PROBE_SCALE=10` creates
480,004 vectors, 200,000 record subjects and 10.2 million record assertions.
This offline control excludes embedding-provider latency and does not replace
served-endpoint acceptance after deployment.

## Storing Embeddings

These Rust fragments assume an embedding model `model` and an existing
term ID `entity_id`. Use the same model for storage and queries.

```rust
use quipu::{KnowledgeVectorStore, Store};

let store = Store::open("my.db").unwrap();

// Generate embedding externally (e.g., all-MiniLM-L6-v2)
let embedding: Vec<f32> = model.encode("Traefik reverse proxy");

// Store it
store.embed_entity(entity_id, "Traefik reverse proxy", &embedding, "2026-04-04T00:00:00Z").unwrap();
```

## Searching

```rust
let query_embedding = model.encode("web proxy");
let results = store.vector_search(&query_embedding, 10, None).unwrap();

for m in &results {
    println!("{} (score: {:.3})", m.text, m.score);
}
```

Each `VectorMatch` contains:

| Field | Description |
|-------|-------------|
| `entity_id` | The matched entity's term ID |
| `text` | The text that was embedded |
| `score` | Cosine similarity (-1.0 to 1.0; higher is more similar) |
| `valid_from` | When this embedding became active |
| `valid_to` | When it expired (None = current) |

## Hybrid Search

The `quipu_hybrid_search` tool combines SPARQL filtering with vector ranking:

1. Run the SPARQL query at the requested valid time to gather a bounded
   candidate set. A simple type pattern can also supply a backend filter.
2. SQLite scores scoped candidates before choosing the top K. LanceDB
   can apply the type filter during vector search.
3. Intersect the ranked matches with the SPARQL candidates. This can
   leave fewer than K hits when the backend ranks outside the full scope.

```json
{
  "tool": "quipu_hybrid_search",
  "input": {
    "sparql": "SELECT ?s WHERE { ?s a <http://example.org/WebApp> }",
    "embedding": [0.1, 0.2, 0.3],
    "limit": 5
  }
}
```

This lets you narrow by type or relationship first (SPARQL), then rank by
semantic meaning (vector) -- combining structured and unstructured search.
The `embedding` array must have the same length as the stored vectors (384 for
the default model); the three values above only show the shape. With LanceDB,
the type filter is pushed into the vector query with `only_if()`; that is
predicate pushdown, not a guarantee of index use or of a particular complexity.
See [LanceDB Vector Backend](lancedb.md) for details.

## Compact current-vector mirror

`search.compact_vectors = true` (default `false`) makes current-only semantic
search scan `vectors_current`, a mirror holding only
`(entity_id, valid_from, embedding)` for rows whose `valid_to IS NULL`. In
`vectors` those rows sit between superseded versions and carry the `text`
column, so the default scan walks `idx_vectors_valid` and reads pages of a
table much larger than the rows it scores.

- **Additive.** Startup with the flag on creates the table, three triggers on
  `vectors` and the backfill in one transaction. `vectors` is still written
  exactly as before and stays authoritative. Temporal (`valid_at`) search,
  batched entity resolution and scoped scoring keep reading `vectors`.
- **Trusted only when complete.** Search reads the mirror only if the table
  and all three triggers exist; otherwise it reads `vectors`. The next startup
  with the flag on rebuilds a partial mirror.
- **Enrolled files.** A file that is enrolled for a
  [graph-set move](../recipes/graph-set-preparation.md) refuses the install.
  `quipu pilot set-prepare` therefore puts the mirror in the owner file before
  enrollment. If an enrolled file has no complete mirror, the server starts
  without it, warns once and reports the file in
  `quipu_search_index_missing_files{index="compact_vectors"}`.
- **Keys.** Rows are keyed by `(entity_id, valid_from)`, the natural key of
  `vectors`. No rowid is stored, so `VACUUM` renumbering rowids cannot detach
  the mirror. An entity can hold more than one current row, so `entity_id`
  alone would drop rows.
- **Tie order.** The default scan breaks equal scores by `vectors` rowid order,
  an artefact of insertion history. The mirror breaks ties by `entity_id`
  ascending. Scores are bit-identical at every position, and the ranking equals
  the default ranking with equal-score runs ordered by `entity_id`.
- **Cost.** Each current embedding is stored twice while the mirror exists, and
  each write of a current embedding writes its blob twice.

### Measured cost and saving

Measured on a read-only restore of a production store (4,415,452 vector rows,
477,003 current, 384 dimensions, 4 KiB pages), with the ignored benchmark
`vector::compact::benchmark::snapshot_scan_before_after_control`. Each arm
scans and scores every current row with the production byte scorer; arm order
rotates every round, 15 rounds, warm cache:

| Arm | Scan | Median | Min | Max |
| --- | --- | --- | --- | --- |
| before | `vectors` through `idx_vectors_valid` | 0.549 s | 0.492 s | 0.914 s |
| after | `vectors_current` | 0.341 s | 0.320 s | 0.579 s |
| control | `vectors` again | 0.561 s | 0.493 s | 0.915 s |

The scan phase drops by about 0.21 s at the median (38%); the control arm
differs from `before` by 0.012 s. The mirror takes 243,499 pages (951 MiB) and
its backfill took 20.6 s. On all six probe queries the full 477,003-row
rankings had bit-identical scores at every position and matched the
tie-canonical oracle exactly. The top 10 and top 100 were unchanged, and 1,597
positions inside equal-score runs (entities sharing one vector) were reordered
by `entity_id`. A 20,000-row in-memory write benchmark
(`embedding_write_cost_with_and_without_mirror`) is noisy: 0.10 s to 0.20 s
without the mirror against 0.22 s to 0.26 s with it.

### Rollback

1. Set `search.compact_vectors = false` and restart. Search reads `vectors` at
   once; nothing else changes.
2. To reclaim the space and stop the second write, call
   `Store::drop_compact_vectors()`, or run this on the store with the server
   stopped:

   ```sql
   DROP TRIGGER IF EXISTS vectors_current_ai;
   DROP TRIGGER IF EXISTS vectors_current_au;
   DROP TRIGGER IF EXISTS vectors_current_ad;
   DROP TABLE IF EXISTS vectors_current;
   ```

   While the triggers exist they keep the mirror correct for every writer,
   older binaries included, so step 2 can wait.

## Several graphs in one request

A search over several graphs runs one reader per graph. A reader whose graph
owns more than a quarter of the current vectors ranks every current vector and
walks that ranking, keeping its own graph's entities. The ranking depends on
the query and the snapshot, not on the graph, so the readers of one request
share it: the first computes it, the others wait for it within the request
budget. Readers share only when they are proven to hold the same committed
snapshot. A reader opens its snapshot when its turn comes, so a commit during the
request splits the readers: those that start after it share a new ranking, and
the commit costs one more ranking in all. The keyword ranking and the name lookup
are shared in the same way. A graph in an attached file is ranked for itself.

A reader whose graph owns fewer vectors scores only its members' rows. It finds
their places in `idx_vectors_current` and reads the wide `vectors` table in file
order. When another graph of the request finishes the shared ranking first, the
reader stops and walks that ranking instead. It never waits for it, so a small
graph can still answer when a large one runs out of time.

Rows, scores and order are the same on every path. The shared ranking takes 16
bytes per current vector and lasts as long as the request; before, each large
graph held its own.

### Measured effect

`just vector-scan graphs` times this on a generated file. Set
`QUIPU_FIVE_GRAPH_DB` to a new path. The first run writes the store
(`QUIPU_FIVE_GRAPH_ROWS` current rows, 40,000 by default) and every later run
measures it in a new process. `just vector-scan split` then times reading,
decoding and scoring separately on the same file.

The store below held 300,000 current and 300,000 superseded vectors of 384
dimensions in a 1.9 GiB file, with 60, 22, 10, 5 and 3 percent of the entities
in five graphs. The mirror and the shared in-memory copy were on. "Cold file"
means a new connection with the file evicted from the OS page cache and the
copy still in memory, as after a quiet period. Both builds returned the same
rows, scores and order for every query.

| Five graphs | Before | After |
| --- | ---: | ---: |
| Cold file, elapsed (3 before, 6 after) | 24 to 67 s | 1.2 to 4.8 s |
| Cold file, CPU per search | 4.1 to 5.8 s | 1.0 to 1.4 s |
| Cold file, read from disk | 414 to 657 MiB | 38 to 150 MiB |
| Warm, elapsed p50 / p95 | 1721 / 2551 ms | 250 to 313 / 460 to 1092 ms |
| Warm, CPU per search | 1.9 s | 0.57 s |
| Peak process memory | 1929 MiB | 1379 to 1483 MiB |

The machine was overloaded and its disk was busy, so compare the columns and do
not read the elapsed times as a prediction. CPU time and bytes read depend less
on the load.

The small graphs explain the cold case. With the copy in memory, the 60 percent
graph spent 0.6 to 1.2 s in its scan phase, while the 22 percent graph spent 24
to 66 s reading its members' rows one by one. Reading dominates a cold scan and
scoring adds little: one reader took 5 to 14 s for every combination of
reading, decoding and scoring, with differences below the noise.

The largest remaining step is the check that the copy is current, which reads
all of `idx_vectors_current`: 162 ms warm and 1.2 to 1.7 s cold here, against
72 ms to score 300,000 rows. Only one graph in this store is large enough to
rank every vector, so these numbers do not show the saving for several large
graphs, which share one check and one ranking.

## Shared current-vector copy

`search.shared_vector_copy = true` (the default) keeps current vectors in
process memory for full-store scoring. It sits on top of the compact mirror:
when that mirror is enabled, initial loading reads its blobs joined to the
authoritative `vectors` identities. Every search verifies
`(rowid, entity_id, valid_from)` through `idx_vectors_current`; closed and
appended rows refresh in place. SQLite maintenance triggers track a persistent
invalidation epoch for deletions of current rows, key/vector updates and reused
rowids, including `INSERT OR REPLACE`. Deleting a superseded row, as retention
does, leaves the epoch alone: no copy holds that row, and an insert that later
reuses its rowid is caught by the high-water mark. The copy checks that epoch in the same read transaction as
the identities and rebuilds when it changes. Thus closing, pruning and reinserting
the same entity with the same timestamp cannot reuse stale bytes, even when
SQLite also reuses its rowid. Transaction rollback restores the epoch too.
The `vector_cache_state` epoch and rowid high-water mark belong to the local
database's derived cache. Reconstruction shares exclude them, and logical
snapshots and mutation journals never transmit them. A receiving store uses
its own cache state; a source without this table can still be reconstructed.
Older read-only stores without the complete epoch schema use SQLite scoring
until opened by a writer to install it. Mirror triggers
remain installed and maintain the SQLite fallback. Both paths retain their
respective tie ordering. Temporal searches continue reading SQLite.

A search may build or refresh the copy from its own read snapshot, as each
HTTP `/search` shard does, provided that transaction has no pending write. A
connection with uncommitted writes uses the copy only when it matches exactly,
and otherwise scans SQLite, so the copy never holds uncommitted rows.

After each commit, the next reader refreshes the copy while holding it
exclusively, then scores with a shared lock. A search or episode resolution
that finds the copy busy waits for up to two seconds, bounded by any remaining
request budget. If the budget expires, the request times out without starting
a fallback scan. Vector searches also check the budget while reading row
identities, building the copy, scoring SQLite rows and filtering the full
ranking. Expiry discards partial results. These checks are cooperative, so
an individual SQLite read or a sort can still run past the deadline.

A fallback scan reads every vector blob through that connection's page
cache. When concurrent readers all fell back after every write, they filled
each pooled connection's cache with vector pages at the same time. On a lab
copy with eight readers and a 12 GiB memory budget, one batch of 32 small
episodes under search load added 2 GB of anonymous memory before this change
and about 0.4 GB after it. Only a full build lasts long enough to send waiting
searches back to SQLite. One follows a change to a stored embedding, a deleted
current row or a reused rowid.

### Loading before serving

A server loads the copy during startup, on its own thread and read-only
connection, then answers one semantic search from it before it opens its
listener. Without this, the first requests after a restart paid for the load.
The first search built the copy inside its own budget and discarded the work if
the budget expired, while searches arriving with it waited two seconds and then
each scanned every vector in SQLite.

The listener waits at most `search.startup_warm_wait_ms` (default 5 seconds).
If the wait runs out the server starts serving anyway, and the load finishes in
the background with no deadline. Until it does, full-store searches wait for it
for up to 30 seconds, within their own request budget, and do not start a
second scan of the same rows. A failed load is logged and does not stop the
server; the first search retries it. An empty store has nothing to load and
waits for nothing. The log reports the row count, the load time and the time of
that first search:

```text
vector copy: loaded N vectors in X ms, first search Y ms
```

The startup search is always semantic, whatever `search.mode` is set to, because
it has an embedding and no query text. If only that search fails, the log says
that the vectors loaded and that the test search failed. The copy is still used.

Until the listener opens, connections are refused for every route, not only
search. The default is short because a deployment's health check may allow only
about ten seconds. For a larger store, first extend the supervisor's start and
health-check limits, then raise the setting above the logged load time so that
no request has to wait.

The copy is the one the first search would have built, so it takes the same
memory, earlier. A primary that forwards searches to read workers loads one too,
which it uses to resolve episode nodes.

Local read worker processes and `--mcp-stdio` servers load the copy without
waiting, because their parent or client limits how long they may take to
answer. A search that reaches one before its load ends waits for it.

On a synthetic store of 200,000 vectors with its file evicted from the page
cache, three simultaneous first searches took 1.9 to 7.3 seconds without
loading and 0.10 to 0.35 seconds after it, over four rounds. The load took 1.7
to 3.3 seconds. Searches that arrived during a load took as long as the rest of
it, 1.7 to 4.0 seconds. The host was busy, so treat these as a comparison and
not as a prediction for another machine. To repeat it:

```bash
QUIPU_VECTOR_BENCH_ROWS=200000 just vector-scan cold
```

Stores created by earlier versions have a deletion trigger that also fires for
superseded rows, so each retention batch forced a full rebuild. The first
writable open replaces that trigger. Earlier versions work with either one.

The copy holds about 730 MB of vector data for 477k rows at 384 dimensions,
plus identities, norms and bookkeeping, per database per process. Scoring also
needs transient space. Account for this in each read worker's memory budget.

A copy of at least 32k live rows is scored on up to eight threads per search,
bounded by the process's available parallelism. Each thread scores a
contiguous, block-aligned range of rows, and the parts are joined in row
order. Every score uses the same arithmetic as one thread, so results and
tie-breaks do not change. Each thread inherits the request deadline. On a
synthetic production-shaped store (477k rows, 384 dimensions), this halved
the ROOT `vector_search_where` call's median, from 294 ms to 142 ms. That
measurement does not stand in for live acceptance.

### Scores at or above a minimum

[Entity resolution](entity-resolution.md) needs only the ids and scores of
entities at or above its threshold. `vector_scores_at_least` and its batched
form apply that minimum while scoring. A bounded single-precision check skips
rows that provably cannot reach it, and only the remaining rows are scored
exactly, sorted, checked against moved graphs and cut to the limit. No text row
is read. The ids, scores and order equal those of a full search filtered
afterwards. The time follows how many rows reach the minimum, not `top_k`. A
batch is split across the same threads as a single search. Other backends run their normal search and
filter its result.

On a synthetic store of 500,000 vectors with 384 dimensions, with a threshold
of 0.92, the median of 24 warm calls was:

| Vector phase | `top_k` | Before | After | CPU before | CPU after |
|---|---|---|---|---|---|
| One entity | 10 | 180 ms | 135 ms | 327 ms | 245 ms |
| One entity | 1000 | 241 ms | 155 ms | 381 ms | 243 ms |
| One entity, moved graph | 10 | 122 ms | 96 ms | 326 ms | 236 ms |
| One entity, moved graph | 1000 | 261 ms | 114 ms | 450 ms | 230 ms |
| Episode of 8 new nodes | 10 | 420 ms | 168 ms | 396 ms | 368 ms |
| Episode of 8 new nodes | 1000 | 1259 ms | 162 ms | 1227 ms | 349 ms |

CPU is the mean over all threads. When the text rows were not yet in the page
cache, one entity at `top_k` 1000 took 520 ms before and 176 ms after. The host
was busy, so compare the columns and do not read them as a prediction. Most of
the remaining time is the check that the shared copy matches the current rows.
To repeat it, run `just vector-scan resolution` with
`QUIPU_VECTOR_BENCH_SIZES=500000`.

### Walking and profiling the ranking

A ROOT search, the legacy default scope, walks the ranking and probes each
candidate until it has enough ROOT-visible entities. The probe is one cached
statement: a ROOT fact decides first, then a recorded named-only origin, then
any named-graph fact. When few of the best candidates are in ROOT, the walk
probes thousands of them, so its cost follows that selectivity rather than
the store's size.

To profile the vector phase offline, run the ignored benchmarks in
`src/vector/scan_phase_benchmark_tests.rs` with
`cargo test --release --lib phase_benchmark -- --ignored --nocapture`.
`QUIPU_VECTOR_BENCH_SIZES` takes a comma-separated list of row counts.
`vector_phase_same_binary_ab` compares the serial scorer and the uncached
probe with the current code in one build, and requires identical rankings.

To roll back, set `[quipu.search] shared_vector_copy = false` and restart to
release the copy and stop loading it at startup. Current searches then scan
SQLite, using the compact mirror when enabled. To keep the copy without
delaying the listener, set `startup_warm_wait_ms = 0` instead. A normal revert of the shared-copy change also leaves the mirror
and its triggers intact.

`just vector-scan shared` runs an explicit offline baseline/candidate/control
comparison with bit-exact score and top-10 parity, scan and total vector-search
p50/p95, cold-copy time and process RSS. By default it creates 20,000 synthetic
384-dimensional vectors; set `QUIPU_VECTOR_BENCH_ROWS=477000` for a larger fixture
and `QUIPU_VECTOR_BENCH_COMPACT=true` to exercise the mirror. To use a private
restored copy instead, set `QUIPU_VECTOR_BENCH_DB` to its path; it is opened
read-only and must already have the complete epoch schema installed. Never
point this probe at a live database. It measures concurrency-one vector work,
not embedding, lexical retrieval, graph hydration or endpoint acceptance.

## Temporal Vector Search

Pass `valid_at` to search embeddings as they existed at a past point in time:

```rust
let results = store.vector_search(&query, 10, Some("2026-03-01T00:00:00Z")).unwrap();
```

Expired embeddings (where `valid_to` is set) are automatically excluded
from current searches.

### Measuring automatic vector writes

The Prometheus endpoint exposes two process counters for committed SQLite
writes through inline and deferred embedding, including snapshot republication.

- `quipu_vector_first_inserts_total` counts inserts with no retained vector
  for the entity. Pruning can erase earlier history.
- `quipu_vector_replacements_total{input="changed|unchanged|unknown"}` compares
  the input bytes with the latest retained text by `valid_from`, including
  rows closed during collection. Empty or non-text prior input is unknown.
  No input, entity or graph identifiers are exported.

Unchanged skips, stale work, retirements alone and rollbacks contribute nothing.
Rewriting the same version counts once even if the row count stays flat.
These counters exclude external backends, direct vector maintenance and writes
under a caller-owned outer transaction whose commit the embedding code cannot
observe. They reset on process restart and aggregate stores in that process.
Check scrape continuity, store identity and writer coverage before comparing
increases with changes in superseded rows. Reverting the instrumentation
requires no database migration.

### Retention of superseded embeddings

Each change to an entity's embedded text closes its current embedding
(`valid_to` is set) and stores a new one. The server keeps closed embeddings
for `[quipu.embedding] superseded_retention_days` days (default 30) and then
deletes them, hourly, at most `superseded_prune_max_per_pass` rows (default
50 000) per pass. Current embeddings are never deleted. A closed row whose
`valid_to` is not a parseable timestamp is kept.

A bounded prune atomically records a persistent, monotonic boundary of complete
historical embedding coverage. A semantic `valid_at` before that boundary
returns an explicit `embedding history UNKNOWN` verification error, rather
than a partial result or surviving neighbouring embeddings. Current reads and
historical reads at or after the boundary keep their normal validity filters.
This is conservative: an unchanged entity can still have an older current
embedding, but its survival cannot prove the historical ranking is complete.

The boundary survives reopening, read-only connections, and later disabling or
extending retention. Configuration changes cannot recover embeddings already
deleted. Coverage is checked around SQLite scoring and metadata loading so a
prune between those phases cannot silently remove the best historical match.
The additive schema change creates only the boundary table; it neither prunes
nor rewrites existing vectors. An old read-only database must first be opened
by the current writer to install that schema. Fact and keyword history are
unaffected. A setting of `superseded_retention_days = 0` still prevents pruning;
it does not erase a previously recorded loss of embedding history.

Deleted rows free pages for reuse inside the database file, so the file
stops growing; it does not shrink until the database is vacuumed.
Retention runs only on the SQLite vector backend's table.

Progress is exported on `/metrics` once retention has run:
`quipu_vector_retention_pruned_total` (rows deleted),
`quipu_vector_retention_last_pass_rows`,
`quipu_vector_retention_last_pass_capped` (1 while a backlog remains, 0 once
a pass found nothing more to delete), `quipu_vector_retention_last_pass_end_seconds`,
and `quipu_vector_retention_batch_held_seconds`, a histogram of how long each
delete batch held the store lock. A failed pass records no pass, so a stale
end time is the sign of a failing prune.
