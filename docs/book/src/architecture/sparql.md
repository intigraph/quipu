# SPARQL Engine

> **Implementation status (2026-07-23, kelly):** ✅ **Implemented** (code is AHEAD of
> this doc). SELECT/ASK/CONSTRUCT/DESCRIBE, BGP/JOIN/UNION/OPTIONAL/FILTER/BIND,
> DISTINCT/ORDER/LIMIT/GROUP/HAVING, aggregates (COUNT/SUM/AVG/MIN/MAX/SAMPLE/
> GROUP_CONCAT), FILTER builtins, RDFS subclass inference, and bitemporal current-state
> filtering are all live (`src/sparql/`). Note the doc UNDER-claims: it marks
> "Property paths: Planned," but they are fully implemented in
> `src/sparql/property_path.rs` (Reverse/Sequence/Alternative/ZeroOrMore/OneOrMore) —
> the table row below is now corrected.

Quipu evaluates SPARQL against the SQLite fact log. Eligible joins can
use the [in-memory read model](read-model.md) for current facts in one graph.

## How It Works

1. **Parse**: SPARQL string -> AST via [spargebra](https://crates.io/crates/spargebra)
2. **Evaluate**: Walk the AST and choose eligible read paths for each operation
3. **Return**: Variable bindings as `Bindings` rows: a `HashMap<String, Value>` keyed by
   variable name, with quipu's own hasher (`BindingsHasher`). Build rows with
   `Bindings::default()` or `Bindings::from_iter`; iteration order is unspecified.

A query keeps its SQLite reads in one read transaction, including separate
aggregate or UNION arms. A concurrent writer can commit, but later operators
in that query keep the snapshot established by its first read. A later query
can see the committed changes. Success and errors release a transaction owned
by the query; a caller-owned transaction keeps its original lifetime.

Attached databases retain file-local snapshots established when each file is
first read. This does not establish a global commit order across files or
relax the existing restrictions on time travel with attachments.

```rust
use quipu::store::Store;
use quipu::sparql;

let result = sparql::query(&store,
    "SELECT ?name WHERE { ?s <http://example.org/name> ?name }"
).unwrap();

for row in result.rows() {
    println!("{:?}", row.get("name"));
}
```

## Query Forms

| Form | Description | Example |
|------|-------------|---------|
| SELECT | Return variable bindings | `SELECT ?s ?p ?o WHERE { ?s ?p ?o }` |
| ASK | Boolean existence check | `PREFIX ex: <http://example.org/> ASK { ?s a ex:Person }` |
| CONSTRUCT | Build new triples | `PREFIX ex: <http://example.org/> CONSTRUCT { ?s a ex:Result } WHERE { ?s a ex:Person }` |
| DESCRIBE | Return all facts about an entity | `DESCRIBE <http://example.org/alice>` |

## Supported Features

The following tables show query fragments. The `...` marks omitted patterns,
and `ex:` stands for `http://example.org/`.

### Graph Patterns

| Pattern | Status | Example |
|---------|--------|---------|
| Basic Graph Pattern (BGP) | Supported | `?s ?p ?o` |
| JOIN | Supported | Multiple BGP patterns |
| UNION | Supported | `{ ... } UNION { ... }` |
| FILTER | Supported | `FILTER(?age > 30)` |
| OPTIONAL (LeftJoin) | Supported | `OPTIONAL { ?s ex:email ?e }` |
| PROJECT | Supported | `SELECT ?name` |
| DISTINCT / REDUCED | Supported | `SELECT DISTINCT ?type` |
| LIMIT / OFFSET | Supported | `LIMIT 10 OFFSET 5` |
| ORDER BY | Supported | `ORDER BY DESC(?age)` |
| GROUP BY | Supported | `GROUP BY ?type` |
| HAVING | Supported | `HAVING(COUNT(?s) > 2)` |
| EXTEND (BIND) | Supported | Computed variables |
| VALUES | Supported | `VALUES ?x { "a" "b" }`, multi-column, `UNDEF` (`src/sparql/values.rs`) |
| Property paths | Supported | Reverse `^`, Sequence `/`, Alternative `\|`, `*`, `+` (`src/sparql/property_path.rs`) |

### Aggregates

| Function | Example |
|----------|---------|
| COUNT | `SELECT (COUNT(?s) AS ?n) WHERE { ... }` |
| SUM | `SELECT (SUM(?age) AS ?total) ...` |
| AVG | `SELECT (AVG(?age) AS ?mean) ...` |
| MIN / MAX | `SELECT (MIN(?age) AS ?youngest) ...` |

An ungrouped, non-distinct `COUNT(*)` or `COUNT` of a bound variable over
one triple pattern can use a scalar SQL count. This avoids retaining a binding
for every matching triple. Composed stores canonicalize subject, predicate and
reference-object aliases before counting, so duplicate assertions across
attached dictionaries still count once. The query's graph and temporal scope
remain in force.

During the scalar statement, file mappings are disabled and an oversized main
page-cache budget is reduced to 8 MiB. Each provider's mapping policy and the
main cache policy are restored afterward, including on errors. Smaller cache
budgets are preserved. Query deadlines still apply; unsupported aggregate
forms and joins retain their existing complexity limits.

### FILTER Expressions

| Expression | Example |
|-----------|---------|
| Equality | `?name = "Alice"` |
| Comparison | `?age > 30`, `?age <= 50` |
| AND / OR / NOT | `?age > 20 && ?age < 40` |
| BOUND | `BOUND(?name)` |
| Regex | `regex(?name, "Ali")` |
| CONTAINS | `CONTAINS(STR(?s), "traefik")` |
| LCASE / STR | `LCASE(STR(?name))` |
| isIRI | `FILTER(isIRI(?o))` |
| IN / NOT IN | `FILTER(?name IN ("Alice", "Bob"))` |

Implemented XSD constructors (`string`, `integer`, `decimal`, `float`, `double`,
`boolean` and `dateTime`) are deterministic casts. A selective leading FILTER
using one can drive a BGP before the other properties are hydrated, just as an
equivalent typed-literal bound can. Unknown extension functions and casts with
volatile arguments retain the conservative plan. Invalid casts keep their
existing type-error behavior; this optimization does not change query budgets.

### RDFS Inference

A fixed class in an `rdf:type` pattern expands to its subclasses in the
plain ROOT default graph. Explicit RDFS entailment keeps this expansion
when the composed default includes ROOT. A named graph or a `FROM` dataset
that excludes ROOT does not inherit the ROOT hierarchy.

Load these triples into ROOT:

```turtle
@prefix ex: <http://example.org/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:Engineer rdfs:subClassOf ex:Person .
ex:alice a ex:Engineer .
```

The query returns `ex:alice` through transitive subclass reasoning:

```sparql
PREFIX ex: <http://example.org/>
SELECT ?s WHERE { ?s a ex:Person }
```

## Temporal Awareness

The SPARQL engine automatically filters to current state
(`op = 1 AND valid_to IS NULL`). Time-travel is supported via the
`unravel` command:

```bash
# See the world as it was at a specific transaction
quipu unravel --tx 5 --db my.db

# See the world as it was at a specific time
quipu unravel --valid-at "2026-03-15T00:00:00Z" --db my.db
```

Via the MCP tool:

```json
{
  "tool": "quipu_query",
  "input": {
    "query": "SELECT ?s ?p ?o WHERE { ?s ?p ?o }",
    "valid_at": "2026-03-15T00:00:00Z"
  }
}
```
