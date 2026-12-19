# Parallel graph search behavior, version 1

This source change preserves persisted omitted search scopes, including ROOT
on legacy stores, regardless of `parallel`. It changes multi-graph ranking to reciprocal rank
fusion and introduces explicit partial coverage. It does not authorize a release,
deployment, graph migration or movement of directives.

Before upgrading, inspect `[quipu.search]` and the registered graph inventory.
Use `exclude_graphs` for graphs that should not participate in retrieval. An
explicit scope or configured default still wins; these knobs remain retrieval
policy, not access control. Broadening legacy retrieval requires an explicit
`default_graph_scope = "all"` or `default_graphs` decision.

File-backed SQLite searches use independent read-only connections, with at
most 16 shard readers per search handle by default. The default
`shard_timeout_ms = 0` derives the multi-shard deadline from 80% of the
remaining request time, or 30 seconds without a request deadline; a positive
value caps shard work, still bounded by the remaining request time. A
single-shard scope ignores the shard deadline and uses the request budget.
Consumers must inspect `search_scope.partial` and every shard's status before
making absence claims. The merged score is RRF, not cosine; context admission
retains raw evidence requirements. No fact or store identity migration occurs.

For execution rollback, set `parallel = false` through the managed configuration
path; this leaves retrieval scope unchanged. No data restore is needed. Existing persisted
store defaults are retained, including the legacy compatibility marker.

Validation in the source checkout covers default recall, unembedded directives,
separate database files, duplicate entity IRIs, exclusions and delayed shards.
Release/deployment acceptance additionally requires the actual November 30
directive and ROOT-plus-memory p95 below one second on kota. Those live checks
are not established by the synthetic tests.
