# Automatic graph selection for default search scope

> **Status: Proposal, not implemented. No automatic selector ships.**
> Rechecked on current main: nothing in `src/` probes graphs or routes a
> query to them automatically, and no configuration key turns such a
> selector on. Search scope today is explicit. A request names its graphs
> with `graph` or `graphs`. When it names none, the configured
> `[quipu.search] default_graphs` or `default_graph_scope` (`root` or
> `all`) applies, then the store's persisted policy. `exclude_graphs`
> applies to every selection, and `search_scope` in the response reports
> the graphs searched. Use explicit scope; options A–C, the recommendation
> and the implementation slices below are design text awaiting a ruling.
> The cost figures in section 4 come from one synthetic local run and have
> not been reproduced on a production store.

Revision 2 of this proposal adds a measured cost bound for the probe,
replaces the ranked probe with a count-gated, unranked one, adds a
size-relative routing rule, and lists the questions a ruling has to settle
(section 7).

## 0. What exists

- `[quipu.search] default_graph_scope` = `root` | `all`, or `default_graphs`
  (the configurable half, PR 1431), which resolves to a `list` default.
  Setting both refuses. `exclude_graphs` applies to every selection.
  `src/search_graph_scope.rs` resolves the scope in `GraphScope::parse_any`.
  `parse` (semantic, hybrid, anchored) refuses a scope that holds a named
  graph unless `[quipu.search] named_graphs = true`. `parse_keyword` does
  not, because the lexical index already covers every graph.
- `GraphScope::coverage` returns `search_scope`: selection
  (`explicit`/`default`), the default and where it came from, the graphs
  searched, the configured exclusions, the unregistered `default_graphs`,
  `named_vectors_enabled`, `index_completeness: "not_certified"` and
  `remote_endpoints: "not_searched"`.
- `src/store/search_scope_policy.rs` persists the store's default when
  configuration is silent: `all` for a store created fresh, `legacy-root`
  for one that existed before the policy table.
- `src/lexical.rs`: the opt-in FTS5 index holds one document per current
  assertion (positive rowid = fact rowid) and, once activated, one current
  entity document per (entity, graph) (negative rowid). `graph_id` is an
  `UNINDEXED` column. FTS5 cannot filter on it, so a graph restriction is a
  join to `facts` on the rowid primary key followed by a filter on `f.g`.
- `src/lexical/rank_bound.rs`: `ORDER BY rank` makes FTS5 score every
  matching document before it returns the first row. The cost of a ranked
  query therefore follows the expression's document frequency, not its
  `LIMIT`. `keyword_rank_max_documents` (default 100 000) caps ranking, and
  `bounded_count` counts matches up to a ceiling plus one.
- Graph labels (`src/store/labels.rs`, `docs/design/graph-labels.md`) give a
  graph a declared `kind` (`knowledge`, `operational`, `identity`, `archive`,
  …) and policy tokens. Labels are written to the meta-graph, so a label
  write needs authority over `urn:quipu:graph:meta`, not over the labelled
  graph.
- Named-graph semantic search needs that graph's vectors
  (`/embed_backfill_graph`). Keyword search does not.

**Built today versus proposed here.** The only exclusion mechanism that
exists is the configured `[quipu.search] exclude_graphs` list. After the
scope is resolved, `GraphScope::parse_any` removes each listed IRI. It
applies to explicit selections as well as defaults, and it refuses a scope
that ends up empty. Search does not read graph labels. The label-based
opt-out in option B (`kind = archive`/`operational`, or a
`no-default-search` policy token) is part of this proposal and is not
enforced. No graph is ever added to a default scope automatically. A
deployment that wants a graph kept out of default search today has to list
it in `exclude_graphs`.

The problem: knowledge written to a named graph stays out of a default
search until an operator lists that graph, or until the deployment chooses
`all` and takes on every bulk graph's noise. An agent that gets NO CONTEXT
cannot tell "absent" from "in a graph I did not search".

## 1. Requirements

1. A default search can reach a relevant named graph that nobody listed.
2. Coverage names each graph that was added automatically and gives the
   evidence. It also says when routing was not evaluated, and why.
