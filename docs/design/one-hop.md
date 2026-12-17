# Bounded one-hop relationship lookup

Run `just one-hop` with Python 3.10 or later. This synthetic executable
model tests a proposed read contract. It installs no schema, grants,
queries or endpoints.

## What is missing

- In `src/mcp/named_query.rs`, `service_deps` binds the subject and
  `references_to` binds the object. Both select a variable predicate
  with DISTINCT and LIMIT, without stable order or endpoint types.
  A more specific SPARQL template can constrain the result. LIMIT alone
  gives no bound on work before sorting, joining or deduplication.
- The current graph/entity/attribute/value index in
  `src/store/migrate.rs` helps outgoing reads. The active reverse
  value/graph/entity index lacks the predicate in its prefix. Neither
  key partitions by visibility and resource types.
- `src/store/projections.rs` materializes scalar values with a multiplicity
  flag. That loses individual neighbors. `src/store/projections_rows.rs`
  provides snapshot transaction evidence and ordered paging, but also
  counts multi-valued rows over the selection beyond the page.

## Proposed projection

A trusted builder takes a complete, single-generation resource map,
grant set and current assertions. Each resource has one canonical unsigned
64-bit ID and one type in this model. A real adapter must resolve exact
IRIs and types in the selected graph at that snapshot, reject ambiguous
or missing mappings and literal endpoints, and provide the audience
assignment. Labels never select resources. The model assumes trusted
typed input and authenticated principals.

Each scope fixes audience, graph, predicate, subject type, object type
and one direction. Admit edges at build time into separate adjacency
lists keyed by scope and selected ID. Outgoing fixes the subject and
incoming fixes the object. Store unique pairs in numeric subject/object
order, so the varying endpoint is always ascending. No fallback graph,
reverse inference or recursive expansion. Hidden edges never enter the
reader's list. If visibility varies within an audience, split it before
indexing or refuse that scope.

Publish the immutable map, policy and both indexes together. A generation
must change on any data, mapping or authorization change. Pin one such
bundle for the request and invalidate stale grants on replacement.
The compiler rejects assertions with different generation or observation
time. Every lookup requires the exact expected pair and echoes it with
the selected ID and scope, including on empty results. Consumers combining
directions must use the same pair and discard both on mismatch.

Check the principal's exact scope grant and selected resource before
the adjacency seek. Check cancellation before seeking, before each
record and before returning. Cancellation discards partial output.
Read at most 100 pairs plus one truncation witness. Never count the tail.

## Measured lookup work

Each row below applies separately to incoming and outgoing lookups.
The fixture builds both lists around the same ID in descending input order.

| Degree per direction | List seeks | Records examined | Bytes examined | Displayed | Truncated |
| ---: | ---: | ---: | ---: | ---: | :--- |
| 0 | 1 | 0 | 0 | 0 | no |
| 8 | 1 | 8 | 128 | 8 | no |
| 100 | 1 | 100 | 1600 | 100 | no |
| 101 | 1 | 101 | 1616 | 100 | yes |
| 50000 | 1 | 101 | 1616 | 100 | yes |

The meter counts actual slices decoded from packed adjacency data, two
big-endian 64-bit IDs per record. Denials cost zero list seeks. A control
with 1000 hidden outgoing edges still reads only the one visible pair.
Hash table probes, Python allocations, response encoding and physical
page I/O are outside this byte count. Dictionary access is expected
constant time. Building, sorting and duplicating lists costs work and
memory proportional to the admitted data plus sorting overhead.

This proves the bounded record path in memory only. A persisted version
would need separate evidence for index seeks, page reads, cancellation
during storage operations and atomic generation replacement before use.
