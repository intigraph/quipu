# Triples and the Knowledge Graph

Everything in Quipu is a **triple**: a subject, a predicate, and an object.

```text
<korimako>  <runs>  <traefik>
 subject  predicate  object
```

This triple says "korimako runs traefik." Three triples can encode a complete
service dependency:

```turtle
@prefix hw: <http://example.org/homelab/> .

hw:korimako    a               hw:Host .
hw:korimako    hw:runs         hw:traefik .
hw:traefik  hw:dependsOn    hw:pihole .
```

That's it. No tables to design, no schema migrations. You add facts
incrementally and query them with SPARQL.

## IRIs: Naming Things

Every predicate, and every entity you want to refer to from elsewhere, is
identified by an **IRI** (Internationalized Resource Identifier) — a globally
unique name like a URL. (RDF also allows anonymous blank-node subjects such as
`_:b0`; Quipu stores those with a `_:` label rather than an IRI.)

```text
http://example.org/homelab/korimako
```

Prefixes keep things readable. Instead of writing the full IRI every time:

```turtle
@prefix hw: <http://example.org/homelab/> .

hw:korimako  hw:runs  hw:traefik .
```

`hw:korimako` expands to `http://example.org/homelab/korimako`.

## Objects: References vs Literals

The object of a triple can be either:

- **A reference** to another entity (another IRI)
- **A literal** value (a string, number, boolean, or date)

```turtle
@prefix hw:  <http://example.org/homelab/> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

hw:korimako  hw:runs      hw:traefik .          # reference → another entity
hw:korimako  hw:hostname  "korimako.example" .          # literal → a string
hw:korimako  hw:cpuCores  "4"^^xsd:integer .     # literal → a typed number
```

## How Quipu Stores Triples

Under the hood, Quipu stores triples as **EAVT facts** in SQLite.
Ordinary retractions preserve the assertion, update its closing columns
and append a separate audit row.

| Field | Meaning | Example |
|-------|---------|---------|
| **E** (entity) | The subject | `hw:korimako` |
| **A** (attribute) | The predicate | `hw:runs` |
| **V** (value) | The object | `hw:traefik` |
| **T** (transaction) | When it was written | `tx:42` |

Every fact also carries a **valid-time window** (`valid_from`, `valid_to`),
so you can model when facts were true in the real world — not just when
they were recorded. See [The Temporal Model](temporal-model.md) for details.

## The RDF Data Model

Quipu uses the [RDF](https://www.w3.org/RDF/) data model, which means:

- RDF tools can exchange triples in [supported formats](../architecture/rdf.md). Quipu preserves the datatype and spelling of literals such as `"1.50"^^xsd:decimal`
- You can ingest data in Turtle, N-Triples, JSON-LD, RDF/XML, or TriG
- You query with SPARQL — the standard RDF query language
- You validate with SHACL — the standard RDF constraint language

You don't need to know RDF theory to use Quipu. If you can read
`subject predicate object .` you're ready to go.

## Loading Triples

From a Turtle file:

```bash
quipu knot homelab.ttl --db homelab.db
```

From the REST API:

```bash
curl -s localhost:3030/knot -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "turtle": "@prefix hw: <http://example.org/homelab/> .\nhw:korimako a hw:Host ; hw:hostname \"korimako.example\" ."
  }'
```

From an episode (structured agent input). The episode body carries no
namespace: the server mints IRIs under its configured `[quipu] base_ns` and
refuses the write when none is configured (see
[Configuration](../getting-started/configuration.md)):

```bash
curl -s localhost:3030/episode -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "name": "homelab-inventory",
    "nodes": [
      {"name": "korimako", "type": "Host", "properties": {"hostname": "korimako.example"}},
      {"name": "traefik", "type": "WebApp"}
    ],
    "edges": [
      {"source": "korimako", "target": "traefik", "relation": "runs"}
    ]
  }'
```

## What's Next

- [The Temporal Model](temporal-model.md) — how time-travel works
- [SPARQL from Zero](../tutorials/sparql.md) — querying your triples
- [SHACL Validation](shacl-validation.md) — enforcing structure