3. Bounded cost: the probe's work is capped by a constant that does not grow
   with the store or with the query's document frequency. Hitting a cap
   means routing is not evaluated. It never fails the search.
4. Never widen access. Retrieval policy is not access control. Routing only
   chooses among graphs the request could already have named explicitly. A
   graph excluded by configuration, a graph whose label opts it out (B), or
   a graph outside the caller's scoped-read grant is never probed.
5. Off by default and reversible by configuration. A precision loss must
   show up on the judged suite before rollout.
6. Coverage stays honest: `index_completeness` remains `not_certified`. A
   graph that was not routed has not been shown to hold nothing relevant.

## 2. Options

### A. Per-query lexical routing (recommended)

Applies only when the request omitted `graph`, `graphs` and `all_graphs`
and the resolved default is `root` or `list`. With an `all` default there
is nothing to route, and an explicit selection is never widened.

**Candidates.** Every registered committed graph that is not in the
resolved scope, not in `exclude_graphs`, not opted out by label, and (on a
scoped-read deployment) inside the caller's grant. Overlays are not
candidates. If no graph qualifies, the probe does not run.

**Probe, two bounded statements.**

1. Gate: `rank_bound::bounded_count(expr, route_probe_max_documents)`
   (default 10 000). If the expression matches more documents than that,
   routing is `not_evaluated: too_broad`. A term that common does not point
   to any one graph, and the ranked search still runs normally.
2. Enumerate: read at most `route_probe_max_documents` matching rowids
   *without* ranking. Join `facts` on `abs(rowid)` and keep current
   assertions in candidate graphs. Count distinct entities per graph, so an
   entity with fifty matching facts counts once:

   ```sql
   SELECT f.g, count(DISTINCT f.e)
   FROM (SELECT rowid FROM lexical_fts WHERE lexical_fts MATCH ?1 LIMIT ?3) m
   JOIN facts f ON f.rowid = abs(m.rowid)
   WHERE f.g IN (SELECT value FROM json_each(?2)) AND f.op = 1 AND f.valid_to IS NULL
   GROUP BY f.g
   ```

   The gate has already shown that the match set has at most the cap's
   number of documents, so this statement sees all of them. Nothing depends
   on rowid order.

Both statements run under one probe deadline, `route_probe_timeout_ms`
(default 25), installed with the existing `sparql::ProgressGuard`. When it
expires, routing is `not_evaluated: timeout` and the search continues on
the unrouted scope. A multi-term `AND` is the case that needs the deadline:
FTS5 intersects doclists, so a sparse intersection of two dense terms can
read more than the cap before it finds cap + 1 rows (section 4).

**Routing rule.** A candidate graph `g` is routed when both hold:

- `hits(g) >= route_min_hits` (default 2 distinct entities), and
- lift `>= route_min_lift` (default 3.0), where lift is `g`'s share of the
  candidate hits divided by `g`'s share of the candidate documents.

Graphs are ordered by lift, ties broken by hits and then by graph IRI, and
at most `route_max_graphs` (default 3) are added. Raw hit counts alone would
route the largest graph on almost every query (section 4: the bulk graph
held 549 of the hits for a common term purely because of its size, lift
about 1.0). Lift routes a graph only when the term is concentrated there.

The per-graph document counts for lift come from a small derived table,
`lexical_graph_documents(graph_id, documents, as_of)`. The bounded lexical
backfill writes it, and an explicit maintenance call refreshes it. A search
never builds it. If the table is missing, routing is
`not_evaluated: no_graph_statistics`. If it is older than the lexical
progress highwater, routing still runs and coverage reports
`statistics_as_of`.

**Search.** The normal search then runs on ROOT, the default list and the
routed graphs. The parallel path already fuses per-graph result lists with
reciprocal rank fusion, so a routed graph is one more branch. The keyword
leg always covers a routed graph. The semantic leg covers it only when
`named_graphs = true`. Otherwise coverage marks that graph
`semantic: "not_searched"`, so a keyword-only contribution is never
mistaken for full coverage. Routing never triggers vector backfill.

**Coverage.** `search_scope` gains:

