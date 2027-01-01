# Central composed reads

Central `/query` and `/ask` can read routed graph-set members when
`[quipu.graph_sets] central_reads = true` is explicitly configured. The default
is false. With no configured composed dataset, the existing query path and
response bytes are unchanged.

This switch requires the existing `[quipu.graph_sets.reads]` table for its
timeout and shared memory reservations. Both read endpoints share that one
admission budget. Startup shares the admitted owners and borrows the server's
legacy writer; it never opens another writable legacy connection. Owner read
policy files and registries still receive the existing startup validation.

## Local readers on a split server

Enabling `[quipu.graph_sets]` limits feeds and projections to the local
store even when `central_reads` is off. The server checks the admitted
owner catalog after authorization. An explicit routed graph returns HTTP
503 with `"outcome": "incomplete-read"` and the physical owner's graph IRI
in `error`. No rows or SSE frames precede the refusal. On `/feed/ws` the
server checks each subscription and sends `quipu.error` for a foreign
graph. Other subscriptions stay open.

Successful local responses carry `X-Quipu-Coverage: ROOT and local graphs only`.
JSON pages and WebSocket data envelopes also carry
`"coverage": "ROOT and local graphs only"`. This is the maximum scope.
Existing filters and permissions still apply.

- `/changes` and `/changes/stream` accept a local `graph`, including
  `urn:quipu:graph:root`. Without a graph they exclude even historical
  records from moved graphs. An empty filtered page can advance `next_tx`.
  The cursor and watermark describe only this store.
- `/events` and unfiltered `/events/stream` read ROOT. Use `/events/graph`
  or `/events/stream` with `graph` for a local named graph.
- `/projections` checks both `graph` and every member of `graphs`. One
  foreign graph rejects the whole request. Omitting both keeps the
  existing ROOT default for data reads. Lists describe local definitions.

On refusal, keep the last known cursor. Do not infer an empty result or
refresh a cache from it. To read a moved graph, use its owner's feed and
establish a checkpoint for that store and log epoch. For a current query,
enable central reads and send equivalent SPARQL to `/query` with explicit
`FROM` or `GRAPH` clauses. This does not resume a feed. Single-store
servers keep their existing behavior.

## Search after a move

When a graph moves to its own file, the central file keeps a frozen copy.
Search endpoints read only the central file, so they leave every moved graph
out and say so. This applies whether or not `central_reads` is on.

| Endpoint | Request that covers a moved graph | Request that names one |
|---|---|---|
| `/search` | other graphs answer; note | refused |
| `/hybrid_search`, `/search_query` | other graphs answer; note | a `sparql` filter or query graph is refused, also in `/search` |
| `/resolve`, `/unified_search`, `/search/nodes` | other graphs answer; note | no graph selector |

The note is `"complete": false` in the answer and in `search_scope`, with the
graphs in `search_scope.moved_graphs`:

```json
{"count": 0, "results": [], "complete": false,
 "search_scope": {"complete": false,
                  "moved_graphs": ["https://example.org/app/data"]}}
```

An empty answer with this note does not mean that the item does not exist, and
an empty `/resolve` answer does not mean that the name is free. Read a moved
graph with `/query` and an explicit `GRAPH` or `FROM`.

A refusal is HTTP 400 with `"code": "graph_moved"`, the `graph` and a one-line
`reason`. `require_complete` is refused in the same way while a moved graph is
in scope. A `GRAPH ?g` filter needs `FROM NAMED` or `VALUES`, as in `/query`.
`/search/nodes` keeps the note when its vector half fails and only labels from
ROOT answer.

`/search_nodes`, `/search_facts` and `/context` read ROOT, which never moves,
so their answers do not change. After a planned reverse and a restart with the
new catalog, the graphs are searchable again. Without `[quipu.graph_sets]`
nothing here applies.

## Other reads of a moved graph

A read that names a moved graph gets the same HTTP 400 `graph_moved` instead of
the frozen copy. `HEAD` gets the same status without a body.

