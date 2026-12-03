# Parallel graph search behavior, version 1

This source change broadens an omitted search scope on legacy stores to ROOT
plus registered named graphs. It changes multi-graph ranking to reciprocal rank
fusion and introduces explicit partial coverage. It does not authorize a release,
deployment, graph migration or movement of directives.

Before upgrading, inspect `[quipu.search]` and the registered graph inventory.
Use `exclude_graphs` for graphs that should not participate in retrieval. An
explicit scope or configured default still wins; these knobs remain retrieval
policy, not access control. Operators requiring the old scope should set
`default_graph_scope = "root"` before upgrading.

File-backed SQLite searches use independent read-only connections, with a
750 ms shard deadline and at most 16 shard readers per search handle by default.
Consumers must inspect `search_scope.partial` and every shard's status before
making absence claims. The merged score is RRF, not cosine; context admission
retains raw evidence requirements. No fact or store identity migration occurs.

For rollback, set `parallel = false` and `default_graph_scope = "root"` through
the managed configuration path. No data restore is needed. Existing persisted
store defaults are retained, including the legacy compatibility marker.

Validation in the source checkout covers default recall, unembedded directives,
separate database files, duplicate entity IRIs, exclusions and delayed shards.
Release/deployment acceptance additionally requires the actual November 30
directive and ROOT-plus-memory p95 below one second on kota. Those live checks
are not established by the synthetic tests.