```json
"routing": {
  "method": "lexical-probe/v1",
  "state": "routed" | "none_qualified" | "not_evaluated",
  "reason": null | "disabled" | "explicit_selection" | "default_all"
            | "no_candidates" | "too_broad" | "timeout"
            | "keyword_index_not_ready" | "no_graph_statistics",
  "probe_documents": 812,
  "statistics_as_of": "2026-12-11T06:00:00Z",
  "routed_graphs": [
    {"graph": "urn:example:memory", "hits": 14, "lift": 9.2,
     "semantic": "searched" | "not_searched"}
  ]
}
```

`graphs` keeps listing everything searched, routed graphs included.
Candidate graphs that were not routed are not listed. Their names and hit
counts would describe graphs the response has no other reason to mention.

### B. Registration-time policy (as a safety layer)

A new graph joins the default scope unless it opts out. In effect this is
`all` with self-declared exclusions. Use the existing label lattice instead
of a new predicate: a graph whose label has `kind = archive` or
`kind = operational`, or carries the policy token `no-default-search`, is
excluded from both B and A's candidates.

- Zero per-query cost.
- Risk: a bulk graph registered without a label degrades every default
  search until someone notices. That makes B a poor default on its own and
  a good exclusion layer for A.
- Because labels live in the meta-graph, a tenant cannot relabel its own
  graph to opt in or out. That is consistent with the label authority
  model, and it means an operator owns the opt-out list.

### C. Usage-learned promotion (deferred)

Promote a graph into the default list when explicit-graph searches against
it keep admitting context, for example N admitted searches from at least two
distinct callers in seven days.

- Learns from real demand.
- No per-graph outcome counters exist today. The search outcome journal is
  a private append journal, not a queryable counter store, so C needs a new
  derived counter. It promotes slowly and can lock in early noise. It also
  changes the default for every caller based on what some callers did,
  which is a policy change and should be proposed, not applied. Defer it
  until A is measured. If it is built, it should *propose* an addition to
  `default_graphs` for an operator to accept.

## 3. Recommendation

Implement A, off by default, with B's label opt-out as a hard candidate
exclusion. Defer C.

```toml
[quipu.search]
auto_route = false
route_probe_max_documents = 10000
route_probe_timeout_ms = 25
route_min_hits = 2
route_min_lift = 3.0
route_max_graphs = 3
```

Access: on a scoped-read deployment, intersect candidates with the caller's
grant *before* the probe, so a hit count can never reveal anything about a
graph the caller cannot read. `exclude_graphs` and label opt-outs are
retrieval policy, not access control. They narrow what is searched, and the
grant stays the boundary.

## 4. Measured cost (synthetic, local)

To size the bound before production numbers are available, a synthetic
SQLite 3.46.1 FTS5 store was built with the same shape: an `UNINDEXED`
`graph_id` and a `facts` table joined by rowid. It held 2 000 000 documents
of 12 Zipf-distributed words: ROOT 74%, one bulk graph 15%, and 40 small
graphs sharing 11%. Three planted terms had known spread. The numbers are
warm medians and maxima of 3–7 runs on one 20-core host, with the probe
excluding ROOT as A does.

| query     | doc freq | ranked probe `ORDER BY bm25 LIMIT 20` | gated probe, cap 10 000 | outcome |
| --------- | -------: | ------------------------------------: | ----------------------: | ------- |
| `rare`    |      117 | 0.5 ms (max 34)                       | 0.08 ms                 | 1 graph, all hits there (lift ≈ 95) |
| `w5000`   |      386 | 1.2 ms (max 31)                       | 0.55 ms (max 6.8)       | 31 graphs, none concentrated |
| `w500`    |    3 655 | 13.9 ms (max 266)                     | 5.4 ms (max 7.6)        | bulk graph 549 hits, lift ≈ 1.0 |
| `mid`     |   19 998 | 57.6 ms (max 1 450)                   | 0.44 ms                 | too_broad |
| `hot`     |  400 460 | 354.6 ms (max 483)                    | 0.41 ms                 | too_broad |
| `hot mid` |    4 071 | 29.1 ms                               | 15.3 ms (max 28)        | 41 graphs, none concentrated |

What this shows:

