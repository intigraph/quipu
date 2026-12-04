# Parallel graph search

Status: implementation plan and acceptance contract.

New stores discover ROOT and registered memory graphs without a maintained
inclusion list. Legacy stores retain their persisted ROOT scope regardless of
`parallel`; broadening requires explicit `default_graph_scope` or `default_graphs`
configuration. Explicit caller scopes and configured exclusions still narrow
the request. Metadata and inferred companion graphs remain excluded from
implicit discovery. This supersedes the serial union approach for ordinary
SQLite search; the proposed lexical router is not needed for memory graphs.

Each selected graph is a shard. A shard owns an independent read-only SQLite
connection to its source file: the main database or its registered read-only
attachment. Graph IRIs, not numeric term IDs, cross shard boundaries. Existing
mini-store materialization and merge-back remain responsible for storage and
identity; search neither moves directives nor creates a second write path.

Fan out concurrently with one bounded deadline, including reader preparation.
A timed-out, busy, unavailable or capacity-limited shard contributes no hits and
is named in coverage. Never convert incomplete coverage into a global 408 or
an assertion that the requested knowledge is absent. Bound live shard workers
and refuse to queue more work behind an unfinished search on the same reader.
Cancellation is cooperative inside SQLite/vector scans; the response does not
wait for a worker that has not yet acknowledged cancellation.

Run existing BM25/vector fusion within each shard. Merge by full entity IRI
using reciprocal rank fusion across shards, with min-max normalized shard
scores as a deterministic secondary ordering. Preserve original scores and
graph/store provenance for every contribution. Admit agent context after the
merge, using the existing lexical/cosine evidence rules rather than comparing
RRF scores with cosine thresholds. REST and native MCP use the same library
entry point; remote recall/search clients inherit the REST behavior.

Identical shard retrieval metadata is preserved at the response level, including
server-derived embedding markers and degraded backend notices. Differing backend
metadata remains in shard provenance; caller-supplied vectors do not acquire a
server-derived marker. Incomplete coverage reports a partial retrieval status.

The default `shard_timeout_ms = 750` bounds shard work including reader preparation.
The effective shard budget is the smaller of this value and the remaining
`request_timeout_ms` budget. Embedding, merge, hydration and context admission
also consume request time; the shard deadline does not reserve time for them.
Configure the request budget above the shard budget with measured headroom for
those stages (for example, 1000 ms versus 750 ms is a starting point, not a
latency guarantee). A shard finishing at 749 ms still needs that headroom; a
shorter request budget can expire during response processing.

Roll back execution with `parallel = false`. Scope remains unchanged; use an
explicit `default_graph_scope = "root"` only when ROOT retrieval is intended.
External vector delegates and in-memory stores retain their existing execution
path because an independent SQLite reader cannot reproduce those backends.
Anchored and structured requests retain their specialized contracts.

Acceptance requires file-backed controls for ROOT, a named memory plane, a
separate attached directive database, duplicate IRIs, exclusions, historical
scope, and an intentionally delayed shard. After the normal deployment, verify
the actual November 30 directive with `dinosaur names` and measure at least 100
ROOT-plus-memory searches on kota: p95 must be below one second. Fixture timings
are not production acceptance. No production data migration is implicit.
