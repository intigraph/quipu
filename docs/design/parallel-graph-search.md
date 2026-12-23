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
Refill each freed slot from the remaining selection. An idle reader can serve
another graph in the same file with a fresh snapshot and explicit selector.
Switching files requires a new connection. An unfinished worker keeps its slot.
Coverage counts completed shards as `searched` and the rest as `skipped`,
including graphs still waiting at the deadline.
A timed-out, busy, unavailable or capacity-limited shard contributes no hits and
is named in coverage. Never convert incomplete coverage into a global 408 or
an assertion that the requested knowledge is absent. Bound live shard workers
and refuse to queue more work behind an unfinished search on the same reader.
Cancellation is cooperative inside SQLite/vector scans; the response does not
wait for a worker that has not yet acknowledged cancellation.

Keep existing candidate selection within each shard and key hits by graph plus
full entity IRI. For multiple responses, compute global ranks for cosine and
keyword evidence separately before reciprocal rank fusion. Compare BM25 only
within a shared FTS index. For independent indexes, use query token overlap
in returned text without additional reads. Preserve original scores and
graph/store provenance for every contribution. Admit agent context after the
merge, using the existing lexical/cosine evidence rules rather than comparing
RRF scores with cosine thresholds. REST and native MCP use the same library
entry point; remote recall/search clients inherit the REST behavior.

Identical shard retrieval metadata is preserved at the response level, including
server-derived embedding markers and degraded backend notices. Differing backend
metadata remains in shard provenance; caller-supplied vectors do not acquire a
server-derived marker. Incomplete coverage reports a partial retrieval status.

The default `shard_timeout_ms = 0` derives the multi-shard deadline from 80% of
remaining request time, reserving headroom for merging and admission. Without a
request deadline it uses 30 seconds. A positive value explicitly caps shard work
including reader preparation, bounded by the remaining request time.
Single-shard scopes ignore this cap and run within the overall request budget.
If no selected shard completes, search returns an explicit timeout error rather
than a successful empty response. Partial results remain allowed when at least
one shard completes, even if that completed search has no matches.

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