| Read | Moved graph |
|---|---|
| `GET /rdf-graph-store`, also with `transport=compact-v1` | refused; it has no pinned form |
| `GET /diff` | refused when a side is `main`; two `tx:N` sides answer from history |
| `GET` and `POST /query` | composed with `central_reads` on; with it off refused, but an integer `tx` answers from history |
| `GET /fluent/current`, `GET /graph/writer-instance` | refused |
| `GET /graphs` | the row describes the frozen copy and has `"moved": true` |
| `/export`, `/share`, `/project`, `/render`, `/overlay/compose`, `/align/propose` | refused |
| `/acquire`, `/acquire/composed`, `/share/asof` | refused without `tx`; a pinned read answers from history |
| `/acquire/eligibility` | the graph has status `refused` |
| `/entity_history` with `graph` | refused without `until_tx`; `observation_only` answers, because it returns no history |
| `/policy/check` whose `claim`, stored claim or `evidence_probe` reads it | refused without `tx`; a pinned check judges history |
| `/projections` that names it in `graph` or `graphs` | HTTP 503 `incomplete-read`, as [above](#local-readers-on-a-split-server); without a graph the rows are ROOT's |
| `/entity_ref` with `graph`, actions `verify` and `mint` | refused, also when the frozen copy already holds the key |
| `/reason` with `graph` | refused, so nothing is derived from old premises |
| `/retract/source` with `graph` | refused, the plan too |
| `/embed_backfill_graph` | refused |
| `/proposals` with `plan`, `/proposal/accept` with `dry_run` | the plan lists it in `moved_graphs`: `named_graphs` and `snapshots` were read without its current data |
| `/patch`, `/episode`, `/knot` | refused, also when the frozen copy already holds the change. An episode that is routed to the owner is written there |
| `/episode/retract` | refused, with nothing retracted, while the episode still has facts in a moved graph. The answer lists those graphs; see [`POST /episode/retract`](rest-api.md#post-episoderetract) |
| `/import/promote` with `target_graph` or `retire_from` | refused, the dry run too |

History is what the central file recorded before the move. It never shows what
was written later. `PUT`, `POST` and `DELETE` of `/rdf-graph-store` on a moved
graph are refused by the fence in the file, whatever the server is told.

## Write permissions after a move

The central writer cannot use the frozen copy to authorize a change.
A [predicate grant](scoped-writers.md) with a moved `class_graph` returns
`graph_moved` on both reads and writes. If a live policy claim or evidence
probe reads a moved graph, the write rolls back with `graph_moved` and the
policy IRI in the reason. This applies even with `central_reads` enabled.
ROOT-only policies and historical checks pinned to a transaction are unchanged.

## Named queries on a split server

`POST /ask` lists the catalog and answers ROOT and local queries even with
`central_reads` off. The server binds parameters before planning each request.
An explicit `graph` replaces the stored dataset default. A template's own
`FROM` and `FROM NAMED` clauses still take precedence.

For a routed graph, enable `central_reads` and supply the same bearer as for
`/query`. The server reads all selected graphs at one consistent cut and
rechecks the reader before returning the usual named-query JSON. A denied
reader gets 403. A missing owner or disabled central reader returns 503
`incomplete-read` without rows. No query falls back to the local subset.

The only stored query in the repository tests refused for an unbounded
graph set is `everything` in `graph_variable_tests.rs`. Its `GRAPH ?g`
ranges over every named graph, including local graphs outside the catalog.
The 400 error names the query. Add `FROM NAMED` clauses or bind `?g` with
`VALUES` in the same group. Other names remain available.

## Authority and dataset selection

Central reads carry the request's existing full reader authority: named crew
bearers and the legacy shared bearer. They do not require or create owner
grants. Anonymous, scoped writer and attested identities cannot compose.
The central credential registry is read again before publication; revocation
discards the buffered answer and returns 403.

For current reads, `timeout_secs` covers the whole request across all selected
members. Crossing a wall-clock second during the final fraction of that budget
does not expire the request early. The server checks the monotonic deadline
before publishing the result.

Use explicit `GRAPH <iri>`, `FROM`, or `FROM NAMED` clauses to select routed
graphs. The implicit default graph stays ROOT. A query that selects only legacy
graphs takes the existing path. See [graph variables](#graph-variables) for
`GRAPH ?g`.

Fixed object IRIs are resolved across the selected owners' dictionaries, even
when the legacy file has never interned them. For example, a comment-family
query `?comment <https://schema.org/parentItem> <urn:item> . ?comment ?p ?o`
inside an explicitly selected project graph returns the comment facts when
both the comment and item identifiers exist only in the routed owner.
Explicit joins between selected member graphs use the same composed dataset;
selecting a member does not add its facts to the implicit ROOT default.

Composed queries support plain current reads, plus the single-owner
historical pin described below. A scalar `tx`, valid time, federation,
execution profiles, request-level graph/fork selection, graph-kind expansion
and entailment are refused with 400. Use explicit dataset clauses for graph
selection. SERVICE cannot join a composed read. An unavailable or stale member
returns 503 with `"outcome": "incomplete-read"`; it never becomes an empty
successful answer.

One composed read selects at most the catalog's `max_graphs` logical graphs
and attaches at most the configured number of physical owner files (graphs
that share a file count once). A selection over either bound is refused with
400 and names the bound. A `GRAPH ?g` with no known range, a graph that is not
a graph-set member, and `SERVICE` are refused the same way.

Both current and owner-pinned queries accept at most 65,536 UTF-8 bytes of
SPARQL text. Count the decoded `query` string, excluding the JSON envelope.
For an otherwise valid request over this limit, the current view returns
403 and the owner history handler returns 400. The response reservation
limits output separately.

## Graph variables

With routed members configured, `GRAPH ?g` is answered only when the query
itself says which graphs the variable can take. Name them in one of two ways:

- `FROM NAMED <iri>` for each graph.
- `VALUES` in the same group as the `GRAPH` clause:

```sparql
SELECT ?g ?s WHERE {
  VALUES ?g { <urn:app> <urn:refs> }
  GRAPH ?g { ?s ?p ?o }
}
```

The answer has the same rows as one store holding all the data, whichever file
keeps each graph. A graph listed in `VALUES` counts as selected, so it must be
a graph-set member and it counts toward `max_graphs`. When a query has both,
`FROM NAMED` decides which graphs exist and `VALUES` picks among them.

`VALUES` also covers a `GRAPH ?g` inside `OPTIONAL`, `UNION`, `FILTER EXISTS`,
`FILTER NOT EXISTS`, or a subselect that projects `?g`, when that `VALUES`
always binds the variable.

These forms are refused with 400, because the server cannot prove which graphs
they need:

| Form | What to do |
| --- | --- |
| `GRAPH ?g` with neither `FROM NAMED` nor `VALUES` | Add either one |
| `?g` bound by data, such as `?m <urn:in> ?g . GRAPH ?g { … }` | Add `FROM NAMED` |
| `UNDEF` in the `VALUES` column, or `VALUES` in only one `UNION` branch | Bind the variable in every row and branch |
| `VALUES` outside a subselect that hides `?g` or has `LIMIT` or `OFFSET` | Move `VALUES` inside, or add `FROM NAMED` |
| `VALUES` outside a nested group whose `OPTIONAL` holds the `GRAPH ?g` | Move `VALUES` into the nested group, or add `FROM NAMED` |
| In `/query`, a [dataset](../concepts/named-graphs.md) with a routed member in `FROM`, `FROM NAMED` or `graph` | Name its graphs instead |

A caller who may not read a selected graph gets 403 for the whole query. On
[`/graph-sets/query`](rest-api.md), a graph listed in `VALUES` is checked
like a fixed `GRAPH <iri>`: an ungranted graph is denied, not left out.

## Owner-qualified history

There is no scalar transaction order across owner files, so a scalar `tx` on a
composed read is refused. A `tx` **object** pins one owner instead:

```json
{"query": "SELECT ?o FROM <urn:app> WHERE { <urn:s> <urn:p> ?o }",
 "tx": {"store_id": "…", "log_epoch": "…", "local_tx": 42}}
```

Replace both placeholder strings and the example transaction number with
values from the same log entry. The read evaluates against that one routed
owner as of `local_tx`. Obtain the coordinates from the owner-qualified log
(`GET /transactions?qualified=true`).
The pin is refused with 400 (`owner history refused: …`) when:

- the coordinate has missing or extra fields;
- `store_id` names no configured owner, or `log_epoch` is not that owner's
  current epoch;
- `local_tx` is negative or above the owner's published head;
- any selected graph belongs to a different owner (`cross-owner pin`), including
  a pin that names the legacy file;
- the query text exceeds 65,536 bytes;
- `X-Quipu-Require-Substring` is present (the substring contract is current
  only).

The [strict RDF term format](rdf-terms-v2.md) rejects an object-valued
`tx` with `unsupported-kind` before the history handler runs.

A pinned read never captures the legacy file and never unions owners. An
unavailable owner returns `503 incomplete-read` rather than a partial answer.
The credential is checked again before publication, as for current reads. This
is the only historical mode a composed read offers; a read across several
owners at an earlier cut is not available.

`GET /transactions?qualified=true`, or any request carrying `cursor`, returns
one merged log of every configured owner. Each entry carries `store_id`,
`log_epoch` and `local_tx`, never a scalar `id`. `next_cursor` is the vector of
per-owner positions; pass it back as `cursor` (JSON) to continue. A cursor
must name every owner exactly once at its current epoch. A scalar `since` is
refused as ambiguous. `limit` defaults to 1000 and is clamped to 1–10,000.
Without `qualified` or `cursor`, `/transactions` keeps the legacy response.

## Capturing a snapshot

A composed read can overlap a long ROOT publish: it reads ROOT at its last
committed WAL snapshot and never waits for the uncommitted publish. Routed
owners are fenced during capture, and the attached ROOT identity, epoch and
transaction head must match the captured cut. A ROOT commit racing capture,
or temporary pool/fence contention is retried only within the configured
request deadline, releasing every partial capture before retrying. Exhaustion
at the deadline or an unavailable member returns `503 incomplete-read`;
no partial or weaker snapshot is returned. This deadline (the `reads`
table's `timeout_secs`) bounds admission, capture and its retries; it is not
an evaluation timeout for the query once the cut is captured.

Absent Accept, `*/*`, and `application/json` keep the central bespoke rows JSON.
Explicit standard Accept headers use the existing W3C serializers. Standard
SPARQL protocol requests retain their standard default formats. Responses are
buffered within the configured response reservation, then authority and the
captured owner bindings are checked before publication. Composed requests
bypass the legacy-only singleflight cache.

## Substring contract

`X-Quipu-Require-Substring: v6` is supported for current local composed reads.
Every physically mounted file, including legacy, must have its own complete v6
index. The reader checks the exact index and maintenance-trigger definitions
and completed backfill progress inside the same fenced SQLite snapshot used
for evaluation. Success includes `X-Quipu-Substring-Index: v6`.

Prepare each existing file explicitly on its sole writer using the
[substring backfill](substring-search.md) before enabling composed search.
`quipu pilot set-prepare` does this for a new owner file whose source has a
complete index; an [enrolled file](../recipes/graph-set-preparation.md#substring-index)
cannot get one later.
The index covers all member graphs in that file; future writes maintain it
through the same transactional triggers as the legacy store. Owner initialization
may call `Store::backfill_substring_batch` on the supplied writer before admission.
Never open a second writer to prepare a running owner. Reads do not backfill.

Missing, incomplete or unsupported indexes return HTTP 400 with the message
`supported complete substring index is not ready; explicit operator preparation
is required`. An applied but unpublished participant batch also refuses this
contract: a current-only index cannot prove an earlier publication cut. No
substring header is stamped on a refusal. Candidate lookups use each file's own
FTS rowids, preserving the selected graph predicates; rowids never cross files.

## Timing current composed reads

Set `log_query_phases = true` in the server configuration to include
`composed_phases_ns` and `composed_total_ns` in the worker's
`query_observation_end` record. The intervals sum to the time from observation
creation through response construction or failure. This excludes earlier
routing and later HTTP delivery. Compare the total with request duration
separately. Store wait, hold and dispatch overlap these intervals.

`pre_worker` includes authentication and dispatch. `capture` includes permit
wait and snapshot retries. Subsequent intervals cover authorization, view
setup, query preparation, SPARQL, result processing, serialization, credential
recheck, snapshot release and response handling. A failure charges cleanup
to the active interval until the next boundary. Unreached phases are absent.
`peak_alloc_bytes` measures the worker's heap high-water mark.

For two constant named graphs with independent triple variables and a
shared subject, the evaluator can use the complete right side to restrict
the left scan. It expands subject IDs across dictionaries and retains the
ordinary join order and multiplicities. An oversized right side falls back
to the ordinary plan. During the grouped right scan, the evaluator remembers
up to 16,384 physical-to-canonical ID mappings and 16,384 validated subject
or predicate references. Further IDs use ordinary dictionary lookups.
Both caches expire at the end of that scan.

The probe records `sparql_right_scan`, `sparql_subjects`,
`sparql_left_scan` and `sparql_join` separately from the remaining `sparql`
interval. A standalone independent named scan can stop at the
response ceiling plus one row to establish truncation. For a current
`SELECT ?s WHERE { GRAPH <urn:app> { ?s ?p ?o } }` read, the evaluator
streams facts in physical subject order. It counts successful bindings
after canonical triple deduplication, so distinct triples with the same
subject still produce repeated rows. Projections that expose predicate
or object order retain the grouped scan for this response cap.

For a synthetic offline profile on a host with capacity for five million
facts and an 11 GiB service allocation, run the ignored server test with
explicit opt-in. It uses temporary files, a 5 GiB query reservation and the
ten-second deadline. Both controls must succeed with the expected count
and truncation flag. The peak check runs after each request, so use a memory-limited test environment.

```sh
QUIPU_RUN_ROUTED_SCALE=1 just test --release --bin quipu-server routed_scale_profile -- --ignored --nocapture
```
