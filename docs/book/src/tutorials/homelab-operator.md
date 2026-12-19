# The Homelab Operator

> "I want to know what breaks if korimako goes down."

You run a homelab — a handful of machines with dozens of services, wired
together with reverse proxies, DNS, and hope. You need a way to track what
runs where, what depends on what, and what the blast radius is when a host
goes down.

This tutorial walks through modeling your infrastructure as a knowledge graph,
querying dependencies with SPARQL, and ingesting changes from monitoring
agents.

## Step 1: Model Your Infrastructure

Create `homelab.ttl` with your hosts and services:

```turtle
@prefix hw:   <http://example.org/homelab/> .
@prefix xsd:  <http://www.w3.org/2001/XMLSchema#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

# Type hierarchy
hw:WebApp     rdfs:subClassOf hw:Service .
hw:Database   rdfs:subClassOf hw:Service .

# Hosts
hw:korimako a hw:Host ;
    rdfs:label   "korimako" ;
    hw:hostname  "korimako.example" ;
    hw:cpuCores  "8"^^xsd:integer ;
    hw:memoryMB  "32768"^^xsd:integer .

hw:palau a hw:Host ;
    rdfs:label   "palau" ;
    hw:hostname  "palau.example" ;
    hw:cpuCores  "4"^^xsd:integer ;
    hw:memoryMB  "16384"^^xsd:integer .

# Services
hw:traefik a hw:WebApp ;
    rdfs:label    "traefik" ;
    hw:runsOn     hw:korimako ;
    hw:port       "443"^^xsd:integer ;
    hw:dependsOn  hw:pihole .

hw:pihole a hw:Service ;
    rdfs:label  "pihole" ;
    hw:runsOn   hw:korimako ;
    hw:port     "53"^^xsd:integer .

hw:grafana a hw:WebApp ;
    rdfs:label    "grafana" ;
    hw:runsOn     hw:korimako ;
    hw:dependsOn  hw:prometheus ;
    hw:dependsOn  hw:postgres .

hw:prometheus a hw:Service ;
    rdfs:label  "prometheus" ;
    hw:runsOn   hw:palau .

hw:postgres a hw:Database ;
    rdfs:label  "postgres" ;
    hw:runsOn   hw:palau ;
    hw:port     "5432"^^xsd:integer .

hw:nginx a hw:WebApp ;
    rdfs:label    "nginx" ;
    hw:runsOn     hw:palau ;
    hw:dependsOn  hw:postgres .
```

Load it:

```bash
quipu knot homelab.ttl --db homelab.db
```

## Step 2: Query — What Runs on Each Host?

```sparql
PREFIX hw: <http://example.org/homelab/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT ?host ?svc
WHERE {
  ?svc hw:runsOn ?host .
  ?host rdfs:label ?hostLabel .
  ?svc rdfs:label ?svcLabel .
}
ORDER BY ?hostLabel
```

```bash
quipu read "PREFIX hw: <http://example.org/homelab/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?hostLabel ?svcLabel WHERE {
  ?svc hw:runsOn ?host .
  ?host rdfs:label ?hostLabel .
  ?svc rdfs:label ?svcLabel .
} ORDER BY ?hostLabel ?svcLabel" --db homelab.db
```

| ?hostLabel | ?svcLabel |
|------------|-----------|
| korimako | grafana |
| korimako | pihole |
| korimako | traefik |
| palau | nginx |
| palau | postgres |
| palau | prometheus |

## Step 3: Impact Analysis — What Breaks if Korimako Goes Down?

This is the killer query. Find all services on korimako, then find everything
that depends on them (directly or transitively):

```sparql
PREFIX hw: <http://example.org/homelab/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT ?affected ?label
WHERE {
  ?affected hw:dependsOn+/hw:runsOn hw:korimako .
  ?affected rdfs:label ?label .
}
```

The property path `hw:dependsOn+/hw:runsOn` means: follow one or more
`dependsOn` edges, then one `runsOn` edge, and check if it lands on korimako.

| ?affected | ?label |
|-----------|--------|
| `hw:traefik` | traefik |