- The ranked probe that revision 1 proposed grows with document frequency.
  It cost 355 ms at 400k matches in 2M documents. The served index holds
  about 29.7M documents, and the Seeds graph alone holds about 106k
  comments, so a common term would cost seconds. The cost does not depend
  on the probe's `LIMIT`.
- The count gate stops at cap + 1, so it stayed under 0.6 ms for single
  terms of any frequency. The enumerate step reads at most the cap's number
  of rows. For single-term queries, the probe is bounded by the cap and not
  by store size.
- A multi-term `AND` is the exception: `hot mid` took 15 ms (max 28)
  because the intersection walks both doclists. The 25 ms probe deadline is
  what bounds that case.
- A cap of 2 000 refused `w500` (df 3 655), which a 10 000 cap evaluated.
  Hence the 10 000 default.
- Raw hit counts would have routed the bulk graph for `w500`. Lift rejects
  it (≈ 1.0) and routes `rare` (≈ 95).

These are local, synthetic numbers. They fix the shape of the bound, not its
production value. Section 5 says what has to be measured on the served
store.

## 5. Measurement before rollout

1. **Cost on the served store.** Replay the frozen judged suite's queries
   through the probe alone, with `auto_route` on in a shadow mode that
   computes routing and records it in coverage but does not widen the
   search. Report p50, p95 and p99 probe latency and the share of queries
   in each `routing.state`/`reason`. Acceptance: p95 at most 20 ms, and
   `timeout` on at most 1% of queries.
2. **Quality.** Run the suite in four arms: baseline (the configured
   default), A, A over the default list, and `all`. Report admitted-context
   precision and recall per arm, and the share of queries where routing
   added a graph. Adopt A only if precision stays within the agreed
   tolerance of baseline and recall improves on the named-graph cases.
3. **Thresholds.** Sweep `route_min_lift` over {2, 3, 5} and
   `route_probe_max_documents` over {5k, 10k, 20k} in shadow mode before
   choosing defaults. Change a default only with the sweep's numbers.

## 6. Implementation slices (after a ruling)

Each slice is separately testable and lands with `auto_route` off.

1. `lexical_graph_documents`: derived table, written by bounded backfill
   and refreshed by explicit maintenance. Tests: counts match a full count
   after backfill, a search never writes it, and dropping the lexical index
   drops it.
2. Probe function in `src/lexical/` returning the routing decision:
   gate, enumerate, lift, deadline. Tests: a planted concentrated term
   routes, a uniform term does not, too broad and timeout return
   `not_evaluated` without an error, excluded, label-opted-out and
   ungranted graphs are never counted, and results are the same across
   runs.
3. `GraphScope` integration: the routed ids join the scope, the semantic
   leg keeps the `named_graphs` rule for each routed graph, and coverage
   gains `routing`. Tests: an explicit selection and an `all` default are
   never routed, `exclude_graphs` still wins, and coverage names routed
   graphs only.
4. Shadow mode and the measurement in section 5.

## 7. Questions for the ruling

1. Adopt A with B as a candidate exclusion, and defer C? (Recommended: yes.)
2. Label opt-out vocabulary: `kind` in {`archive`, `operational`} plus
   policy token `no-default-search`, or the token alone? (Recommended: the
   token alone. Kinds describe data, and a deployment may want an
   operational graph routable.)
3. Should the default for new deployments move to A over
   `default_graph_scope = "root"` after shadow measurement passes, or stay
   off with an operator opt-in? (Recommended: an operator opt-in until two
   deployments have shadow data.)
4. Acceptance numbers: p95 probe at most 20 ms, `timeout` at most 1%, and the
   precision tolerance for section 5.2. Who sets the tolerance?
5. Should C exist at all, given that the most it should ever do is propose
   a `default_graphs` change for an operator?

## 8. Out of scope

- Moving data between graphs, or changing graph IRIs.
- Automatic vector backfill for routed graphs. That remains an explicit,
  bounded maintenance call.
- Routing in SPARQL. SPARQL reads stay ROOT-scoped by default, and dataset
  selection stays explicit (`FROM`, `FROM NAMED`, `graph`).
- Remote endpoints. Coverage keeps `remote_endpoints: "not_searched"`.
