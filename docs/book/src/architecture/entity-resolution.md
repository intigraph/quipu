# Entity Resolution

## Typed write admission

When episode resolution and **strict mode** are enabled, a new entity with a near name
and the same asserted class as a stored entity requires adjudication before
commit. An omitted type cannot bypass admission. Existing IRIs remain writable; this does
not merge existing fragments or rewrite identifiers. The configured threshold
still controls name similarity. Type filtering precedes admission truncation,
so unrelated kinds cannot hide a compatible match outside the displayed top-k.

Container numbers are identities rather than fuzzy spelling: `CT101`, `ct-101`
and `CT-101-guest` require a decision, while `ct-101` and `ct-102` are distinct.
Opaque work/commit IDs and qualified code symbols retain their separate roles.
Aliases in one incoming batch are checked before either entity is stored.

Reuse the existing entity IRI/name, or declare its exact IRI in `distinct_from`
with a nonempty `properties.distinctReason`. The reason and distinction are
stored atomically with the entity. Existing recorded distinctions remain valid.
No similarity score establishes identity automatically. If the store changes
during the read/commit interval, typed admission must be recomputed; a stale
advisory result cannot admit a concurrent duplicate. Hint mode remains advisory;
this does not silently enable strict mode. A measured dry run is required before
changing the governed endpoint's configuration.

The regression suite checks refusal without a new transaction, different
container IDs/kinds, safe reassertion and a reasoned distinct write. Precision
measurements must identify the sampled population and unadjudicated pairs;
a numeric-ID sample does not establish general semantic precision.

> **Implementation status (2026-08-12):** ✅ **Built.** The resolver lives in
> `src/resolution/mod.rs` (embedding + Jaro-Winkler matching, dedup by IRI,
> `top_k`); `[quipu.resolution]` config is parsed and applied; episode ingest
> returns `resolution_hints` (`src/episode/mod.rs`); the `quipu_resolve_entity`
> MCP tool (`src/mcp/resolution.rs`) and the `POST /resolve` probe are wired,
> with `strict_mode` enforced on ingest. See `docs/design/entity-resolution.md`.

Independent ingests mint independent entities. Two agents describing the same
service — one as `example-service`, one as `Example Service` — produce two
IRIs, and every fact after that fragments across them. Entity resolution is
the countermeasure: before (or instead of) a write, it asks the graph "does
something like this already exist?" and returns scored candidates.

## Scoring

`resolve_entity` in `src/resolution/mod.rs` runs two matchers and merges their
results:

1. **Embedding similarity** — the proposed name and properties are joined into
   one text, embedded, and searched against the existing vector index (SQLite
   or LanceDB — the same index `/search` uses, no separate store). Only runs
   when an embedding provider is configured.
   The search returns entity ids and scores at or above the threshold, up to
   three times `top_k` of them.
2. **Canonical name matching** — the name is compared against every current
   `rdfs:label` value. A case-insensitive exact match scores `1.0`; otherwise
   Jaro-Winkler string similarity applies, which catches typos and case
   variations that embeddings miss.

Candidates above the threshold from both phases are merged, deduplicated by
IRI (highest score wins), sorted descending, and truncated to `top_k`. Each
candidate carries an explanation:

```json
{
  "iri": "http://example.org/ontology/example-service",
  "score": 0.92,
  "matched_on": "canonical_name:jaro_winkler:0.92"
}
```

