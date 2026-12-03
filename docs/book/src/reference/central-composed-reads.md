# Central composed reads

Central `/query` can read routed graph-set members when
`[quipu.graph_sets] central_reads = true` is explicitly configured. The default
is false. With no configured composed dataset, the existing query path and
response bytes are unchanged.

This switch requires the existing `[quipu.graph_sets.reads]` table for its
timeout and shared memory reservations. Both read endpoints share that one
admission budget. Startup shares the admitted owners and borrows the server's
legacy writer; it never opens another writable legacy connection. Owner read
policy files and registries still receive the existing startup validation.

Central reads carry the request's existing full reader authority: named crew
bearers and the legacy shared bearer. They do not require or create owner
grants. Anonymous, scoped writer and attested identities cannot compose.
The central credential registry is read again before publication; revocation
discards the buffered answer and returns 403.

Use explicit `GRAPH <iri>`, `FROM`, or `FROM NAMED` clauses to select routed
graphs. The implicit default graph stays ROOT. A query that selects only legacy
graphs takes the existing path. With routed members configured, `GRAPH ?g`
requires `FROM NAMED` so that it cannot silently omit routed graphs.

Fixed object IRIs are resolved across the selected owners' dictionaries, even
when the legacy file has never interned them. For example, a comment-family
query `?comment <https://schema.org/parentItem> <urn:item> . ?comment ?p ?o`
inside an explicitly selected project graph returns the comment facts when
both the comment and item identifiers exist only in the routed owner.
Explicit joins between selected member graphs use the same composed dataset;
selecting a member does not add its facts to the implicit ROOT default.

Composed queries support plain current reads. Transactions, valid time,
federation, execution profiles, request-level graph/fork
selection, graph-kind expansion and entailment are refused with 400. Use
explicit dataset clauses for graph selection. SERVICE cannot join a composed
read. An unavailable or stale member returns 503 with
`"outcome": "incomplete-read"`; it never becomes an empty successful answer.

A composed read can overlap a long ROOT publish: it reads ROOT at its last
committed WAL snapshot and never waits for the uncommitted publish. Routed
owners are fenced during capture, and the attached ROOT identity, epoch and
transaction head must match the captured cut. A ROOT commit racing capture,
or temporary pool/fence contention is retried only within the configured
request deadline, releasing every partial capture before retrying. Exhaustion
at the deadline or an unavailable member returns `503 incomplete-read`;
no partial or weaker snapshot is returned.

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
The index covers all member graphs in that file; future writes maintain it
through the same transactional triggers as the legacy store. Owner initialization
may call `Store::backfill_substring_batch` on the supplied writer before admission.
Never open a second writer to prepare a running owner. Reads do not backfill.

Missing, incomplete or unsupported indexes return the existing named refusal:
`supported complete substring index is not ready; explicit operator preparation
is required`. An applied but unpublished participant batch also refuses this
contract: a current-only index cannot prove an earlier publication cut. No
substring header is stamped on a refusal. Candidate lookups use each file's own
FTS rowids, preserving the selected graph predicates; rowids never cross files.
