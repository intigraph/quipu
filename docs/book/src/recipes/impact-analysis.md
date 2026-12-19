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

For more complex analysis, project the dependency graph and run an
algorithm over it. `predicate` restricts the projection to one edge
predicate (`type` restricts it to nodes of one `rdf:type`), and
`algorithm` selects the computation. Without `algorithm` you get `stats`,
which is only the node and edge counts:

```bash
curl -s localhost:3030/project -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "predicate": "http://aegis.gastown.local/ontology/dependsOn"
  }'
```

The reply has the shape `{"nodes": <n>, "edges": <n>}` and nothing more.

Pick an algorithm for the question you are asking:

- **In-degree centrality** (`in_degree`): most-depended-upon services
- **Connected components** (`components`): independent failure domains
- **Shortest path** (`shortest_path` with `from` and `to`): how are two
  services connected?

Unknown keys are ignored rather than refused: `predicate_filter` or
`type_filter` projects the whole graph and is listed under
`ignored_fields` in the response.

### In-Degree: Most Critical Services

```json
{
  "tool": "quipu_project",
  "input": {
    "predicate": "http://aegis.gastown.local/ontology/dependsOn",
    "algorithm": "in_degree",
    "limit": 10
  }
}
```

The result lists `{"entity": <IRI>, "in_degree": <n>}` pairs, highest first.
Services with the highest in-degree are your most critical dependencies.

## Materialised Impact via the Reasoner

The SPARQL property path approach above re-derives transitive chains at
query time. For graphs that change infrequently but are queried often,
you can **materialise** the transitive closure using the reasoner. Derived
facts are written to the ROOT graph's companion inferred graph,
`<urn:quipu:graph:root#inferred>`, and are queryable without property paths
once you compose that graph with the base.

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

Now transitive edges are first-class facts. The blast radius query
simplifies to a flat lookup over the base graph plus its companion:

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
chain. Leave out the two `FROM` lines and the query sees only the base
graph, so it returns direct dependents only. This is faster for repeated queries and simpler for agents to
consume (they don't need to understand property path syntax).

### Keep It Fresh

Reactive evaluation requires the `reactive-reasoner` feature, included in
the `full` build.

Reactive evaluation keeps derived facts current, but only inside a
long-lived process that holds the store open. `quipu-server` registers a
reactive reasoner at startup over the rules stored in the shapes table, so
load the rules into the store and write through the server:

```bash
quipu shapes load impact-rules impact-rules.ttl --db homelab.db
quipu-server --db homelab.db --bind 127.0.0.1:3030
```

Now every write through the server that touches `dependsOn` or `runsOn`
re-derives the affected transitive edges. `quipu reason --reactive` is not
a substitute: it registers the observer in its own CLI process, which then
exits, so other processes' writes are not re-derived. With CLI-only writes,
rerun `quipu reason --rules impact-rules.ttl --db homelab.db` after each
batch.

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

```rust
// "What if postgres goes down?" With a ReactiveReasoner observer registered
// on `store`, the hypothetical retraction re-derives inside the savepoint.
// The closure gets a read-only &Store, so it queries the hypothetical state.
let still_depending = store.speculate(&retractions, timestamp, |s| {
    Ok(quipu::sparql_query(s, dependents_of_postgres)?.rows().len())
})?;
println!("{still_depending} services would still depend on postgres");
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
