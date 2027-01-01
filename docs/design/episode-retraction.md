# Episode-Scoped Logical Retraction

> **Implementation status (2026-07-23, kelly):** ✅ **Implemented** — verified by
> mechanism. `Store::retract_episode_with_policy` + `OrphanPolicy::{Preserve,Refuse,Allow}`
> (`src/store/episode_retract.rs`, both-outcomes tested in `src/store/tests.rs`); the
> `/episode/retract` and single-statement `/retract` routes (`src/server.rs`,
> `src/http_auth.rs` write-endpoints); the `tool_retract_episode` MCP tool
> (`src/mcp/tools.rs`); the `identity_orphans` report + default `preserve` policy are
> all live. Exercised in production during this sweep.
>
> Created: 2026-06-29
> Status: IMPLEMENTED (aegis-hxb); identity-preservation contract added 2026-07-19 (aegis-arup)
> Related: [vision.md](./vision.md), [../book/src/architecture/episodes.md](../book/src/architecture/episodes.md)

## One-Line

Remove an episode's claims across its owning graphs. A fact stays current
while another source claims it. The default identity policy can also keep a
last label or type for a node that other facts still reference.

## The Motivating Problem

Before retraction, `/episode` and `/knot` could only assert facts.
`/cord` reads current facts and `/unravel` supports historical reads.
The bitemporal store supported
retraction internally (`op=Retract`, `valid_to`) but nothing surfaced it. So
removing a bad or test-only episode meant hand-surgery on SQLite.

That is dangerous because episodes reuse **real, shared entity IRIs**. A test
episode that touched `quipu-server` and `kotare` cannot be undone by deleting all
triples about those entities — that would destroy legitimate graph data.

## The unit of retraction is the episode source

A changed episode writes under `episode:{name}` through `transact_to_graph`
or, for `replace_snapshot`, `transact_snapshot` (`src/episode/write.rs`).
The optional JSON `source` becomes `prov:wasAssociatedWith` on the activity.
It does not change the ownership key. An identical retry can return
`unchanged` without creating another transaction.

One source can span multiple transactions and graphs. Conversely, one active
statement in a graph can have several sources. A second source asserting the
same triple adds a claim without duplicating the current fact. Following
`prov:wasGeneratedBy` alone misses bare edges and reified statements, and
looking only at the original transaction misses later owners.

`retract_episode_with_policy` in `src/store/episode_retract.rs` includes
graphs where the episode is only a co-owner. It selects original and shared
claims in each graph before applying the identity policy. For snapshot
replacement, `plan_source_replacement` in `src/store/ops.rs` also includes
`co_owned_facts`, but has its own label retention rule. It can keep a
referenced node's old label if the replacement supplies none. A new label
allows the old one to go, and this rule does not retain types.

### Shared claim example