Traefik depends on pihole, which runs on korimako. But traefik itself also
runs on korimako — so if korimako goes down, you lose traefik, pihole, and grafana
(all locally hosted), plus anything that transitively depends on them.

A more complete impact query — services that run on korimako OR depend on
services running on korimako:

```sparql
PREFIX hw: <http://example.org/homelab/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT DISTINCT ?svc ?label
WHERE {
  {
    ?svc hw:runsOn hw:korimako .
  }
  UNION
  {
    ?svc hw:dependsOn+/hw:runsOn hw:korimako .
  }
  ?svc rdfs:label ?label .
}
```

## Step 4: Enforce Structure with SHACL

Prevent malformed data from entering the graph. Create `homelab.shapes.ttl`:

```turtle
@prefix sh:   <http://www.w3.org/ns/shacl#> .
@prefix hw:   <http://example.org/homelab/> .
@prefix xsd:  <http://www.w3.org/2001/XMLSchema#> .

hw:HostShape a sh:NodeShape ;
    sh:targetClass hw:Host ;
    sh:property [
        sh:path hw:hostname ;
        sh:datatype xsd:string ;
        sh:minCount 1 ;
        sh:maxCount 1 ;
    ] ;
    sh:property [
        sh:path hw:cpuCores ;
        sh:datatype xsd:integer ;
        sh:minCount 1 ;
    ] .

hw:ServiceShape a sh:NodeShape ;
    sh:targetClass hw:Service ;
    sh:property [
        sh:path hw:runsOn ;
        sh:class hw:Host ;
        sh:minCount 1 ;
        sh:maxCount 1 ;
    ] .
```

Load shapes and validate:

```bash
quipu shapes load homelab homelab.shapes.ttl --db homelab.db
```

Now any new service without a `runsOn` edge is rejected.

## Step 5: Ingest from Monitoring Agents

When an agent discovers new infrastructure, it can push episodes:

The server mints these node, type and relation IRIs under its `[quipu] base_ns`,
which has no default: configure an absolute IRI ending in `/` or `#` (see
[Configuration](../getting-started/configuration.md)) or the episode is
refused. With a vocabulary loaded, the types and relations must be governed
terms.

```bash
curl -s localhost:3030/episode -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "name": "prometheus-discovery-2026-04-04",
    "source": "prometheus-sd",
    "nodes": [
      {"name": "redis", "type": "Service", "description": "Cache layer"},
      {"name": "yap", "type": "Host", "properties": {"hostname": "yap.example"}}
    ],
    "edges": [
      {"source": "redis", "target": "yap", "relation": "runsOn"},
      {"source": "nginx", "target": "redis", "relation": "dependsOn"}
    ]
  }'
```

The episode creates entities and relationships in a single transaction,
with provenance tracking back to the discovery agent.

## Step 6: Time-Travel After Changes

After adding redis, query what the graph looked like before:

```bash
quipu read "PREFIX hw: <http://example.org/homelab/>
SELECT ?svc WHERE { ?svc a hw:Service }" --db homelab.db --tx 1
```

Transaction 1 only had the original six services. The current state includes
redis.

## Useful Queries for Operators

### Services with no dependencies (leaf nodes)

```sparql
PREFIX hw: <http://example.org/homelab/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT ?svc ?label
WHERE {
  ?svc a hw:Service .
  ?svc rdfs:label ?label .
  FILTER NOT EXISTS { ?svc hw:dependsOn ?dep }
}
```

### Hosts sorted by service count

```sparql
PREFIX hw: <http://example.org/homelab/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT ?hostLabel (COUNT(?svc) AS ?n)
WHERE {
  ?svc hw:runsOn ?host .
  ?host rdfs:label ?hostLabel .
}
GROUP BY ?hostLabel
ORDER BY DESC(?n)
```

### Resource utilization summary

```sparql
PREFIX hw: <http://example.org/homelab/>

SELECT (SUM(?cores) AS ?totalCores) (SUM(?mem) AS ?totalMB)
       (COUNT(?host) AS ?hostCount)
WHERE {
  ?host a hw:Host .
  ?host hw:cpuCores ?cores .
  ?host hw:memoryMB ?mem .
}
```

