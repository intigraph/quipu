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

## Pattern order in groups with a type

You can write the patterns of a group in any order. This includes a group
with a constant type, such as `?a a ex:Activity`, which matches subclasses
too and so runs as a nested loop instead of a hash join.

Quipu starts at the pattern that matches the fewest facts, then prefers
patterns that share a variable with the rows it already has. It counts at
most 4,096 facts per pattern. Above that it uses a fixed order: a pattern
with a constant subject or object first, then a type, then a whole
predicate. A small class does not displace a constant on another subject,
because its size says nothing about how many rows join to it.

When a type runs after another pattern, one statement tests the subjects of
up to 512 rows. Quipu reads the subclasses once for that step, not once per
row. So a sparse pattern can run before a large class at a low cost. In a named
graph a type matches only the stated class, and each row uses one index probe.
`scripts/bench-type-order.sh` compares the times of several revisions.

Three cases differ:

- A text `FILTER` on a variable of the group, such as `CONTAINS`, keeps the
  written order, because its text index serves only the first pattern.
- A store with attached layers uses the fixed order without counting.
- `COUNT` and `GROUP BY` queries that stream their group keep the written
  order.

Without `ORDER BY`, the order of the result rows is not defined, and `LIMIT`
may return any matching rows.

## Preparing ordered historical pages

A small join or OPTIONAL at a transaction pin can probe incoming edges
when each input row supplies an IRI object and each branch has a fixed
predicate. The SQL leaf still checks the named graph and the assertion
and retraction transactions. Missing bindings, expressions that could
observe substitution and wide inputs retain the ordinary join path.

The ordinary join path evaluates each side once and buckets the rows on the
node columns both sides bind. It uses all of those columns together, so
`VALUES ?type { ex:A ex:B } ?e a ?type` pairs rows on `?e` and `?type`, not on
`?type` alone. A column that some rows leave unbound, as after a `UNION`, is
used only when it leaves fewer pairs to compare. The choice depends on the rows
alone, so every server process does the same work. An
[execution profile](../reference/mcp-tool-index.md) reports the pairs compared
as `join_keyed_pairs` and `join_nested_pairs`.

For repeated pages at one pin, Rust callers can explicitly prepare a
bounded index. For example, given a store, query text and a temporal
context with `as_of_tx` set, the following reads the first three keys.

```rust,ignore
let result = match quipu::sparql::HistoricalPageIndex::prepare(store, text, ctx, 12)? {
    Some(index) => index.page(0, 3)?,
    None => quipu::sparql::query_temporal(store, text, ctx)?,
};
```

Keep the index to request other offsets. The offset and limit apply to
the ordered subquery, leaving the outer response limit intact. The
index covers up to 64 unique IRI keys, optionally with a distinct count
per key and a separate scalar distinct total. Preparation runs the
membership, ordering and aggregate work at the requested snapshot.
It can cost as much as a full scan. The maintained index below serves
a narrower query shape and can follow changes to the pin.

The index borrows one store and retains the original graph scope.
Unsupported algebra returns `None`. Writes invalidate coverage and
out-of-range pages run the ordinary evaluator. Rebuild to regain indexed
reads. Dropping the index releases its memory. No schema change,
backfill or rollback step is required.

## Indexing a pinned HTTP query

By default, the first eligible SELECT with a positive `tx` on each
reader builds a maintained index at that pin. This applies to
`POST /query` and embedded `query_temporal` calls. The first request
pays for membership, ordering and incoming edge scans under its normal
deadline. Both cold latency and memory grow with the data. Later reads
on that connection reuse the index for the same query text (up to
64 KiB, ignoring trailing whitespace) and join budget. A different query
cannot evict the active index. With a read pool, each reader warms
independently.

To choose the query in advance, set `QUIPU_HISTORICAL_PAGE_QUERY` to a
trusted local UTF-8 file containing one SELECT before starting
`quipu-server`. Each reader then attempts the build at the head
transaction during startup and logs its duration. Without a read pool,
the writer holds the index. Each connection retains at most one million
subject and edge rows combined and 128 MiB of key text, plus container
overhead. Transient evaluation can use more.

The supported shape combines a distinct string total with an ordered
subquery selecting up to 64 subject IRIs and a per-target distinct
string count. The named-graph patterns must partition by subject, and
edge lookups must use the source or its alias. The index stores reference
counts for repeated keys. Ascending sort columns must each use a single
type (integer or string). Tied tuples, attachments, unsupported plans,
other query texts and restricted datasets use normal evaluation.

