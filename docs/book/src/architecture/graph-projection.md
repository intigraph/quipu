# Graph Projection

> **Implementation status (2026-07-23, kelly):** ✅ **Implemented.** `src/graph.rs` —
> `project`, `in_degree`, `connected_components` (Kosaraju SCC), and `shortest_path`
> (A*), each matching the documented algorithm and JSON output, dispatched by the
> `quipu_project` MCP tool. (PageRank/PPR + Louvain also ride this Projection API — see
> `docs/design/pagerank.md`.) Verified by grep.

Quipu can materialize its fact store into an in-memory directed graph
(via [petgraph](https://crates.io/crates/petgraph)) for running graph
algorithms such as strongly connected components and shortest path.

## How It Works

The `project()` function scans entity-to-entity relationships in the
store and builds a `petgraph::DiGraph`:

- **Nodes** = entities (term IDs)
- **Edges** = relationships where the object is also an entity (`Value::Ref`)
- **Edge weight** = predicate ID

Optional filters narrow the projection:

| Filter | Description |
|--------|-------------|
| `type_filter` | Only include entities of a given `rdf:type` |
| `predicate_filter` | Only include edges with a given predicate |
| `graph` | Project one named graph's own facts instead of ROOT |

Scoping to a named graph (`project_in_graph` / the tool's `graph` parameter)
reads the same scope a `GRAPH <iri> { … }` query sees, so projecting a small
derived layer stays cheap even when the ROOT episode log is large. Projections
are also memoized on the store (`project_cached`), keyed by graph, type filter,
predicate filter and the `latest_tx_id` change stamp. The store keeps a single
resident projection: a call reuses it only when it has the same key as the
previous call and no transaction has committed since. Any commit, or a call with
a different shape, rebuilds and replaces it, so alternating projections A, B, A
re-scans A even with no writes in between.

## Available Algorithms

### Stats

Basic graph metrics: node count and edge count.

### In-Degree Centrality

Rank entities by how many incoming relationships they have.
Useful for finding "hub" entities that many things depend on. A plain in-degree
count can also be written in SPARQL with `COUNT` and `GROUP BY`; the projection
is the faster path for repeated graph analysis. The default `limit` is 20.

```json
{
  "tool": "quipu_project",
  "input": {
    "algorithm": "in_degree",
    "type": "http://example.org/Service",
    "limit": 10
  }
}
```

Returns:

```json
{
  "algorithm": "in_degree",
  "results": [
    { "entity": "http://example.org/traefik", "in_degree": 12 },
    { "entity": "http://example.org/postgres", "in_degree": 8 }
  ],
  "count": 2
}
```

### Connected Components

Find clusters of entities that are connected to each other
(strongly connected components via Kosaraju's algorithm).

```json
{
  "tool": "quipu_project",
  "input": { "algorithm": "components" }
}
```

### Shortest Path

Find the shortest path between two entities (A* algorithm).

```json
{
  "tool": "quipu_project",
  "input": {
    "algorithm": "shortest_path",
    "from": "http://example.org/traefik",
    "to": "http://example.org/postgres"
  }
}
```

Returns an object with `algorithm`, `from`, `to`, `path` (an ordered list of
entity IRIs, or null if unreachable) and `length` (hops, or null).

## Rust API

```rust
use quipu::graph::{project, in_degree, connected_components, shortest_path};

// Project all entities and relationships
let pg = project(&store, None, None).unwrap();
println!("Nodes: {}, Edges: {}", pg.node_count(), pg.edge_count());

// Find most-connected entities
let ranked = in_degree(&pg);
for (id, degree) in ranked.iter().take(5) {
    println!("{}: {} incoming", id, degree);
}

// Find clusters
let components = connected_components(&pg);
println!("Found {} connected components", components.len());

// Find a path
let path = shortest_path(&store, &pg, "http://ex.org/a", "http://ex.org/z").unwrap();
```