## Step 7: Materialise Dependencies with the Reasoner

The property path queries above (`dependsOn+`, `runsOn+`) re-derive
transitive chains every time you run them. For a graph you query often,
the reasoner can materialise those chains once and keep them fresh.

Create `infra-rules.ttl`:

```turtle
@prefix rule: <http://quipu.local/rule#> .
@prefix ex:   <http://example.org/rules/> .

ex:homelab a rule:RuleSet ;
    rule:defaultPrefix "http://example.org/homelab/" .

ex:depends_on_transitive a rule:Rule ;
    rule:id "depends_on_transitive" ;
    rule:head "dependsOn(?a, ?c)" ;
    rule:body "dependsOn(?a, ?b), dependsOn(?b, ?c)" .

ex:runs_on_transitive a rule:Rule ;
    rule:id "runs_on_transitive" ;
    rule:head "runsOn(?svc, ?host)" ;
    rule:body "runsOn(?svc, ?mid), runsOn(?mid, ?host)" .
```

Run it:

```bash
quipu reason --rules infra-rules.ttl --db homelab.db
```

Now the "what breaks if korimako goes down?" query simplifies — no property
paths needed:

```sparql
PREFIX hw: <http://example.org/homelab/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT DISTINCT ?svc ?label
FROM <urn:quipu:graph:root>
FROM <urn:quipu:graph:root#inferred>
WHERE {
  ?svc hw:runsOn hw:korimako .
  ?svc rdfs:label ?label .
}
```

This returns both directly-hosted services AND services that transitively
run on korimako via containers, because the reasoner already computed the
transitive closure into the companion inferred graph, which the two `FROM`
clauses compose with ROOT.

### Stay Fresh with Reactive Evaluation

To have derived facts update whenever you add or remove infrastructure, run
the reasoner in a long-lived server. `quipu reason --reactive` only registers an observer for the lifetime of that
one CLI command, and needs a `reactive-reasoner` build. For derived facts that
stay fresh, store the rules with your shapes and run `quipu-server` from a
build with that feature (the `full` feature set includes it). The server
registers the reactive reasoner at startup, and `POST /shapes` swaps the rules
in without a restart. See
[The Rule Builder](rule-builder.md#step-6-go-reactive).

Then when a monitoring agent reports a new container on korimako through the
server, the transitive `runsOn` edges update right after that write commits.

### "What If?" Before You Change

Before decommissioning a host, ask the reasoner what would break:

The `speculate()` callback receives a read-only `&Store`, so it cannot run
`evaluate` (which needs `&mut Store`). Register the reactive reasoner on the
store first (`reactive-reasoner` feature): it re-derives inside the speculative
savepoint, and the callback reads the derived facts with a query that
composes the companion inferred graph (`FROM <urn:quipu:graph:root> FROM
<urn:quipu:graph:root#inferred>`), where derived facts live.

```rust
store.add_observer(std::sync::Arc::new(quipu::ReactiveReasoner::new(ruleset)));
let remaining = store.speculate(&koror_retractions, timestamp, |s| {
    match quipu::sparql::query(s, "SELECT ?svc FROM <urn:quipu:graph:root> FROM <urn:quipu:graph:root#inferred> WHERE { ?svc <http://example.org/homelab/runsOn> <http://example.org/homelab/korimako> }")? {
        quipu::sparql::QueryResult::Select { rows, .. } => Ok(rows.len()),
        _ => unreachable!("SELECT returns rows"),
    }
})?;
println!("Services still on korimako: {remaining}");
```

The store remains unchanged — you see the impact without making the change.
See [The Rule Builder](rule-builder.md) for a complete walkthrough.

## What's Next

- [The Rule Builder](rule-builder.md) — write custom rules step by step
- [Impact Analysis Recipe](../recipes/impact-analysis.md) — more impact patterns
- [SPARQL from Zero](sparql.md) — full SPARQL reference tutorial
- [Knowledge Gardener](knowledge-gardener.md) — maintain ontology quality
