# Automatic graph selection for default search scope

Status: proposed (design only; no code until a ruling).

## 0. What exists

- `[quipu.search] default_graph_scope` = `root` | `all` | `list`, plus
  `exclude_graphs`. `list` reads `default_graphs`, the configurable half from
  PR 1431. `src/search_graph_scope.rs` (`GraphScope::parse_any`) resolves
  the scope. `GraphScope::coverage` reports which graphs a search covered,
  which were excluded and which listed graphs are unregistered.
- `src/store/search_scope_policy.rs` persists the default policy.
- `src/lexical.rs`: the opt-in FTS5 index stores `graph_id` on every
  assertion. A keyword probe can therefore count hits per graph without any
  named-graph vectors.
- Named-graph semantic search needs vectors for that graph
  (`/embed_backfill_graph`). Keyword search does not.

The problem: knowledge written to a named graph stays invisible to a default
search until an operator lists that graph. An agent that gets NO CONTEXT
cannot tell "absent" from "in a graph I did not search".

## 1. Requirements

1. A default search can reach a relevant named graph that nobody listed.
2. Coverage says which graphs were added automatically, and why.
3. Bounded cost: a fixed, small extra budget per query, with no unbounded
   fan-out across graphs.
4. Never widen access. A graph excluded by configuration, a graph that
   declares itself private, or a graph the caller has no scoped-read grant
   for is never routed.
5. Off by default and reversible by configuration. A precision loss must
   show up on the judged suite before rollout.

## 2. Options

### A. Per-query lexical routing (recommended)

Before the normal search, run one bounded keyword probe over the FTS index
restricted to `graph_id NOT IN (root, default list, excluded, private)`.
Take the top `route_probe_limit` hits (default 20). A graph joins this
query's scope if it holds at least `route_min_hits` (default 2) of those
hits and at least one hit covers the query's subject term. At most
`route_max_graphs` (default 3) graphs are added. Then the normal search
runs on ROOT + default list + routed graphs.

- Coverage adds `routed_graphs: [{graph, hits, subject_hit}]` and
  `routing: "lexical-probe/v1"`.
- Cost: one FTS query with a LIMIT, plus the normal search. A graph without
  vectors still contributes through keyword and hybrid fusion. Semantic
  recall in that graph needs its vectors, and coverage marks
  `vectors: missing` so the caller can tell.
- Risks: precision, since a lexical coincidence can pull in a noisy graph.
  The subject-term rule and the min-hits floor address this, and the judged
  suite measures it.

### B. Registration-time policy

When a graph is registered, it joins the default scope unless it carries a
graph-level annotation such as `quipu:searchDefault false` (private, bulk,
or regenerable ingest). In effect this is `all` with self-declared
exclusions.

- Simple and zero per-query cost.
- Risk: a bulk graph registered without the annotation degrades every
  default search until someone notices. This makes B a poor default and a
  good safety layer: A should honor the same annotation as an exclusion.

### C. Usage-learned promotion

Promote a graph into the default list when explicit-graph searches against
it keep admitting context, for example N admitted searches from at least
two distinct callers in seven days.

- Learns from real demand.
- Needs per-graph outcome counters; the search outcome journal is the
  natural source. It promotes slowly and can lock in early noise. Defer it
  until A is measured.

## 3. Recommendation

Implement A, gated off by default:
`[quipu.search] auto_route = false`, with `route_probe_limit`,
`route_min_hits` and `route_max_graphs`. Honor B's `quipu:searchDefault false`
annotation and `exclude_graphs` as hard exclusions, and keep C as a later
item.

Access: route only graphs the request is already authorized to read. On a
scoped-read deployment, intersect candidates with the caller's grants before
the probe, so a hit count can never leak the existence of a private graph.

## 4. Measurement before rollout

Run the frozen judged suite in four arms: baseline (configured default
scope), A, A plus the default list, and `all`. Report admitted-context
precision and recall per arm, and the share of queries where routing added
a graph. Adopt A only if precision does not drop below baseline by more than
the agreed tolerance and recall on the named-graph cases improves. Report
p50 and p95 latency per arm; the probe must stay within a fixed budget
(target p95 under 20 ms on the production store).

## 5. Out of scope

- Moving data between graphs, or changing graph IRIs.
- Automatic vector backfill for routed graphs. That remains an explicit,
  bounded maintenance call.
