# Impact Analysis

Recipes for answering "what breaks if X goes down?" using SPARQL property
paths and graph projection.

## Direct Dependencies

Find everything that directly depends on a specific service:

```sparql
PREFIX ont: <http://aegis.gastown.local/ontology/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT ?dependent ?label
WHERE {
  ?dependent ont:dependsOn <http://aegis.gastown.local/ontology/postgres> .
  ?dependent rdfs:label ?label .
}
```

## Transitive Blast Radius

Follow the full dependency chain with property path `+`:

```sparql
PREFIX ont: <http://aegis.gastown.local/ontology/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT DISTINCT ?affected ?label
WHERE {
  ?affected ont:dependsOn+ <http://aegis.gastown.local/ontology/postgres> .
  ?affected rdfs:label ?label .
}
```

This traverses one or more `dependsOn` hops — if A depends on B, and B
depends on postgres, then A appears in the results.

## Host-Level Impact

"Everything that breaks if korimako goes down" — services running on korimako
plus anything that depends on them:

```sparql
PREFIX ont: <http://aegis.gastown.local/ontology/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT DISTINCT ?affected ?label ?reason
WHERE {
  {
    ?affected ont:runsOn <http://aegis.gastown.local/ontology/korimako> .
    BIND("runs on korimako" AS ?reason)
  }
  UNION
  {
    ?affected ont:dependsOn+/ont:runsOn <http://aegis.gastown.local/ontology/korimako> .
    BIND("depends on service on korimako" AS ?reason)
  }
  ?affected rdfs:label ?label .
}
```

| ?label | ?reason |
|--------|---------|
| traefik | runs on korimako |
| pihole | runs on korimako |
| grafana | runs on korimako |

The `BIND` clause annotates each row with the reason it appears.

## Impact Count by Host

Which hosts are single points of failure?

```sparql
PREFIX ont: <http://aegis.gastown.local/ontology/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT ?hostLabel (COUNT(DISTINCT ?affected) AS ?blastRadius)
WHERE {
  ?host a ont:Host .
  ?host rdfs:label ?hostLabel .
  {
    ?affected ont:runsOn ?host .
  }
  UNION
  {
    ?affected ont:dependsOn+/ont:runsOn ?host .
  }
}
GROUP BY ?hostLabel
ORDER BY DESC(?blastRadius)
```

## Graph Projection for Visual Analysis

For more complex analysis, project the dependency graph and run algorithms:

```bash
curl -s localhost:3030/project -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "algorithm": "components",
    "predicate": "http://aegis.gastown.local/ontology/dependsOn"
  }'
```

`predicate` (and `type` for node types) restrict the projection; `algorithm`
selects `stats` (the default), `in_degree`, `pagerank`, `ppr`, `components`,
`louvain` or `shortest_path` (with `from` and `to`). Useful algorithms here:

- **In-degree centrality**: Most-depended-upon services
- **Connected components**: Independent failure domains
- **Shortest path**: How are two services connected?

### In-Degree: Most Critical Services

```json
{
  "tool": "quipu_project",
  "input": {
    "algorithm": "in_degree",
    "predicate": "http://aegis.gastown.local/ontology/dependsOn"
  }
}
```

Services with the highest in-degree are your most critical dependencies.

## Materialised Impact via the Reasoner

The SPARQL property path approach above re-derives transitive chains at
query time. For graphs that change infrequently but are queried often,
you can **materialise** the transitive closure using the reasoner — derived
facts sit in the store alongside raw facts and are queryable without
property paths.

### Set Up Rules

Create `impact-rules.ttl`:

```turtle
@prefix rule:  <http://quipu.local/rule#> .
@prefix ex:    <http://aegis.gastown.local/rules/> .

ex:impact a rule:RuleSet ;
    rule:defaultPrefix "http://aegis.gastown.local/ontology/" .

ex:depends_on_transitive a rule:Rule ;
    rule:id "depends_on_transitive" ;
    rule:head "dependsOn(?a, ?c)" ;
    rule:body "dependsOn(?a, ?b), dependsOn(?b, ?c)" .

ex:runs_on_transitive a rule:Rule ;
    rule:id "runs_on_transitive" ;
    rule:head "runsOn(?svc, ?host)" ;
    rule:body "runsOn(?svc, ?container), runsOn(?container, ?host)" .
```

