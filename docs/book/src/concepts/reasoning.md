# The Reasoner

Raw facts tell you what *is*. The reasoner tells you what *follows*.

Quipu's reasoner is a stratified Datalog engine that reads the EAVT fact log,
applies rules, and writes derived facts into the store. Derived facts are
**quarantined by placement** (quipu-0b6, 2026-08-27): they live in the premise
graph's *companion inferred graph* — `<graph>#inferred`, with ROOT's at
`urn:quipu:graph:root#inferred` — never beside the facts they were derived
from. A plain query sees asserted facts only; a query that wants the closure
composes it explicitly:

```sparql
ASK FROM <urn:quipu:graph:root> FROM <urn:quipu:graph:root#inferred>
    { <http://example.org/traefik> <http://example.org/runsOn>
      <http://example.org/korimako> }
```

(Use absolute IRIs, or declare a `PREFIX` for prefixed names. The IRIs here
are illustrative.)

Within the companion, derived facts behave like any other fact — SPARQL,
SHACL, time travel all work — their `source` tag traces to the rule that
produced them, and the graph itself carries
`<https://w3id.org/intigraph/camayoc/core/ns#sourceKind> "inferred"` and
a `quipu:derivedAsOfTx` freshness note (the premise-side transaction head the
closure last reflected). The `#inferred` suffix is **reserved**: external
writes to a companion are refused, so entailments cannot be forged by hand.
Stores tagged before the w3id rename carry the former spelling
`<http://aegis.gastown.local/ontology/sourceKind>`; Quipu still reads that
tag and never rewrites it, so a reader that checks the companion's tag
should accept both spellings.
Pre-regime stores move their legacy-placed derivations across with
`quipu db migrate-inferred`.

## Why Derive Facts?

Consider a homelab with containers running on hosts. You've recorded:

```text
traefik  runsOn  webproxy
webproxy runsOn  korimako
```

A human reads this and concludes "traefik transitively runs on korimako." But
SPARQL doesn't know that unless you either:

1. **Query-time**: write a property path (`runsOn+`) every time you ask
2. **Write-time**: materialise the transitive closure once and query it directly

Option 1 works for simple cases. But as your graph grows — services depending
on packages, packages installed in containers, containers running on hosts —
the property paths get unwieldy, slow, and duplicated across queries. Option 2
is what the reasoner does: derive the facts once, keep them fresh, and let
every query benefit.

## Rules as Horn Clauses

A rule says "if these conditions hold, then this fact is true":

```text
runsOn(?svc, ?host) :- runsOn(?svc, ?container), runsOn(?container, ?host).
```

Read this as: "if service S runs on container C, and container C runs on
host H, then service S runs on host H." The part before `:-` is the **head**
(what gets derived). The parts after are the **body** (what must already be
true).

Rules in Quipu are written in Turtle files using a simple vocabulary:

```turtle
@prefix ex: <http://example.org/> .
@prefix rule: <http://quipu.local/rule#> .

ex:runs_on_transitive a rule:Rule ;
    rule:prefix "http://example.org/" ;
    rule:id "runs_on_transitive" ;
    rule:head "runsOn(?svc, ?host)" ;
    rule:body "runsOn(?svc, ?container), runsOn(?container, ?host)" .
```

The head and body are string literals that the reasoner parses. Bare predicate
names like `runsOn` are expanded using a configurable prefix, so you don't
need to write full IRIs inside the rule strings.

## Stratification: Layered Evaluation

When rules depend on each other, the reasoner needs to evaluate them in the
right order. This is called **stratification**.

Consider two rules:

```text
dependsOn(?a, ?c)  :- dependsOn(?a, ?b), dependsOn(?b, ?c).
affects(?pkg, ?svc) :- installedIn(?pkg, ?c), runsService(?c, ?svc).
```

The first rule is self-recursive — it reads and writes `dependsOn`. The
second reads `installedIn` and `runsService` (which no rule produces) and
writes `affects`. These rules are independent and could run in either order.

The stratifier builds a dependency graph between predicates and groups rules
into **strata** (layers):

- **Stratum 0**: Base facts — predicates that appear only in rule bodies
  (`installedIn`, `runsService`). No rules to evaluate here.
- **Stratum 1**: Rules that only depend on base facts (`affects`).
- **Stratum 2**: Rules that depend on stratum 1 results.
- And so on.

Rules within the same stratum can be positively recursive (like transitive
`dependsOn`). The evaluator handles this with **semi-naive iteration**: it
keeps applying the rule until no new facts are derived, using only the
newly-derived facts from the previous round to avoid redundant work.

What the stratifier *won't* allow is a **negation cycle** — rule A negates
a predicate that rule B produces, and rule B negates something rule A
produces. This would make evaluation non-deterministic, so the reasoner
rejects it during stratification with an error naming the offending predicates.

## The Evaluation Cycle

Each time the reasoner runs, it performs a full **re-derive-and-diff**:

