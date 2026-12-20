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

When an agent discovers new infrastructure, it can push episodes. An
episode names things rather than spelling out IRIs, so Quipu mints every
node, type and bare relation IRI under the store's **base namespace**. Quipu
has no default namespace: a write without one is refused. To land in the
`hw:` vocabulary used above, mint under `http://example.org/homelab/`.

Save the episode as `discovery.json`:

```json
{
  "name": "prometheus-discovery-2026-04-04",
  "source": "prometheus-sd",
  "nodes": [
    {"name": "redis", "type": "Service", "description": "Cache layer"},
    {"name": "yap", "type": "Host",
     "properties": {"hostname": "yap.example", "cpuCores": 4}}
  ],
  "edges": [
    {"source": "redis", "target": "yap", "relation": "runsOn"},
    {"source": "nginx", "target": "redis", "relation": "dependsOn"}
  ]
}
```

```bash
quipu episode discovery.json --base-ns http://example.org/homelab/ --db homelab.db
```

`yap` carries `cpuCores` because the `HostShape` loaded in Step 4 requires
it; without it the whole episode is refused with a SHACL violation and
nothing is written. A JSON integer becomes an `xsd:integer` literal, which
is what the shape asks for.

A monitoring agent usually posts the same JSON to a running server instead:

```bash
curl -s localhost:3030/episode -X POST \
  -H "Content-Type: application/json" \
  -d @discovery.json
```

Over HTTP the namespace comes from the server's configuration, so set
`base_ns = "http://example.org/homelab/"` under `[quipu]` (see
[Configuration](../getting-started/configuration.md)) before starting
`quipu-server` on `homelab.db`.

The episode creates entities and relationships in a single transaction,
with provenance tracking back to the discovery agent: an activity node
`hw:episode_prometheus-discovery-2026-04-04` with
`prov:wasAssociatedWith "prometheus-sd"`, linked from each node by
`prov:wasGeneratedBy`.

## Step 6: Time-Travel After Changes

After adding redis, query what the graph looked like before:

```bash
quipu read "PREFIX hw: <http://example.org/homelab/>
SELECT ?svc WHERE { ?svc a hw:Service }" --db homelab.db --tx 1
```

Transaction 1 (the `knot` in Step 1) only had the original six services;
subclass expansion counts the `WebApp` and `Database` instances as
services. The current state includes redis.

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

Derived facts are written to the ROOT graph's companion inferred graph,
`<urn:quipu:graph:root#inferred>`, not beside the base facts. Compose the
two explicitly, and the "what breaks if korimako goes down?" query needs no
property paths:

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

This returns directly-hosted services and, once you model containers (a
service `runsOn` a container that `runsOn` a host), the services that run on
korimako through them. On the sample data from Steps 1 and 5 the reasoner
reports `asserted 0`: every `runsOn` edge is direct and no `dependsOn` chain
is longer than one hop, so there is nothing to derive yet. Without the
`FROM` lines the query reads the base graph only and misses every derived
edge.

### Stay Fresh with Reactive Evaluation

Reactive evaluation requires the `reactive-reasoner` feature, included in
the `full` build.

Reactive evaluation is an observer on an open store, so it only helps a
long-lived process. `quipu reason --reactive` registers the observer and
then exits, so later CLI writes in another process do not re-derive
anything. For a live homelab, load the rules into the store and write
through `quipu-server`, which registers a reactive reasoner over the stored
rules at startup:

```bash
quipu shapes load infra-rules infra-rules.ttl --db homelab.db
quipu-server --db homelab.db --bind 127.0.0.1:3030
```

Now when a monitoring agent posts a new container on korimako to the
server, the transitive `runsOn` edges are re-derived as part of that write.
If you write with the CLI instead, rerun `quipu reason --rules
infra-rules.ttl --db homelab.db` after each batch.

### "What If?" Before You Change

Before decommissioning a host, ask the reasoner what would break:

```rust
// With a ReactiveReasoner observer registered on `store` (see the Rule
// Builder), the hypothetical retraction re-derives inside the savepoint.
// The closure gets a read-only &Store, so it queries rather than evaluates.
let remaining = store.speculate(&korimako_retractions, timestamp, |s| {
    Ok(quipu::sparql_query(s, on_korimako)?.rows().len())
})?;
println!("Decommissioning korimako would leave {remaining} services on it");
```

The store remains unchanged — you see the impact without making the change.
See [The Rule Builder](rule-builder.md#step-7-ask-what-if-with-speculate)
for the complete, tested example.

## What's Next

- [The Rule Builder](rule-builder.md) — write custom rules step by step
- [Impact Analysis Recipe](../recipes/impact-analysis.md) — more impact patterns
- [SPARQL from Zero](sparql.md) — full SPARQL reference tutorial
- [Knowledge Gardener](knowledge-gardener.md) — maintain ontology quality
