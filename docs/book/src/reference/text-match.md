# Ranked text matching in SPARQL

Use the keyword index inside a graph query with `quipu:textMatch`:

```sparql
PREFIX quipu: <urn:quipu:>
PREFIX schema: <https://schema.org/>
SELECT ?s ?score ?category WHERE {
  GRAPH <https://example.org/sources/library> {
    ?s quipu:textMatch "public library" ;
       quipu:textScore ?score ;
       schema:category ?category .
  }
}
ORDER BY DESC(?score) ?s
```

`textMatch` produces entity bindings using the same literal terms, quoted
phrases and BM25 scores as `/search` with `mode: "keyword"`. Larger scores
rank first. `textScore` is optional; it must share the match subject within
the same basic graph pattern. There is one match per basic graph pattern;
use separate groups for multiple searches. The subject can also be a fixed
IRI. Query text must be a constant plain string, and the score a distinct
variable. These reserved predicates execute a search rather than read facts.

The [exact name rule](rest-api.md#exact-names) of `/search` does not apply here.
When the query is the name of a node, `/search` puts that node first and can
raise its score. `textMatch` keeps the BM25 order and score.

The active SPARQL dataset determines scope: no graph clause searches ROOT;
`FROM` replaces that default, and `GRAPH` searches the selected named graph.
`GRAPH ?g` and `FROM NAMED` retain their normal dataset restrictions. Search
configuration defaults do not broaden the SPARQL dataset. Read access is
governed by the normal query endpoint and dataset authorization.

Enable `[quipu.search] keyword = true` and complete lexical backfill before
using this extension. Matching needs no embedding provider. The relation
starts in keyword rank order; use `ORDER BY DESC(?score)` for explicit ordering
after joins and other operators. `LIMIT` applies after graph joins, so a
lower-ranked entity can still qualify when higher-ranked entities fail them.

The request deadline and intermediate-row budget apply to search and joins.
An incomplete ranking or oversized candidate relation returns an error rather
than silently discarding possible solutions. Transaction snapshots and
attached stores are currently refused because the keyword index cannot
establish complete snapshot semantics for them. Valid-time filtering uses the
existing keyword search semantics.

Use the reserved IRIs only as constant predicates. Property paths over either
`textMatch` or `textScore` (including inverse, sequence, alternative, repetition
and negated paths) return a typed invalid-value error before evaluation, even in
an empty graph or an unvisited branch. Binding either reserved IRI through
`VALUES`, `BIND` or an expression is also refused; variable predicates do not
invoke the text index. Ordinary property paths over other predicates still work.
`SERVICE` containing text predicates is unsupported and refused, including
`SERVICE SILENT`. A `CONSTRUCT` template that uses either reserved IRI as a
predicate is refused as an invalid value, even when the `WHERE` clause matches
nothing.

Direct text patterns work in `OPTIONAL`, `MINUS` and correlated `EXISTS` /
`NOT EXISTS` bodies, with the same graph scope and budgets as direct joins.