1. **Stratify** the ruleset (this is cheap — just graph analysis)
2. **Load** the current world: read all relevant facts from the store
3. **Evaluate** each stratum in order, running rules to fixpoint
4. **Diff** each rule's new derivations against its old ones
5. **Write** asserts for new facts, retracts for stale ones

The diff lets the reasoner retract conclusions that no longer follow from
the current premises. A second run with unchanged inputs should produce
no new assertions or retractions.

Every derived fact is written through `Store::transact_to_graph()` into the
premise graph's companion, one transaction per rule, with actor `reasoner`
and a source tag like `reasoner:depends_on_transitive` on that transaction.
You can always tell which rule produced a fact and when.

## Reactive Evaluation

The default Cargo feature `full` includes `reactive-reasoner`. To keep
derivations current, a long-lived store needs a registered observer and
loaded rules. A writable `quipu serve` registers the observer and reads rules
from the shapes table. Library callers [register it themselves](../reference/reasoner.md#reactive-evaluation).
The CLI runs once. Even with `quipu reason --reactive`, its observer lasts
only until the command exits.

When a transaction lands, the reactive reasoner:

1. Checks which predicates changed
2. Finds the rules whose bodies reference those predicates
3. Follows the dependency chain to find transitively affected rules
4. Re-evaluates only the affected strata
5. Writes any new asserts or retracts

This means derived facts stay fresh without explicit invocation. Add a new
`runsOn` edge, and the transitive closure updates right after the write
commits. It is not the same atomic boundary: the observer runs after commit,
and each affected rule's derivations are written in their own transaction. A
reader can briefly see the new edge before its closure, and a failed
derivation does not roll back the write that triggered it.

A change of the rules counts too. When a server loads a rule set, a new or
changed rule derives from the facts already stored; when one is removed, what
only it derived is withdrawn. See
[`POST /shapes`](../reference/rest-api.md#post-shapes).

The reactive reasoner is smart enough to skip its own output — when it sees
a transaction with `source = "reasoner:..."`, it doesn't re-trigger. This
prevents infinite loops.

## Speculate: "What If?" Queries

Sometimes you want to explore hypothetical changes without committing them.
The `speculate()` API does exactly this:

```rust
let answer = store.speculate(&hypothetical_datums, timestamp, |view| {
    quipu::sparql::query(view, "
        ASK FROM <urn:quipu:graph:root> FROM <urn:quipu:graph:root#inferred>
        { <http://example.org/traefik> <http://example.org/runsOn>
          <http://example.org/korimako> }
    ")
})?;
```

This asks whether the path still holds after a hypothetical ROOT write.
The query includes the companion so it can see the transitive edge.
A call to `view.current_facts()` would read only ROOT.

The closure gets a read-only `&Store`, so it cannot call `evaluate` (which
needs `&mut Store`). Re-derivation inside the fork comes from a registered
reactive reasoner, which fires on the hypothetical write like any other
commit. See the [Reasoner Reference](../reference/reasoner.md#speculate).

Under the hood, `speculate()` opens a SQLite savepoint, applies the
hypothetical facts, runs your closure, then rolls back. The store is never
modified. This lets you answer questions like:

- "What would change if I remove this package from this container?"
- "If korimako goes down, which derived dependencies break?"
- "What's the blast radius of upgrading this library?"

## Provenance: Tracing Derived Facts

Every derived fact traces back to its source through its transaction:

| Field | Example | Where it lives |
|-------|---------|----------------|
| `source` | `reasoner:depends_on_transitive` | the transaction |
| `actor` | `reasoner` | the transaction |
| `valid_from` | `2026-04-04T12:00:00Z` (the evaluation timestamp) | the fact |

SPARQL cannot filter on `source`: no pattern binds it, so a
`FILTER(STRSTARTS(STR(?source), "reasoner:"))` over an unbound variable
matches nothing. To list derived facts, read the companion graph, which
also contains bookkeeping such as freshness metadata:

```sparql
SELECT ?entity ?attr ?value
FROM <urn:quipu:graph:root#inferred>
WHERE { ?entity ?attr ?value }
```

To attribute a fact to its rule, use `quipu explain` / `POST /explain`, or
join the fact's `tx` to the transaction log (`GET /transactions`), which
carries `source` and `actor`. A Rust `Fact` carries `tx` but no `source`.

## The datafrog Engine

Under the hood, evaluation is powered by [datafrog](https://crates.io/crates/datafrog),
a ~1500-line Rust crate used by the Rust compiler itself for borrow checking.
It implements semi-naive evaluation with no runtime dependencies, no services
to manage, and no allocation overhead worth measuring at homelab scale.

You never interact with datafrog directly — it's an implementation detail.
The reasoner compiles your Horn clause rules into datafrog join plans and
runs them inside `while iteration.changed()` loops.

## What's Next

- [The Rule Builder](../tutorials/rule-builder.md) — write your first rules
- [Reasoner Reference](../reference/reasoner.md) — rule syntax, CLI, API, errors
- [Impact Analysis](../recipes/impact-analysis.md) — put the reasoner to work