Repeat the [worked episode](entity-resolution.md#worked-example) with only
the episode name changed from `infra-audit` to `other`. In ROOT, both now
claim the label on `https://example.org/ns/alice_smith`. Check it after
each step with this query:

```sparql
SELECT ?label WHERE {
  <https://example.org/ns/alice_smith> <http://www.w3.org/2000/01/rdf-schema#label> ?label
}
```

| Step | Current rows | Remaining owners of this label |
|------|-------------:|--------------------------------|
| Both episodes ingested | 1 | `infra-audit` and `other` |
| `POST /episode/retract` with `{"name":"infra-audit"}` | 1 | `other` |
| `POST /episode/retract` with `{"name":"other"}` | 0 | None |

The first response includes the label in `statements` and counts its claim
in `retracted`. That count alone cannot tell you how many triples disappeared.
The seed label on `https://example.org/people/Alice` belongs to a different
subject and survives both calls. The source-level regression in
`src/server/source_claims_tests.rs` exercises both removal orders.

## Mechanism: Logical, Not Physical

The store checks identity and shapes in each owning graph, then writes one
retraction transaction per affected graph inside a shared savepoint. A refusal
in any graph rolls back the whole operation. The response lists the graph IRIs,
transaction IDs and claim counts in `graphs`. The top-level `tx_id` identifies
the last transaction.

When the last claim closes, the fact leaves current reads (including `/cord`).
The original assertion and retraction remain available in history.

A graph that moved to its own owner file is outside that savepoint. No write
spans two files, so the store does not try. `retract_episode_with_owners` takes
the owners' present fact counts for the episode and refuses with `GraphMoved`,
before any write, if one is above zero or if the frozen copy of an unread graph
holds such facts. Moved graphs nobody read are listed in
`RetractEpisodeOutcome::moved_graphs`.

A repeat with no remaining removable claims is a no-op
(`tx_id == NOOP_TX`, `retracted == 0`). Unknown episodes are likewise no-ops.

## Identity Is Not Collateral: Ghost Nodes (aegis-arup)

Shared-IRI safety above is about *whose facts* survive. It says nothing about
*what kind* of fact — and that gap had teeth.

Episode scope is **not attribute-aware**: `rdfs:label` and `rdf:type` are
ordinary facts. So if episode A declared a node's identity and episode B later
added an inbound edge to it, retracting A closed the label and the type while B's
edge stayed live. The result is a **GHOST**: a node that

- still exists, is still reachable by IRI, still answers `?s <pred> ?o`, still
  counts in `/stats` — and
- is invisible to a `rdfs:label` regex scan and to `SELECT ?s WHERE { ?s a T }`,
  which is exactly the discovery path the read path and the agent-facing skills
  tell every caller to use.

Present and unfindable at the same time: every count right, every list wrong.
Measured on the live graph by maldoon 2026-07-15 — his own node came out of a
retraction holding `rdfs:comment`, `prov:wasGeneratedBy` and `applies_to`, with
no name and no type. It also made his verification query lie to him: a
label-joined check reported "0 edges" when the edges were fine, and nearly had
him report destroyed data that was never destroyed.

The deeper problem was the silence. `{"retracted": N}` was returned identically
whether you re-posted the identity afterwards or walked away — **the API could
not tell a cleanup from a mutilation**, and neither could the caller. "Remember
to re-post" is prose, not a control.

### The contract

`on_orphan` decides what happens when a retraction would strip the identity of a
node that OTHER writes still reference:

| `on_orphan` | Behaviour |
|---|---|
| `preserve` (**default**) | The node's `rdfs:label` / `rdf:type` stay **active**. A node that survives the retraction keeps its name and type. |
| `refuse` | The whole retraction is rejected (HTTP 400, nothing written), naming the nodes at risk. |
| `allow` | Legacy strict scope — identity goes too, ghosts are created. Still **reported**. |

Two boundary conditions keep `preserve` from over-reaching:

- A node **nothing else references** is not at risk — it leaves the graph whole,
  identity included. Preserving its label would leave a stub, which is its own
  debris.
- If **another episode independently asserts** a label or type, ours is not the
  node's only identity, so retracting ours orphans nothing and it goes.

Idempotency is unchanged: a second retraction re-selects the preserved identity
facts and preserves them again — `tx_id == NOOP_TX`, `retracted == 0`.

Every successful response, whatever the policy, reports `identity_orphans` and
`identity_orphan_entities`. Silence was the bug; the count is the control. A
refusal is an error response instead (HTTP 400 for `refuse`), naming the nodes
at risk, and writes nothing.

### Shape refusals

A retraction can also be refused by SHACL, independently of `on_orphan`. If a
node that is still typed after the retraction (another writer asserts its type,
or `preserve` kept it) would miss a value a reject shape requires (`sh:minCount`,
`sh:hasValue`), the whole retraction is refused with the violations listed and
nothing written (`enforce_retraction_shapes` in `src/store/retraction_gate.rs`, tested in
`src/store/retraction_gate_tests.rs`). A node the episode removes entirely is not
judged. Emit-only shapes queue `shacl.violation` events instead of refusing, and
`shacl.validate_on_write = false` turns the check off for the store.

### The blunt tool was the only tool

Part of why this bit is that episode granularity was the finest handle
available. Removing two stray edges meant retracting the whole episode — 33
statements for a 2-statement target, a 16x blast radius — and the re-post that
follows is where identity gets lost. `quipu_retract` / `POST /retract` now takes
an optional `value` alongside `predicate`, so entity + predicate + value closes
exactly one `(e, a, v)` statement. Reach for that first; retract the episode only
when you really do mean the episode.

### Detecting existing ghosts

When this section was written, `FILTER NOT EXISTS` silently returned zero rows
on this engine, so the obvious detector passed its own founding
specimen. That is no longer the case: the SPARQL tests in `src/sparql/tests.rs`
(`filter_not_exists_basic`, `filter_not_exists_with_property_path` and
`filter_not_exists_compatible_mapping_binds_outer_var`) cover `FILTER NOT EXISTS`,
including a property path and compatible-mapping correctness.

A ghost can lack a label, a type, or both, so check both identity predicates:

```sparql
SELECT DISTINCT ?s WHERE {
  ?s ?p ?o .
  FILTER(strstarts(str(?s), "http://aegis.gastown.local/ontology/"))
  FILTER(NOT EXISTS { ?s <http://www.w3.org/2000/01/rdf-schema#label> ?l }
         || NOT EXISTS { ?s a ?t })
}
```

Keep both `NOT EXISTS` tests in the outer filter, where `?s` is bound. Inside a
separate `{ ... }` group (for example one branch of a `UNION`), `?s` is unbound
when the filter runs, so the test matches any subject and the query returns no
rows. On a temporary store holding one complete node, one unlabelled node and
one untyped node, this query returned the two incomplete nodes.

The earlier `OPTIONAL { ?s rdfs:label ?l } FILTER(!bound(?l))` form finds only
unlabelled subjects; it does not find a node that kept its label but lost its
type. Exclude `stmt_*` reification nodes and the `aegis` root — those are
unlabelled by design.

## Surface

- Store: `Store::retract_episode(name, timestamp, actor) -> (tx_id, Vec<Fact>)`
  (applies the default `preserve` policy), and
  `Store::retract_episode_with_policy(name, timestamp, actor, policy) ->
  RetractEpisodeOutcome` for an explicit policy plus the identity report.
- Tool: `quipu_retract_episode` (`tool_retract_episode`).
- HTTP: `POST /episode/retract` — body `{ "episode": "<name>" }` (aliases
  `episode_id`, `name`; optional `timestamp`, `actor`, `on_orphan`, with
  `orphan_policy` accepted as an alias for `on_orphan`).
- Finer: `POST /retract` / `quipu_retract` with `entity`, `predicate` and
  optional `value` closes statements in ROOT only. Its `allow_orphan` flag
  defaults to `false`; it is separate from the episode route's `on_orphan`.

## Authorization (hq-azs / hq-otm)

Retraction removes facts from current views. Quipu classifies
`POST /episode/retract` as a write in `http_auth::WRITE_ENDPOINTS`, so
read-only mode blocks it. When writes are enabled, the HTTP rules depend
on the credential:

- **Unscoped writers** can retract with the same bearer token they use to
  assert episodes. Under the LAN-trusted default, no token is required.
- **[Scoped writers](../book/src/reference/scoped-writers.md)** receive
  HTTP 403 on `POST /episode/retract`. A matching `episode` grant permits
  `POST /episode` only. The scoped writer middleware rejects retraction
  because `WriteOperation::for_route` has no entry for it.

**Proposed requirement:** Require a separate, higher-trust permission for
retraction so an unscoped ingestion token alone cannot authorize it. Quipu
does not currently implement a retraction-specific permission.

## First Use: Prune the Goldblum Deploy-Verification Episodes

The first production use of this endpoint is to clean up the bounded,
provenance-marked test episodes left on the live ontology by the aegis-7ui
deploy verification:

- `goldblum-deploy-verify-032`
- `goldblum-confidence-verify-032`
- `goldblum-final-verify-032`
- (plus any dearing co-verify / ian tx341 test episodes, if present)

> **Ownership:** this cleanup runs against the live Quipu store on **kotare**
> (`/var/lib/quipu/quipu.db`). It is a **separate goldblum deploy step** — it
> requires the new `quipu-server` binary to be deployed there first. The
> implementing polecat does **not** touch the live store.

### Runbook (run by goldblum after the binary is deployed to kotare)

This example covers ROOT only. Confirm from the original writes that all
three episodes targeted ROOT before running it. Retraction affects every
owning graph. For named graphs, repeat the statement and identity checks
with the owning IRI in the `/query` request’s `graph` field. A negative
ROOT result says nothing about a named graph.

> **Corrected 2026-12-19.** The original step 1 joined two disconnected
> patterns (a cross product that returned unrelated rows), step 3 asked whether
> `running_version_on` had *any* value (true for the real fact too), and step 5
> checked only `rdfs:label` although it claimed to check type. The commands below
> bind the exact episode and statements, fail on an HTTP error status, and check
> both identity predicates. The incident counts and installed defaults of the
> original run are not re-verified here.

Save steps 1–2 as a Bash script and run it in a fresh directory. Only after
verifying the original graph assignments, pass `--confirmed-root-only`.
A live ROOT activity and a matching source tag do not rule out additional
owners. Stop if the original assignments are unknown. The checks cover the
legacy transaction log and assume no concurrent writes to these episodes.

```bash
# 1. Require evidence for every target before retracting any of them.
set -euo pipefail
[[ ${1:-} == --confirmed-root-only ]] || exit 1
episodes=(goldblum-deploy-verify-032 goldblum-confidence-verify-032 goldblum-final-verify-032)
transactions=$(curl -fsS http://quipu.example/transactions)
for ep in "${episodes[@]}"; do
  test ! -e "retract-$ep.json" || exit 1
  jq -es --arg source "episode:$ep" '
    length == 1 and (.[0].transactions | type == "array" and any(.source == $source))
  ' <<<"$transactions" >/dev/null || exit 1
  curl -fsS http://quipu.example/query -H 'Content-Type: application/sparql-query' \
    -H 'Accept: application/sparql-results+json' \
    --data "ASK { <http://aegis.gastown.local/ontology/episode_$ep> a <http://www.w3.org/ns/prov#Activity> }" \
    | jq -es 'length == 1 and .[0].boolean == true' >/dev/null || exit 1
done

# 2. Save each response, including the exact statements removed.
for ep in "${episodes[@]}"; do
  curl -sf http://quipu.example/episode/retract -X POST -H 'Content-Type: application/json' \
    -d "{\"episode\":\"$ep\",\"actor\":\"goldblum\"}" > "retract-$ep.json" || exit 1
  jq '{tx_id, graphs, retracted, identity_orphans, identity_preserved}' "retract-$ep.json"
  # Steps 3–5 require a nonempty ROOT retraction. For a no-op, use the
  # saved response from the original run instead.
  jq -e '.retracted > 0 and ([.graphs[].graph] == ["urn:quipu:graph:root"])' \
    "retract-$ep.json" >/dev/null || exit 1
done
```

If a write fails, inspect the saved responses before proceeding. The three
writes are independent. Run the remaining checks separately for each response,
substituting its actual statements.

```bash
# 3. Verify each EXACT retracted statement is gone from CURRENT queries
#    (expect ASK false), binding the value reported in step 2, e.g. for the
#    deploy-test edge with the value <V> the response listed:
curl -sf http://quipu.example/query -X POST -H 'Content-Type: application/json' \
  -d '{"query":"ASK { <http://aegis.gastown.local/ontology/quipu-server> <http://aegis.gastown.local/ontology/running_version_on> <V> }"}'
#    A statement that another source also claims stays current; that is correct,
#    not a failed retraction. Confirm with the retraction transaction in history:
curl -sf http://quipu.example/entity_history -X POST -H 'Content-Type: application/json' \
  -d '{"iri":"http://aegis.gastown.local/ontology/quipu-server"}'

# 4. Confirm real entities survive (expect the real facts intact).
curl -sf http://quipu.example/query -X POST -H 'Content-Type: application/json' \
  -d '{"query":"SELECT ?p ?o WHERE { <http://aegis.gastown.local/ontology/quipu-server> ?p ?o }"}'

# 5. IDENTITY POST-CHECK (aegis-arup). "Facts gone, shared entities intact" reads
#    GREEN over a ghost — step 4 cannot catch this, because a ghost still answers
#    ?p ?o. Check each retraction's own report, and then that the survivors are
#    still FINDABLE by name and by type:
#      - every response above must show "identity_orphans": 0, or (under the
#        default preserve policy) a matching "identity_preserved" count;
#      - and both identity predicates must still be present (expect true):
curl -sf http://quipu.example/query -X POST -H 'Content-Type: application/json' \
  -d '{"query":"ASK { <http://aegis.gastown.local/ontology/quipu-server> <http://www.w3.org/2000/01/rdf-schema#label> ?l ; a ?t }"}'
```

To inspect a fact before retraction, call `/unravel` with a `tx` at which
the assertion was live, before the ROOT transaction in `graphs`. Use
`/entity_history` to trace the change. `/cord` shows only current facts.
