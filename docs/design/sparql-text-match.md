# Ranked text matching in SPARQL

## Predicate contract

Use `PREFIX quipu: <urn:quipu:>` and the virtual predicate
`?s quipu:textMatch "query"`. An optional `?s quipu:textScore ?score` in the
same basic graph pattern exposes the keyword score (larger is better).
There must be one text match per basic graph pattern; its subject is a variable
or an IRI and its object is a constant string. Separate groups can express
multiple searches. A score predicate without its matching subject is refused.

This follows the property-function precedent of
[Apache Jena's `text:query`](https://jena.apache.org/documentation/query/text-query):
the predicate produces bindings rather than reading asserted triples. Unlike
Jena's list-valued arguments, two ordinary triples keep the syntax within
SPARQL 1.1 and make the score optional without interpreting RDF collections.
These reserved predicates are executable extensions, not stored vocabulary.

## Evaluation and boundaries

Lower text matches to an inline ranked relation before ordinary algebra
optimizations. This prevents a stored-fact shortcut from interpreting the
virtual predicate as an absent assertion. Join graph patterns against that
relation without limiting candidates before the join. Use the same keyword
index and score as keyword `/search`, with the active graph IDs, never the
search endpoint's independently configured default dataset. ROOT, `FROM`,
`FROM NAMED`, constant and variable `GRAPH` retain their query semantics.
Authorization continues to govern the query dataset and endpoint access.

The relation is bounded by the query materialization budget. Refuse incomplete
keyword rankings or an oversized relation rather than silently losing rows.
Time-travel by transaction and attached databases are initially refused:
the keyword index cannot establish their complete snapshot semantics.
Valid-time searches use the existing keyword implementation.
Execution runs under the SPARQL deadline and SQLite progress handler; it must
not install a nested search handler that clears the enclosing query's handler.

The simple match relation starts in keyword rank order. SPARQL does not promise
solution ordering without `ORDER BY`; request `ORDER BY DESC(?score) ?s` when
ordering must survive other operators. Compare with `/search` using
`mode: "keyword"`, the same explicit graph and sufficient result limit.

## Reserved syntax validation

Validate the whole parsed query before evaluating any branch, including
expression-owned EXISTS patterns. Reject reserved IRIs as values or expression
constants, and reject SERVICE containing text patterns. This prevents indirect
predicate bindings from silently becoming ordinary stored-fact scans.

Property paths over reserved predicates are unsupported. Inspect both algebra
paths and source syntax: the SPARQL parser rewrites inverse and simple sequence
paths into triples, losing the distinction needed by an algebra-only check.
Resolve candidate path operands with the same parser and query prologue so BASE,
prefix aliases and IRI escapes retain their normal meaning. Skip string literals,
comments and IRI bodies when recognizing operators. Validate before query
execution so an empty GRAPH, OPTIONAL, MINUS or EXISTS cannot hide an error.
