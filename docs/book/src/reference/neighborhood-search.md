# Strict neighborhood search

This experimental schema applies to owner-authorized `POST /search` and
native MCP `quipu_search`. The switch `[quipu.search].neighborhood` defaults
to false. Keep it off to disable this path. Legacy requests omit both objects.

## Request

```json
{
  "graph": "urn:quipu:graph:root",
  "mode": "hybrid",
  "query": "inference costs",
  "neighborhood": {
    "scope": "strict",
    "seed_query": "engine",
    "via": ["urn:affects"]
  },
  "ontology": {"names": ["architecture"], "types": ["urn:Decision"]},
  "explain": true
}
```

The example shows all required fields plus optional `types` and `explain`.
The two nonempty queries serve different purposes. Only `query` determines
ranking and term coverage. Unknown fields, nulls and other scopes are errors.

| Object | Additional fields and limits |
| --- | --- |
| Request | Optional finite `embedding` array, RFC 3339 `valid_at`, boolean `explain` (false), `limit` (10, range 1 through the smaller of 1000 and the server cap), `fusion` (rrf or weighted), `alpha` (0.5, strictly between zero and one), `rrf_k` (60, at least one). |
| Neighborhood | 1–16 predicate IRIs in `via`. Keyword-only `seed_mode`, `seed_limit` (3, range 1–10), `max_hops` (2, range 0–4), `direction` (both, in or out), `include_seeds` (false, required true at zero hops). |
| Ontology | 1–8 registry names. Up to 16 type IRIs, any one sufficient. Booleans `include_subclasses` and `include_subproperties` default true, `include_inverse_properties` defaults false. |

## Response and replay

Require both `neighborhood.contract = "quipu-neighborhood/v1"` and
`context.contract = "quipu-context/v1"`. Missing contracts, ignored controls
and request failures mean UNKNOWN. An expired deadline is a timeout.
A successful response has `ranking = "hybrid"` and these fields.

| Field | Meaning |
| --- | --- |
| `neighborhood` | Strict scope, `snapshot_tx`, status, seed count, reached and eligible counts, scanned edges, skipped hubs, first incomplete hop, reasons, keyword bounds and truncation flag. `candidate_limit` caps each branch. `cutoffs` reports actual seed, lexical and vector overflow separately. |
| `results`, `count` | REST ranked candidates and their number. Each row has entity, text, graph, source, validity, fusion rank, score, nullable BM25 and similarity. |
| `context_results`, `insufficient_context`, `context` | Only supported rows passing the existing hybrid gate. A rejected or unsupported top hit prevents admission. Native MCP returns these rows in both arrays and counts only these rows. |
| `support` on each supported row | Stable assertion references even in compact mode. Each key hashes the ROOT graph, RDF subject, predicate, typed object and assertion transaction. Closing an interval leaves the key unchanged. |
| `evidence` | Expanded mode only. Map from reference to one assertion or ontology axiom. MCP includes only entries reached from admitted rows. |

An expanded row's `explain` records the seed IRI, seed rank and label fact,
hop count, ordered `path` steps (fact, direction, ordered axiom keys),
optional `type_proof`, separate branch sources with support keys, scores,
local ranks and contributions. Facts include the original RDF terms, graph,
transaction, source when recorded and validity interval. Axioms retain the
asserted triple, ontology name, version and SHA-256 of the Turtle source.
Keep the request, pinned database, model and query input for replay.
Expanded `replay` metadata includes the query vector SHA-256 (little-endian
float32), model recipe when available and ranking parameters. A supplied
vector has no implied model identity.

Complete empty searches report `no_seeds`, `no_eligible_entities` or
`no_candidates`. A missing witness gives `lineage_unavailable`.
An incomplete walk, lexical guard or exhausted evidence budget gives
`partial`. Never cite diagnostic rows on these outcomes.

## Timing

For strict traffic use `quipu_neighborhood_phase_seconds` with phases
`scope_resolution`, `seed_discovery`, `walk`, `scoped_ranking`,
`evidence_admission` and `serialization`. Subtract
`quipu_neighborhood_request_duration_seconds{scope="strict"}` buckets from
the corresponding HTTP search buckets to recover legacy traffic. Expanded
scope is reserved. Neither histogram labels queries, graphs or proof keys.