### Run the Reasoner

```bash
quipu reason --rules impact-rules.ttl --db homelab.db
```

Now transitive edges are first-class facts in the companion inferred graph.
The blast radius query simplifies to a flat lookup over ROOT plus that graph:

```sparql
PREFIX ont: <http://aegis.gastown.local/ontology/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT DISTINCT ?affected ?label
FROM <urn:quipu:graph:root>
FROM <urn:quipu:graph:root#inferred>
WHERE {
  ?affected ont:dependsOn <http://aegis.gastown.local/ontology/postgres> .
  ?affected rdfs:label ?label .
}
```

No `+` operator, no property paths — the reasoner has already closed the
chain. This is faster for repeated queries and simpler for agents to
consume (they don't need to understand property path syntax).

### Keep It Fresh

To keep derived facts updated automatically when base facts change, use a
long-running server. `quipu reason --reactive` only registers an observer for the lifetime of that
one CLI command, and needs a `reactive-reasoner` build. For derived facts that
stay fresh, store the rules with your shapes and run `quipu-server` from a
build with that feature (the `full` feature set includes it). The server
registers the reactive reasoner at startup, and `POST /shapes` swaps the rules
in without a restart. See
[The Rule Builder](../tutorials/rule-builder.md#step-6-go-reactive).

### Property Paths vs Reasoner: When to Use Which

| Approach | Best for |
|----------|----------|
| **Property paths** (`dependsOn+`) | Ad-hoc exploration, one-off queries, small graphs |
| **Reasoner rules** | Repeated queries, agent consumption, cross-predicate joins, counterfactual analysis |

The two approaches are complementary. Property paths work on any graph
without setup. The reasoner requires writing rules up front but pays back
on every subsequent query.

### Counterfactual Impact

The reasoner's `speculate()` API lets you test hypothetical changes
without committing them:

The `speculate()` callback receives a read-only `&Store`, so it cannot run
`evaluate` (which needs `&mut Store`). Register the reactive reasoner on the
store first (`reactive-reasoner` feature): it re-derives inside the speculative
savepoint, and the callback reads the derived facts with a query that
composes the companion inferred graph (`FROM <urn:quipu:graph:root> FROM
<urn:quipu:graph:root#inferred>`), where derived facts live.

```rust
store.add_observer(std::sync::Arc::new(quipu::ReactiveReasoner::new(ruleset)));
let remaining = store.speculate(&retractions, timestamp, |s| {
    match quipu::sparql::query(s, "SELECT ?svc FROM <urn:quipu:graph:root> FROM <urn:quipu:graph:root#inferred> WHERE { ?svc <http://aegis.gastown.local/ontology/dependsOn> ?dep }")? {
        quipu::sparql::QueryResult::Select { rows, .. } => Ok(rows.len()),
        _ => unreachable!("SELECT returns rows"),
    }
})?;
println!("dependsOn edges left if postgres goes down: {remaining}");
```

See [The Rule Builder tutorial](../tutorials/rule-builder.md) for a
complete worked example.

## Temporal Impact: What Changed?

Compare the dependency graph before and after a change:

```bash
# Snapshot before (transaction 5)
quipu read "PREFIX ont: <http://aegis.gastown.local/ontology/>
SELECT ?svc ?dep WHERE { ?svc ont:dependsOn ?dep }" --db my.db --tx 5

# Current state
quipu read "PREFIX ont: <http://aegis.gastown.local/ontology/>
SELECT ?svc ?dep WHERE { ?svc ont:dependsOn ?dep }" --db my.db
```

Diff the two result sets to see which dependencies were added or removed.