Moving the pin in either direction reads the intervening fact log and
replaces each changed subject's contributions at the requested snapshot.
This work is charged to the read. A missing target count runs that group
normally to preserve OPTIONAL semantics. The outer query still reads
the selected subjects from the original graphs. Authorization, transaction
validation and response limits still apply.

Static exclusion and optional lookup tables allow up to 4,096 rows each
and a shared 4 MiB budget for cells and text. Larger relations use
ordinary evaluation. More than 256 intervening log rows, changes to a
graph used for a cross-subject exclusion, or a failed refresh discard
the index. That request uses ordinary evaluation. The next eligible
request can rebuild. Embedded callers can use
`Store::install_historical_page` to preselect a query and
`Store::historical_page_hits` to inspect use. No migration is needed.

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
| VALUES | Supported | `VALUES ?x { "a" "b" }`, multi-column, `UNDEF` (`src/sparql/values.rs`). Up to 1024 listed subjects are looked up one by one; an IRI the store does not know, or a literal, matches nothing without a scan. This includes a `UNION` beside the list, with `GRAPH <iri>` or `GRAPH ?g` in its branches, when each pattern in each branch has a listed or constant subject; a branch with `FILTER`, `OPTIONAL`, `MINUS` or a path keeps the scan |
| Property paths | Supported | Reverse `^`, Sequence `/`, Alternative `\|`, `*`, `+` (`src/sparql/property_path.rs`) |

### Correlated existence checks

`BIND(EXISTS { ?item ex:source ?source } AS ?hasSource)` binds a boolean
for each item. A missing match gives `false`, and `NOT EXISTS` reverses the
result. The inner pattern uses the current row and active graph, just as in
`FILTER EXISTS`. You can also use these checks in `SELECT` expressions,
`HAVING`, and `ORDER BY`. Read failures, timeouts, and exhausted query budgets
fail the query even inside `COALESCE`.

### One IRI across attached files

Each attached file has its own dictionary, so one IRI can have several ids. A
query uses one id per IRI: the main file's, or else that of the first attached
file that holds the IRI. A term bound by `VALUES`, a join, `OPTIONAL`, `MINUS`
or `EXISTS` therefore matches the rows of every file. This includes the name in
`GRAPH ?g`: a graph that several files hold is one graph, and a triple repeated
in it is one row.

This follows the current dictionaries. If the main file learns an IRI after the
store was opened, the next query uses the new id; the store need not be
reopened. A scan with an unbound subject remembers up to 16,384 of these answers
until it ends. The main file's ids and graph names need no such lookup.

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
attached dictionaries still count once. The count uses the dictionaries visible to
the query. For each IRI it uses the main file's ID if present, otherwise the
first attached file's ID for that IRI. This also applies to routed graph sets.
The query's graph and temporal scope remain in force.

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

`FILTER(?v IN (<a>, <b>))` runs as one bound lookup per IRI, like `VALUES`,
instead of scanning every row and then filtering. This applies when:

- the `IN` is a top-level `&&` condition and lists at most 128 IRIs, with no
  literals or expressions;
- `?v` occurs in the first triple pattern, whose subject is still unbound;
- the conditions before it cannot fail the query (a `REGEX` can, for example).

The complete `FILTER` still judges every row, so the answer is unchanged. Any
other `IN`, and every `NOT IN`, keeps the ordinary scan. Row order without an
`ORDER BY` is unspecified and can differ between the two plans.

Implemented XSD constructors (`string`, `integer`, `decimal`, `float`, `double`,
`boolean` and `dateTime`) are deterministic casts. A selective leading FILTER
using one can drive a BGP before the other properties are hydrated, just as an
equivalent typed-literal bound can. Unknown extension functions and casts with
volatile arguments retain the conservative plan. Invalid casts keep their
existing type-error behavior; this optimization does not change query budgets.

On a store with attached files, an IRI constant in `=`, `!=`, `sameTerm`, `IN`
or `NOT IN` names the same term wherever it is interned: in the local file, in
one attached file or in several. An IRI that no file holds equals nothing.
Two variables compare the same way, and `COUNT` admits the rows `SELECT` returns.

### RDFS Inference

A fixed class in an `rdf:type` pattern expands to its subclasses in the
plain ROOT default graph. Explicit RDFS entailment keeps this expansion
when the composed default includes ROOT. A named graph or a `FROM` dataset
that excludes ROOT does not inherit the ROOT hierarchy.

When earlier patterns already bind the subject, the engine checks class
membership in batches. It splits large subclass lists across statements
to stay within SQLite’s parameter limit. Each matching input row survives
once, in input order, even if several subclasses match.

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
