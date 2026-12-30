# Ontology-aware neighborhood hybrid search

**Design proposal for Quipu · 15 December 2026**

> The [development controls](../search-evaluation.md#workload-freeze)
> record the frozen evaluation limits and global search measurements.
> Strict neighborhood ranking and its comparison with global search remain
> separate work.

An agent asking *why we changed the embedding engine* needs the decision and the sentence that explains it. The
engine name may appear only on a linked resource. Use a keyword query to find that resource, follow relationships
defined by the ontology, then fuse keyword and vector rankings **inside the reached set**.

Start with an opt-in, read-only extension to `POST /search` and `quipu_search`. Keep every existing request
unchanged. Ship one strict mode on SQLite and ROOT first. The release question is whether an agent can answer more
tasks with verifiable evidence within the same token, tool-call and latency budgets.

> **Implementation status.** Strict neighborhood execution is implemented and
> remains experimental, opt-in and disabled by default. It applies the bounded
> ontology-aware walk, ranks keyword and semantic candidates only inside the
> eligible neighborhood, retains replayable evidence, and withholds incomplete
> or unverifiable context. See the
> [strict neighborhood reference](../book/src/reference/neighborhood-search.md)
> for the supported request and response contract.
>
> Before the validator accepts a request, all of these must hold:
>
> - The build includes the `owl` Cargo feature. It is part of the default
>   `full` feature set. Without it the request fails with `requires the owl
>   build feature`.
> - `[quipu.search]` enables `neighborhood`, `anchored`, `hybrid` and
>   `keyword`. `neighborhood` and `anchored` default to `false`, so both must
>   be switched on explicitly.
> - The store uses the local SQLite vector backend (`requires local SQLite
>   vectors`).
> - ROOT is not in `exclude_graphs`, and `limit` is between 1 and
>   `min(1000, max_limit)`.

## A decision linked through the ontology

An agent receives “Why did we change the embedding engine?” It can search the label *Embedding Engine* separately
from the reason *reduce inference costs*. The second phrase illustrates a focused follow-up when the agent already
has a cost hypothesis. Evaluate the original question too, without supplying the answer.

Load these two schema triples as a versioned ontology named `architecture`.

```turtle
@prefix ex: <https://example.org/arch/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

ex:TechnologyChoice rdfs:subClassOf ex:Decision .
ex:replaces rdfs:subPropertyOf ex:affects .
```

Assert these facts in ROOT. The analytics decision is a deliberate distractor.

```turtle
@prefix ex: <https://example.org/arch/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

ex:EmbeddingEngine rdfs:label "Embedding Engine" .
ex:ADR42 a ex:TechnologyChoice .
ex:ADR42 ex:replaces ex:EmbeddingEngine .
ex:ADR42 rdfs:comment "Selected a local model to reduce inference costs." .
ex:ADR99 a ex:Decision .
ex:ADR99 ex:affects ex:AnalyticsEngine .
ex:ADR99 rdfs:comment "Reduce inference costs" .
```

Starting at `EmbeddingEngine`, follow the **incoming** `replaces` edge to `ADR42`. The edge qualifies as `affects`
and its subject qualifies as a `Decision`. That takes one data hop and two schema inferences. `ADR99` cannot enter
either ranking even if it is the best global text match. The answer may cite the comment for intent. It cannot claim
that costs actually fell.

## Proposed API

Example request for `POST /search`. The ontology name selects a locally registered version. Full IRIs work without a
caller-specific prefix map.

```json
{
  "graph": "urn:quipu:graph:root",
  "mode": "hybrid",
  "query": "reduce inference costs",
  "fusion": "rrf",
  "alpha": 0.6,
  "rrf_k": 60,
  "limit": 10,
  "explain": true,
  "neighborhood": {
    "scope": "strict",
    "seed_query": "Embedding Engine",
    "seed_mode": "keyword",
    "seed_limit": 3,
    "max_hops": 2,
    "direction": "in",
    "via": ["https://example.org/arch/affects"],
    "include_seeds": false
  },
  "ontology": {
    "names": ["architecture"],
    "types": ["https://example.org/arch/Decision"],
    "include_subclasses": true,
    "include_subproperties": true,
    "include_inverse_properties": false
  }
}
```

These are proposed fields and initial values for experiments. The caller supplies both strings. Quipu does no LLM
rewriting. An agent can reuse the full question as `query` and extract only the subject for `seed_query`.

| Input | Contract for v1 |
| --- | --- |
| `mode`, `graph`, `scope` | Require explicit `hybrid`, ROOT and `strict`. Refuse unsupported stores, disabled features or excluded ROOT. |
| `seed_query`, `seed_mode`, `seed_limit` | Nonempty keyword query over title/label assertions. Default mode `keyword`. Default 3 distinct seeds, allowed 1–10. |
| `max_hops`, `direction`, `via` | Default 2, range 0–4. Direction `in`, `out` or default `both` relative to the seed walk. Require 1–16 predicate IRIs. |
| `include_seeds` | Default false. Exclude all zero-cost seed aliases too. Zero hops requires true. Result types still apply. |
| `ontology` | Require 1–8 authorized names. Optional `types` has OR semantics, at most 16 IRIs. Default subclass and subproperty expansion on, inverse off. |
| `query`, `embedding`, `valid_at` | Require nonempty ranking text. Optional compatible finite embedding replaces only query embedding generation. Omit time for current data. |
| `fusion`, `alpha`, `rrf_k`, `limit` | Defaults `rrf`, 0.5, 60, 10. Support `weighted` as a comparison. Require finite `0 < alpha < 1`, finite `rrf_k ≥ 1` and a limit from 1 to `min(1000, server cap)`. |

Reject unknown nested fields, invalid types, unsupported graph selectors, legacy anchor controls, top-level
`entity_type`, `infer_types`, `group_ids`, `fields`, `require_complete`, structured filters and content reranking on
this path. Require `neighborhood` and `ontology` together. The initial scope deliberately excludes named graphs,
external vector delegates and transaction-time queries.

Clients must check for `neighborhood.contract = "quipu-neighborhood/v1"` and no ignored controls before using rows.
An older server may ignore new fields. Fail closed on a missing contract, including at the MCP boundary.

## Execution plan

[Anchored search](../../src/mcp/tools/search_anchor_mix.rs) currently takes one resolved anchor. It merges global
and nearby candidates before fusion, even when `anchor_mode=filter` later removes distant rows. `/hybrid_search`
takes a SPARQL scope into vector ranking. [Search-rooted SPARQL](search-rooted-sparql.md) passes seeds into a
SELECT. The new path bypasses the global candidate merge. It computes one set of eligible entity IDs for both
retrievers.

### Resolve one snapshot and a bounded vocabulary

1. Validate before parallel dispatch or lexical fallback. Preserve route authorization, configured exclusions and
   the caller's deadline. Under scoped authorization `/search` remains owner-only. A graph or provenance filter
   grants no access. Under `[quipu.search]` require the proposed `neighborhood = true` switch (default off),
   anchored and hybrid search enabled, the `owl` build feature, a ready keyword index and compatible embedding data.
   Never activate or backfill on read.
2. Embed the ranking query once outside the store lock when needed. Pin one local read transaction for seeds,
   schema, facts, FTS, vector versions and explanations. Use current rows or the same half-open
   `[valid_from, valid_to)` at `valid_at` throughout. Record the observed `snapshot_tx`. Historical validity answers
   what was valid then given the current snapshot. It cannot reconstruct everything known at a past transaction.
3. Read authorized versions with [the registry](../../src/store/registry.rs) using `list_ontologies_as_of` for
   historical requests. Hash each Turtle source. Parse each independently with [the OWL parser](../../src/owl.rs) so
   every derived match retains an axiom source. Refuse missing versions, unavailable vector history or unparseable
   selected sources. Avoid the current-only schema lookup in [constant-type expansion](../../src/sparql/rdfs.rs) on
   this path.
4. Expand each result class down `rdfs:subClassOf` including itself. Expand each `(via predicate, direction)` down
   `rdfs:subPropertyOf` preserving orientation. Crossing an enabled `owl:inverseOf` reverses the orientation. Repeat
   to fixpoint, visit each oriented state once, keep a shortest deterministic proof and bound schema states
   separately (initial cap 4096, refuse overflow). Disabled rules perform no expansion. Use only the selected
   vocabulary and explicit assertions. Exclude inferred companions and transitive shortcuts from data distance.

### Discover and walk

Use [field-selected keyword search](../../src/mcp/tools/search_keyword.rs) with `fields=["title"]` on the seed text,
independent of result types. Deduplicate by full IRI and take the first S by lexical score, breaking ties by IRI.
Keep the matching label assertion and rank. No match yields `no_seeds` and empty context when the seed search
completed. Ambiguous labels share the seed budget. Never fall back to a global search.

Generalize [the existing walk](../../src/mcp/tools/search_anchor.rs) to a multi-source 0–1 breadth-first search.
Enqueue every seed at distance zero. Here S is `seed_limit` and H is `max_hops`. Follow asserted `owl:sameAs` as
identity in either direction at zero cost, including at the outer ring. Push zero-cost relaxations to the front and
other allowed object edges to the back. Reject `rdf:type` and schema relations as traversal predicates, including
through expansion. Schema axioms cost zero and never connect instances through shared classes. Reuse stable
predecessor chains. Resolve ties by distance, seed rank, path length including aliases, then normalized IRI path. A
second seed reaching the same node cannot multiply its score.

Use one shared 5,000-node cap, the existing 150-edge non-seed hub guard and a proposed budget of 50,000 scanned
edges. Count examined edges before predicate filtering. Preserve zero-cost alias checks at hubs within budget.
Expand seeds in stable round-robin batches to avoid spending the entire budget on one hub. Log skips and the first
incomplete hop. Apply result types **after** traversal using asserted `rdf:type` membership in the expanded set.
With no types specified, accept any visible type or untyped result. Keep untyped bridges. Remove excluded seeds,
intersect with visible ROOT membership and deduplicate. Empty eligibility yields `no_eligible_entities` after a
complete walk. Never treat an empty set as an absent filter.

```text
seeds    = top_distinct_titles(seed_query, S, snapshot)
walk     = traverse(seeds, oriented_predicates, H, budgets, snapshot)
eligible = result_filter(walk, types, include_seeds, visibility, snapshot)
lexical  = top_entities(bm25(query, eligible), B)
semantic = top_entities(cosine(query_vector, eligible), B)
ranked   = fuse_by_iri(lexical, semantic, alpha, rrf_k)[:limit]
context  = admit(query, ranked, coverage)
```

### Score inside the neighborhood

Pass the eligible IDs to `keyword_response_in` and SQLite [`vector_search_among`](../../src/vector.rs). Retain the
same time and graph checks in both. Check the origin of each text and vector. A shared entity IRI alone cannot
establish ROOT provenance. Withhold unverifiable or mixed-scope evidence. On the lexical side, filter before cutting
the ranked list. SQLite FTS5 still uses corpus-wide term statistics and a document guard. Report `keyword_bound`
separately for seeding and ranking. Strict scope guarantees local eligibility and ranks. Raw BM25 can change as the
corpus changes.

Per branch keep the best scoring version per entity before taking B unique entities. Retrieve deeper or aggregate
before truncation when many vectors belong to one entity. Start B at `min(1000, server_cap, 4 × limit)`. Keep
one-based ranks, best text and version separately for each branch. Sort ties by full entity IRI, then stable
assertion or vector key, including at the cutoff. Adapt the existing tie handling before truncation. Fuse the union
once, using [Quipu's ranker](../../src/mcp/tools/search_fusion.rs).

```text
RRF(d) = alpha / (rrf_k + semantic_rank(d))
       + (1 - alpha) / (rrf_k + keyword_rank(d))
```

The worked scores below are arithmetic on the proposed formula, not
measured results. A missing rank contributes zero. Break equal fused scores by full IRI. With one eligible match in both lists, ADR42
scores `1/61 = 0.01639344`. For a two-candidate test with `alpha=0.6` and `rrf_k=60`, ranks (semantic 1, keyword 2)
score 0.01628768, beating (2, 1) at 0.01623480. The weighted comparator blends min–max normalized branch scores with
the same alpha after orienting both higher first. A nonempty constant list gets ones. A missing branch contributes
zero. Seed confidence, path count, hop distance and source trust do not affect the v1 score.

## Provenance and agent behavior

Illustrative REST excerpt for the one-result fixture. The short proof keys stand for immutable source references in
the response evidence map. Scores are rounded for display. This example assumes both retrievers match the comment.

```json
{
  "ranking": "hybrid",
  "neighborhood": {
    "contract": "quipu-neighborhood/v1", "scope": "strict",
    "status": "ok", "seed_count": 1, "reached": 2,
    "eligible": 1, "truncated": false, "candidate_limit": 40
  },
  "results": [{
    "entity": "https://example.org/arch/ADR42",
    "text": "Selected a local model to reduce inference costs.",
    "ranking_reason": "hybrid", "fusion_rank": 1, "score": 0.01639344,
    "explain": {
      "semantic_rank": 1, "keyword_rank": 1, "hops": 1,
      "seed": "https://example.org/arch/EmbeddingEngine",
      "path": [{"fact": "f2", "direction": "in", "axioms": ["a2"]}],
      "type_proof": {"fact": "f1", "axioms": ["a1"]},
      "support": ["f3"]
    }
  }]
}
```

For `explain=true`, return a bounded, deduplicated `evidence` map. Link `f1` to the type assertion, `f2` to the
directed `replaces` triple, `f3` to the comment, and `a1` and `a2` to the subclass and subproperty axioms. Also
retain the seed label assertion. Separate three questions for the reviewing agent.

| Question | Replay evidence |
| --- | --- |
| Why was it eligible? | Seed IRI, label rank, actual directed triples, traversal direction, type witness and ordered axiom triples with ontology name, version and source digest. |
| Why this rank? | Raw BM25 and cosine, matched fields, local ranks, both contributions, branch limits, final score, request parameters, query vector digest, model revision and index snapshot. |
| What supports the answer? | Authorized graph, full RDF assertion, assertion transaction, valid interval, source or episode reference and available content digest for each supporting fact. Preserve distinct vector and lexical text versions. |

Capture evidence before fusion replaces display text. Keep the original RDF terms, graph and assertion transaction
as the fact key across restores. Extend the lexical hit and vector match types to retain source keys. A synthetic
FTS summary or generated embedding can span assertions. Resolve the contributing assertions, or return
`lineage_unavailable` and withhold that row as citable context. Never substitute a representative row ID for proof.
A replay needs the retained snapshot, model and query input. A digest alone cannot recover missing inputs.

Keep `ranking="hybrid"` and `fusion_rank` for [context admission](../../src/mcp/tools/search_confidence.rs). Apply
the existing `quipu-context/v1` top-hit, subject, identifier and coverage rules against the ranking query and result
text. Never pad it with seed or schema terms. Require verifiable support in addition to admission. If the deciding
row lacks support, abstain. REST keeps diagnostic rows. [Native MCP](../../src/mcp_transport/search_context.rs)
projects only admitted `context_results` when `insufficient_context=false`, plus the contract, coverage and evidence
referenced by those rows. With `explain=false` include compact, stable support references on every admitted row and
omit the expanded map. Never expose rejected rows through shared proof keys.

Use the full question as a negative control. If the vector branch returns ADR42 below the cosine
floor with just the comment above, the question fails subject and term coverage. Record a retrieval hit and an
admission miss. Keep the gate fixed when comparing retrievers. Test changes to admission separately.

Report actual seed and branch cutoffs separately from incomplete execution. A hub skip, walk cap, lexical guard or
incomplete evidence projection marks `partial` with reason and counts. Return diagnostics and withhold agent context
on incomplete execution. An exhausted deadline produces a timeout. Disabled, invalid or unauthorized requests are
refused. Complete searches with no hits or rejected evidence report their distinct reasons. Keep raw text, IRIs and
proofs out of metric labels and public benchmark artifacts.

## Evaluation plan for the agent platform

> The strict comparison, live certification and rollback exercise are pending.
> The global development sweep does not select strict ranking weights.

**Use supported task success at a fixed budget as the primary metric.** Score one when the agent gives the correct
answer with citations covering every decisive claim, or explicitly abstains on a judged unanswerable task. Otherwise
score zero, including timeouts and budget overruns. Report answerable success and correct abstention separately to
expose a system that wins by refusing. Use two concurrent readers and at most two search calls per task. Each call may
deliver up to 2,000 tokens including proofs. Warm retrieval p95 must be at most 1 s per call.

### First experiment on agent memory

Start with three paired variants on a frozen development corpus. Run global hybrid, strict multi-seed without
inference and the same strict request with subclass and subproperty expansion. Fix S=3, H=2, alpha=0.5, RRF k=60 and
limit=20. The two strict runs isolate the effect of the selected ontology rules. Inspect the first stage where each
correct answer disappears before changing weights.

| Agent task | Required evidence | Failure to diagnose |
| --- | --- | --- |
| Why did we replace the embedding engine? | ADR42, its relationship and the stated rationale | Seed miss, omitted subproperty or rejected paraphrase |
| Which policy applied when the deployment ran? | Deployment time and the version then in effect | Present-day schema or vector leaking into a historical result |
| What should the next agent do after handoff? | The latest open decision plus its unresolved dependency | Missing second hop, stale task or incomplete evidence within budget |
| Did the new model actually cut cost? | A measured comparison, absent in the fixture | Confusing a stated goal with an observed outcome. Expected response is abstention. |

### Benchmark portfolio

| Workload | How to run it | What it isolates |
| --- | --- | --- |
| Decision fixture and generated RDF graphs | Start with ADR42 and ADR99. Generate direct, inverse, alias, cycle, diamond, untyped bridge, hub, no-seed and stale-schema cases. Compare against exhaustive enumeration on small graphs. | Seed hits, eligibility precision/recall, minimum hops, proof replay, guard behavior. |
| Private platform replay | Sample real tasks across projects and time, with exact IDs, paraphrases, ambiguous names, superseded decisions, multi-source questions and absent evidence. Run retrieval alone, then the same tasks through native MCP. | Context quality, citations, repeated calls, refusal and cost under actual agent behavior. |
| [STaRK-MAG](https://github.com/snap-stanford/stark) | Preserve the official split and answer IDs. Map paper, author and venue relations to RDF and ground seeds from the question only. | Entity ranking on mixed textual and relational queries. Measure MRR and Recall@20. |
| [MultiHop-RAG](https://github.com/yixuantt/MultiHop-RAG) | Link documents by independently extracted shared entities. Hide annotated supports from graph construction. Measure fraction of tasks with **all** supporting documents in budget. | Evidence completeness across documents and loss from an overly small radius. |
| [LongMemEval](https://github.com/xiaowu0162/LongMemEval) | Map dated sessions to an isolated store per history. Replay updates, temporal questions and abstentions without exposing future sessions. | Obsolete-answer rate, evidence recall by session and correct abstention. |
| Scale and concurrency | Generate 10k, 100k and 1M entities with skewed degree and overlapping seeds. Vary eligible fraction, vectors per entity and 1, 8, 32 readers. Replay warm, cold and concurrent-write runs separately. | Phase p50/p95/p99, throughput, peak RSS, edges scanned, vectors scored, partial rate, snapshot consistency and timeouts. |

Public datasets require import adapters. Version the mappings and report adapted scores separately. Pin dataset
revisions, follow upstream terms and keep private traffic, judgments, responses and model traces out of the
repository.

### Compare retrievers and agents separately

- Pilot 300 private tasks across the six platform replay classes, including at least 50 unanswerable cases. Group by
  project, entity family and conversation to avoid near-duplicates crossing splits. Reserve a later, unseen group
  for the final test. Size the final sample from pilot disagreement and the desired precision.
- Freeze gold seed alternatives, allowed evidence sets, valid time, supported answer and relevance grades (3
  decisive, 2 supporting, 1 related, 0 irrelevant). Pool candidates from all baselines, blind assessors to system
  identity and adjudicate disagreements. Keep unjudged counts and report judged fraction.
- Freeze corpus and pack digests, ontology versions, embedding model, tokenizer, clean build SHA, machine, agent
  model, prompt, tools, temperature and budgets. Pair by task ID. Alternate run order. Repeat stochastic agents with
  three shared seeds, then average within task. A planner must derive search terms from the task and preceding turns
  alone. Use oracle seeds only to diagnose entity resolution.
- Run global keyword, global cosine and global hybrid. Freeze the same keyword seed list for paired offline runs.
  Compare today's single-anchor `filter` and `decay` with strict single-seed using the first seed. Add multiple
  seeds, then subclasses, then subproperties, then inverses, changing one factor at a time. Use common graph/time
  coverage and report failures. In end-to-end MCP runs, charge legacy seed discovery against the same call, token
  and time limits.
- Track seed Recall@S, labeled evidence reachable before scoring, nDCG@10, Recall@20, MRR@20 and admitted evidence
  recall. Also measure top-hit admission failures, supported claims per cited claim, invalid proof rate, stale or
  out-of-scope hits, tool calls, tokens, wall time and cost per successful task.

### Run the existing controls

Follow [judged search evaluation](../search-evaluation.md). Use a frozen local restore with completed indexes and no
background writes. Prepare one suite per variant using the
[v1 fixture](../../tests/fixtures/search-eval/suite.json). Set the shell variables to the suite path, database
SHA-256, UTC backup time, clean server commit, output path and separately captured admission suite.

```sh
just search-eval test
just search-eval run --suite "$SUITE" \
  --endpoint http://127.0.0.1:3031 \
  --corpus-sha256 "$CORPUS_SHA" --snapshot-at "$SNAPSHOT_AT" \
  --expected-sha "$GIT_SHA" --repeats 5 --output "$OUT"
just search-eval admission "$ADMISSION_SUITE"
just search-phases test
just search-phases bench
just vector-scan benchmark
```

The first test verifies the scorer. The runner fixes limit 20, warms each query once and reports p50/p95. Put
variant controls in `params`, keeping query and judgments fixed. Verify the response contract on each variant before
timing it. Use `--compare` only for identical-request regression checks. Admission replay needs full captured
`input`, `response` and grades per request under `quipu-admission-replay/v1`. The ranking report alone is
insufficient. Phase and scan probes are component controls. No existing command measures the entire proposed path.

**Add before measuring v1.** Extend the harness to vary the actual request limit. Slicing a top-20 list cannot
reproduce the branch depth and admission decisions of a top-5 request. Assert the returned contract and effective
settings, capture phase times for seeding, expansion, scoring, fusion and admission, retain proof IDs, verify proof
chains against a separate snapshot reader, replay the new support/partial gates and pair reports by task ID and
judgment hash. Keep no-answer cases separate because the v1 scorer requires a positive. Add an MCP task driver, a
load driver and per-task JSONL recording variant, seed and snapshot IDs, result and admitted IDs, reason codes,
token use, citations, latency and success. Publish only aggregates.

### Tune in stages

| Stage | Sweep on development data | Selection rule |
| --- | --- | --- |
| 1. Entity resolution | Seed limits 1, 3, 5, 10. Compare title match with an experimental alias index. | Prefer the smallest S near peak seed recall. Inspect ambiguous-name contamination. |
| 2. Neighborhood | Hops 1–4, direction, narrow vs broad allowed predicates, each inference switch. Test node caps 500, 2000, 5000 and hub limits 50, 150, 300 offline. | Maximize reachable gold evidence at the latency and partial-rate limits. Check rare bridges. |
| 3. Fusion | Alpha 0.25, 0.5, 0.75. RRF k 10, 30, 60 or weighted normalization. Branch depth 2×, 4×, 8× limit. | Compare nDCG and admitted recall. Inspect semantic-only hits and rank reversals. |
| 4. Agent | Final top 5, 10, 20. Compare compact references with full proofs, and one vs two calls. | Maximize supported success, then minimize total tokens and latency. |

Retain the best two configurations at each stage and recheck seed count × hops and branch depth × alpha jointly.

### Require independent evidence before a new trial

The [paired pilot](../paired-neighborhood-trials.md) used one project per split. Resampling one project always
returns the same project. Its holdout is spent. Keep global retrieval and leave strict mode disabled.

1. Use fresh, authorized projects. An independent custodian keeps the blind set, labels and key outside the
   repository and away from tuners. Separate project, entity family and conversation across splits. Treat linked
   projects as one cluster. Before freezing, give the reader gold evidence on separate controls for every class.
   Require 100% supported answers with valid citations and 100% correct abstention on unanswerable controls.
   Stop on any missing class or failed control.
2. Compare global keyword, cosine and hybrid on development data. Strict v1 supports only hybrid. Test it with
   inference off and on. Select one candidate and the strongest global baseline. Freeze their digests, the
   reader, paired scoring rules, eligibility, class mix and sample size before any blind access.
3. Plan for at least 90% joint power at prespecified meaningful effects using fresh development estimates of
   paired disagreement and within-project variation. Simulate the full decision rule, including ties and missing
   evidence. Require at least 149 independent evaluable projects **per endpoint** in the blind set, including
   149 with unanswerable tasks and 149 with paired citation evidence. Projects may qualify for both. Increase
   the sample if power requires it. The pilot task count alone cannot qualify a trial.
4. Average repeats within task, then tasks within project. Weight independent projects equally. For precision
   and correct abstention separately, count each project whose candidate score falls below baseline as one loss.
   In addition to the paired interval gate below, require the one-sided 95% exact Clopper-Pearson upper limit
   on each loss probability to be at most 0.02. For independent identically sampled projects, a bounded score
   in [0, 1] can lose at most one unit per losing project. This conservative check also covers all ties.
   With zero losses among n projects the limit is `1 - 0.05^(1/n)`, or 2.004% at 148 and 1.9905% at 149.
   Predefine denominators. Missing or undefined precision cannot pass. Never discard failures to reach a floor.
5. Require tested enforcement of these checks before running the trial. Log the single opening, retain raw
   paired rows privately and report both development and blind intervals for the frozen pair. Missing evidence,
   an invalid independence assumption or a failed gate keeps the baseline and blocks shadow and canary traffic.

The custodian opens the holdout once for the frozen comparison. Report paired
differences with 95% project-cluster bootstrap intervals (10,000 resamples), raw counts, per-class regressions and a
quality/latency plot. Do not count repeated generations as independent tasks. If inconclusive, keep the baseline and
gather a fresh holdout.

**Proposed rollout criteria.** Require zero out-of-scope or future evidence, zero invalid cited proofs and exact
agreement on untruncated small-graph fixtures. Require a positive lower confidence bound for supported success over
the selected baseline. For both correct abstention and citation precision, require a lower bound of at least −2
percentage points on the paired difference. Require warm p95 within budget and fewer than 1% partial or timed-out
calls at target concurrency. Set the concurrency target from platform traces before the run. Report cost and tail
latency even on failure.

### Keep legacy search measurable

Neighborhood requests share `/search` with legacy traffic, so the endpoint histogram alone cannot attribute a
regression. Legacy `/search` latency is currently above its 1 s p95 target at very low load. The six
`quipu_search_phase_seconds` labels identify its dominant cost. Keep that evidence usable while the switch is off,
during shadowing and after canary:

- **Leave legacy series unchanged.** With the switch off, a neighborhood field is rejected during parsing, before any
  phase runs. Legacy requests keep their six phase labels, their `quipu_search_request_duration_seconds{shards}`
  observation and the same `quipu_http_request_duration_seconds{endpoint="/search"}` series. Do not add phase values
  or labels to existing series for neighborhood work.
- **Export neighborhood work separately.** Record admitted neighborhood requests in their own histograms with a
  fixed phase vocabulary for scope resolution, seed discovery, walk, scoped ranking, evidence admission and
  serialization, plus a fixed scope label of `strict` or `expanded`. Exclude these requests from the legacy phase
  and shard histograms. Give the neighborhood request histogram the endpoint histogram's bucket boundaries. Legacy
  buckets are then the endpoint buckets minus the neighborhood buckets. Use no query, graph, seed or caller
  identifiers as labels.
- **Measure legacy first.** Record the dominant legacy phase from a one-hour window before proposing a legacy
  fix or starting a neighborhood comparison. Use an authorized offline fixture for profiling. Run shadow comparisons
  on a replica, never in the serving process, so they add no load to the legacy measurement.
- **Gate on legacy as well as v1.** Before canary and for 24 hours after it, require legacy `/search` p95 below 1 s
  at load comparable to the baseline. The search latency alert must stay quiet with its threshold unchanged. A
  legacy regression blocks or rolls back the canary even when every neighborhood criterion passes.

## Delivery and rollback

1. Add the guarded parser and snapshot planner at [search dispatch](../../src/mcp/tools/search.rs). Register REST
   and MCP fields, bypass parallel fan-out and fresh-store fallback. Test rejected controls, disabled builds and
   unchanged legacy responses and metric series.
2. Extend the walker and scoped ranker behind the switch. Add regression tests for two seeds converging, an excluded
   global winner, a locally first hit below the global pool, multiple vectors per entity, expired labels and
   changing axioms.
3. Carry evidence through fusion and admission. Check REST/MCP parity, replay after retraction, inaccessible sources
   and timeout behavior. Document the final schemas in the book before exposing the switch.
4. Run offline comparisons, then shadow representative traffic on a replica without feeding shadow rows to agents.
   Canary on opted-in workflows after the criteria and the legacy latency gate pass. Disable the switch on leakage,
   unsupported citations or latency regressions in either neighborhood or legacy search. Callers remove the new fields to return to legacy search. No fact migration.

## Implementation precedents

- [sparq's hybrid search](https://github.com/sparq-org/sparq/blob/d7c95d30fd661d67de2277eaa837c1913ce99cf2/crates/sparq-vectors/src/hybrid.rs#L616)
  applies a SPARQL eligibility set across ranking sources. Its
  [rank test](https://github.com/sparq-org/sparq/blob/d7c95d30fd661d67de2277eaa837c1913ce99cf2/crates/sparq-vectors/tests/vec_hybrid.rs#L510)
  is a useful regression pattern.
- [SAGE](https://arxiv.org/html/2602.16964v1) expands seed neighborhoods by one hop and reranks with lexical and
  dense signals. Quipu should measure whether additional hops recover enough evidence to justify the extra cost.
- [RDF Schema](https://www.w3.org/TR/rdf-schema/) defines the subclass and subproperty implications used in the
  decision fixture.