`matched_on` is one of `canonical_name:exact`,
`canonical_name:jaro_winkler:<score>`, or `embedding:<score>` — agents use it
to decide how much to trust the match. An ingest hint for a node that already
exists by IRI reads `exact_iri` (see [Ingest-time hints](#ingest-time-hints)).

## Two surfaces

### On-demand probe

`POST /resolve` (handler `tool_resolve_entity`, also exposed as the
`quipu_resolve_entity` MCP tool) answers "what would resolution say?" without
writing anything — no transaction, no vectors, guaranteed by test rather than
by signature. It works even when `[quipu.resolution].enabled = false` and
needs no bearer token:

```bash
curl -s localhost:3030/resolve -X POST \
  -H "Content-Type: application/json" \
  -d '{"name": "example-service", "properties": {"type": "DatabaseService"}}'
```

The response is `has_matches`, `candidates`, and `count`. Optional `top_k` and
`threshold` default to the `[quipu.resolution]` config. A probe lists
candidates. Typed admission also checks the incoming batch, class compatibility
and recorded distinctions before allowing a write.

### Probe timing

For each `POST /resolve`, the primary adds a `resolve` object to its
`request_complete` log. The response body is unchanged. The profile only
classifies the input as `name`, `properties` (nonempty object), or `unknown`.
The `labels` interval includes the cache key's log epoch read and generation
check, so both contribute to the end-to-end percentiles even on cache hits.
Check `resolve.cache` before attributing label time to a scan. A `hit` reuses
the index and `catch_up` applies a transaction delta. A `cold` scan starts
without an index. A read-only worker retains that scan if the generation
stays stable in autocommit mode. Other scans report `uncertified`,
`disabled`, `in_transaction` or `key_error`. A missing provider still incurs
an embedding check but skips vector search.

Interleaved commits can leave the index several transactions behind.
The next reader or warmer catches up from the transaction log when the
store generation still matches. Retaining that snapshot does not increment
the `not_predecessor` clear counter. A changed log epoch or an
`owl:sameAs` change still requires a full scan.

A catch-up reads only the facts written or closed since the snapshot, by
transaction id, so its database cost follows the size of the change and not the
size of the store. Readers that share a snapshot take turns: the first one
catches it up and the others reuse the result, which counts as a `hit`.

The primary includes worker counts in `quipu_resolution_label_index_total`,
`quipu_resolution_label_warm_total` and
`quipu_resolution_label_cache_cleared_total`. Each worker supplies cumulative
counts on its next forwarded response. Idle workers can lag until then.
Repeated or out-of-order responses cannot double count a lookup.

Use `total_ns` for HTTP elapsed through response construction. Add only
`phases_ns` entries. Handler start and end are offsets within the serving
hop, after JSON extraction and through response conversion. `handler_ns`
and `worker_ns` are inclusive cross-checks. On routed calls, IPC excludes
the verified worker interval. Worker ingress and egress appear separately.
An unobserved route has no verified breakdown. An interrupted handler or
a mismatch sets `valid` to false. Late work increments
`quipu_resolve_late_total` once per affected call.

Check coverage and aggregate exclusive seconds over the same hour with
these PromQL queries. Replace `<client>` in both examples with the
normalized HTTP client name. Missing names become `unattributed`. Each
process retains up to 31 names for resolve metrics and groups additional
names under `other`. Filter logs by the original normalized name even
when metrics overflow. Only complete profiles contribute to phase sums
and counts. Each phase counts once per call that reached it.

```promql
sum by (shape, coverage) (increase(quipu_resolve_requests_total{client="<client>"}[1h]))
sum by (shape, phase) (increase(quipu_resolve_phase_seconds_sum{client="<client>"}[1h]))
sum by (shape, phase) (increase(quipu_resolve_phase_seconds_count{client="<client>"}[1h]))
```

For `POST /hybrid_search`, use the same queries with the prefix
`quipu_hybrid_search_` and inspect `hybrid_search.phases_ns` in primary logs.
A `scoped` request supplies SPARQL and an `unscoped` request omits it.
Compare `embed_query` and `connection` with `sparql` (candidate selection),
`vector_search` (including entity lookup and scoring), `candidates`
(filtering and result construction), `vector_count` and `serialization`.
A supplied embedding skips provider work.

For exact samples, filter primary JSON logs to the same hour. Group by
shape and repeat for calls over five seconds. Compute nearest-rank
percentiles from all recorded HTTP totals, including transport failures.
Only complete profiles contribute to exclusive sums. Compare `complete`
with `n` in each group and check for missing profiles before attributing
the tail. Shape alone cannot identify which client operation made a call.

```sh
jq -s '
  def summary:
    sort_by(.total_ns) | length as $n |
    map(select(.valid and .route!="unobserved")) as $ok |
    if $n == 0 then {n:0, complete:0} else
      {n:$n, complete:($ok|length), p50_ns:.[($n*0.50|ceil)-1].total_ns,
       p99_ns:.[($n*0.99|ceil)-1].total_ns,
       sums_ns:(reduce ($ok[].phases_ns | to_entries[]) as $p
         ({}; .[$p.key] += $p.value))}
    end;
  map(select(.event=="request_complete" and .endpoint=="/resolve"
             and .client=="<client>"))
  | {missing:map(select(.resolve==null))|length,
     groups:[map(.resolve | select(.!=null)) | group_by(.shape)[]
       | {shape:.[0].shape, all:summary,
          slow:(map(select(.total_ns>5000000000))|summary)}]}
' primary-hour.jsonl
```

### Ingest-time hints

When resolution is enabled, episode ingest
(`ingest_episode_with_resolution`) resolves each node before writing. Matches
do not block the write — they ride along in the response as
`resolution_hints`, one entry per node with candidates:

```json
{
  "tx_id": 42,
  "count": 3,
  "resolution_hints": [
    {
      "node": "example-service",
      "candidates": [
        { "iri": "http://…/example-service", "score": 0.91, "matched_on": "embedding:0.91" }
      ]
    }
  ]
}
```

The same field appears on `POST /episode` and the episode MCP tools, which
share one handler.

A node whose own IRI already has current facts in the write's own dataset is
not searched. That dataset is ROOT plus the episode's destination graph
(`graph`, or ROOT when absent), read from the local store. It already
is that entity, and its write updates it rather than minting a second
identity, so embedding it and scoring it against every vector and label
could not change the answer. Strict admission exempts such a node for the
same reason. Its hint is a single candidate, itself:

```json
{ "node": "github.PR_kwDO…", "candidates": [
  { "iri": "http://…/github.PR_kwDO…", "score": 1.0, "matched_on": "exact_iri" }
] }
```

Other near-duplicates of an existing entity are therefore not repeated on
every write that updates it; `POST /resolve` still reports them on demand. A
node new to the graph, including one whose IRI so far appears only as the
object of a fact, is resolved exactly as before. So is a node whose IRI
holds facts only in some other named graph or an attached layer: the hint is
returned to the writer, so counting those facts would disclose that the IRI
exists in a graph the write did not select. Producers that re-send the
same subject on every event, such as GitHub ingress, skip most of their
reader preparation this way.

## What it does not do

Resolution **proposes; it never merges**. Advisory mode (the default) writes
the new entity anyway and leaves the reuse-or-keep decision to the caller.
With `strict_mode = true`, ingest goes further: a write whose node matches an
existing entity is rejected outright, and the error names the top candidate —
the caller must reuse the existing IRI, or assert `quipu:distinctFrom` to
record that the entities are intentionally separate. There is no automatic
dedup, no silent IRI rewriting, and no background merge job.

`quipu:distinctFrom` excuses exactly the pairing it names, and is stored as a
durable fact, so it is declared once rather than on every re-ingest:

```json
{ "name": "alice_smith", "type": "Person",
  "distinct_from": ["http://example.org/ns/Alice"],
  "properties": { "distinctReason": "different person with a similar name" } }
```

A node that declares `distinct_from` must also carry a nonempty
`properties.distinctReason`, as above (see the typed admission rules at the top
of this page).

That holds for contention too. When two nodes of one write claim the same
existing entity, the response says so in `resolution_contentions` — but it does
not pick a winner. Assigning contested entities would be a judgment made from a
similarity score the caller can see and quipu cannot justify, and quipu leaves
judgments to the reader.

```json
{
  "resolution_contentions": [
    { "iri": "http://aegis.gastown.local/ontology/Alice",
      "claimants": [ {"node": "alice_smith", "score": 0.94},
                     {"node": "a_smith", "score": 0.88} ] }
  ]
}
```

## What resolution can see

On a store with attached layers the two halves have different reach. The
canonical-name half reads the composed fact source, so it sees entities defined
in an attached knowledge pack. The embedding half does not: `vectors` is a
per-database table and a pack may carry a different embedding model, so unioning
the indexes could turn a working search into a dimension-mismatch error.

Every result therefore carries `vector_scope` — `{"kind": "whole_store"}` when
there is nothing attached, `{"kind": "local_only", "attached_layers": N}` when
the embedding half left N layers unsearched. Without it, an empty candidate list
means either "no duplicates" or "the layer your duplicate is in was never
searched", and the caller cannot tell which.

## Configuration

```toml
[quipu.resolution]
enabled = true       # ingest-time hints (default: false)
threshold = 0.85     # similarity floor, 0.0–1.0 (default: 0.85)
top_k = 3            # max candidates per entity (default: 3)
strict_mode = false  # reject near-duplicate writes (default: false)
```

Resolution is off by default, so existing write workflows are unaffected; the
`/resolve` probe answers regardless. A high threshold such as `0.99` narrows
matching sharply but is still a fuzzy similarity floor, not an exact-match
mode. The read-only probe and typed write admission use the same matchers but
are separate calls, so their answers need not agree.

## See also

- [REST API — `POST /resolve`](../reference/rest-api.md)
- [MCP tools — `quipu_resolve_entity`](../reference/mcp-tools.md)
- Design doc: `docs/design/entity-resolution.md`
