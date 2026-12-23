# The Rule Builder

> "I don't want to write the same SPARQL property path in every query.
> I want the graph to *know* that traefik transitively runs on korimako."

You have a knowledge graph full of infrastructure facts. You've been writing
SPARQL queries with `dependsOn+` and `runsOn+` property paths to chase
transitive chains, and it works — but every query re-derives the same
relationships from scratch. You want the graph to materialise those
relationships once, keep them current, and let you query them directly.

This tutorial walks you through writing Datalog rules, running the reasoner,
enabling reactive evaluation, and asking counterfactual "what if?" questions.

## Prerequisites

You need a Quipu store with some infrastructure data. If you followed
[The Homelab Operator](homelab-operator.md), you already have one. If not,
create a quick test store. `quipu knot` reads a Turtle file (it does not
read standard input), so write the file first:

```bash
cat > lab.ttl <<'EOF'
@prefix hw: <http://example.org/homelab/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

hw:korimako a hw:Host ;
    rdfs:label "korimako" .

hw:webproxy a hw:Container ;
    rdfs:label "webproxy" ;
    hw:runsOn hw:korimako .

hw:traefik a hw:WebApp ;
    rdfs:label "traefik" ;
    hw:runsOn hw:webproxy ;
    hw:dependsOn hw:pihole .

hw:pihole a hw:Service ;
    rdfs:label "pihole" ;
    hw:runsOn hw:korimako .

hw:grafana a hw:WebApp ;
    rdfs:label "grafana" ;
    hw:runsOn hw:webproxy ;
    hw:dependsOn hw:prometheus .

hw:prometheus a hw:Service ;
    rdfs:label "prometheus" ;
    hw:runsOn hw:korimako ;
    hw:dependsOn hw:postgres .

hw:postgres a hw:Database ;
    rdfs:label "postgres" ;
    hw:runsOn hw:korimako .
EOF
quipu knot lab.ttl --db lab.db
```

## Step 1: Your First Rule — Transitive `runsOn`

Traefik runs on webproxy, and webproxy runs on korimako. You want to
materialise the fact that traefik runs on korimako without writing a property
path query every time.

Create `my-rules.ttl`:

```turtle
@prefix rule: <http://quipu.local/rule#> .
@prefix ex:   <http://example.org/rules/> .

ex:homelab a rule:RuleSet ;
    rule:defaultPrefix "http://example.org/homelab/" .

ex:runs_on_transitive a rule:Rule ;
    rule:id "runs_on_transitive" ;
    rule:head "runsOn(?svc, ?host)" ;
    rule:body "runsOn(?svc, ?mid), runsOn(?mid, ?host)" .
```

Let's unpack this:

- **`rule:RuleSet`** with `rule:defaultPrefix` tells the parser that bare
  names like `runsOn` expand to `http://example.org/homelab/runsOn`.
- **`rule:id`** is the provenance tag — every derived fact will carry
  `source = "reasoner:runs_on_transitive"` so you know where it came from.
- **`rule:head`** is what gets derived: `runsOn(?svc, ?host)`.
- **`rule:body`** is the condition: if `?svc` runs on `?mid`, and `?mid`
  runs on `?host`, then `?svc` runs on `?host`.

The shared variable `?mid` is the join key — it's the container in the
middle of the chain.

## Step 2: Run the Reasoner

```bash
quipu reason --rules my-rules.ttl --db lab.db
```

Output:

```text
reasoner: 1 rules across 1 strata — asserted 2, retracted 0

per-rule contributions:
  runs_on_transitive    2
```

Two new facts were derived: traefik and grafana run on korimako via
webproxy. Prometheus, pihole and postgres already run on korimako directly,
so nothing new is derived for them.

Derived facts are not written beside the base facts. They go to the ROOT
graph's **companion inferred graph**, `<urn:quipu:graph:root#inferred>`, so a
plain query over the default graph does not see them. Compose the base graph
and its companion explicitly:

```bash
quipu read "PREFIX hw: <http://example.org/homelab/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?svc ?host
FROM <urn:quipu:graph:root>
FROM <urn:quipu:graph:root#inferred>
WHERE {
  ?svc hw:runsOn ?host .
  ?host a hw:Host .
  ?svc rdfs:label ?label .
}" --db lab.db
```

This returns six services. Drop the two `FROM` lines and you get four: the
direct edges only. With the companion composed, the transitive `runsOn`
edges are ordinary facts to query, with no property paths. The labels and
types come from the base graph; the derived edges come from the companion.

## Step 3: Add a Join Rule — Cross-Predicate Derivation

A single-predicate transitive closure is useful, but the real power is
joining across predicates. Add a second rule that derives "this service
is affected by this host going down":

```turtle
ex:affected_by_host a rule:Rule ;
    rule:id "affected_by_host" ;
    rule:head "affectedByHost(?svc, ?host)" ;
    rule:body "runsOn(?svc, ?container), runsOn(?container, ?host)" .
```

Wait — that's the same rule as `runs_on_transitive`. Let's do something
more interesting. Suppose you also track package dependencies:

```bash
cat > packages.ttl <<'EOF'
@prefix hw: <http://example.org/homelab/> .

hw:nginx_pkg a hw:Package ;
    hw:installedIn hw:webproxy .

hw:traefik hw:usesPackage hw:nginx_pkg .
EOF
quipu knot packages.ttl --db lab.db
```

Now add a rule that derives "service S is affected by package P":

```turtle
ex:affected_by_package a rule:Rule ;
    rule:id "affected_by_package" ;
    rule:head "affectedByPackage(?svc, ?pkg)" ;
    rule:body "usesPackage(?svc, ?pkg), installedIn(?pkg, ?container)" .
```

This joins across `usesPackage` and `installedIn` via the shared variable
`?pkg`. The head projects the service and package, dropping the container
(which was only needed for the join condition).

Add both rules to `my-rules.ttl` and run again:

```bash
quipu reason --rules my-rules.ttl --db lab.db
```

## Step 4: Transitive Dependencies

The most common pattern is transitive closure over `dependsOn`. Add:

```turtle
ex:depends_on_transitive a rule:Rule ;
    rule:id "depends_on_transitive" ;
    rule:head "dependsOn(?a, ?c)" ;
    rule:body "dependsOn(?a, ?b), dependsOn(?b, ?c)" .
```

This rule is **positively recursive** — it reads and writes the same
predicate (`dependsOn`). The reasoner handles this correctly: it keeps
applying the rule until no new facts are derived (fixpoint), using
semi-naive evaluation to avoid redundant work.

After running the reasoner, you can find the full transitive blast radius
of any service with a simple flat query:

```bash
quipu read "PREFIX hw: <http://example.org/homelab/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?affected ?label
FROM <urn:quipu:graph:root>
FROM <urn:quipu:graph:root#inferred>
WHERE {
  ?affected hw:dependsOn <http://example.org/homelab/postgres> .
  ?affected rdfs:label ?label .
}" --db lab.db
```

This returns prometheus (a direct dependency) and grafana (derived through
prometheus). No property paths, no `dependsOn+`: the transitive closure is
already in the store's companion graph.

## Step 5: Understanding Stratification

Let's look at what happens when you have multiple rules that depend on each
other. Your complete ruleset now has:

1. `depends_on_transitive` — reads and writes `dependsOn`
2. `runs_on_transitive` — reads and writes `runsOn`
3. `affected_by_package` — reads `usesPackage` and `installedIn`, writes
   `affectedByPackage`

The reasoner stratifies these automatically. It builds a dependency graph
from body predicates to head predicates and evaluates each strongly
connected group in dependency order. Predicates that no rule produces
(`usesPackage`, `installedIn`) are base facts. The run reports:

```text
reasoner: 3 rules across 3 strata — asserted 1, retracted 0
```

Each head predicate is its own group here, because no rule reads another
rule's head. Rules 1 and 2 are self-recursive (they read their own output).

The important principle: **positive recursion is fine within a stratum**.
The evaluator runs the rules in a stratum to fixpoint. What *isn't*
allowed is negation within a cycle. None of these rules use negation, so
stratification is straightforward.

Negation (`not`) is evaluated, with two restrictions the evaluator
enforces. Every atom is binary, `predicate(?a, ?b)`, and every variable in
a negated atom must also appear in a positive atom of the same body. For
example, "services nobody depends on, and the hosts they run on" needs a
positive helper so the negated atom is fully bound:

```turtle
# Helper: ?svc has at least one dependent (written as a self-pair).
ex:has_dependent a rule:Rule ;
    rule:id "has_dependent" ;
    rule:head "hasDependent(?svc, ?svc)" ;
    rule:body "dependsOn(?other, ?svc)" .

# Both variables of the negated atom are bound by runsOn(?svc, ?host).
ex:unused_service a rule:Rule ;
    rule:id "unused_service" ;
    rule:head "unusedOn(?svc, ?host)" ;
    rule:body "runsOn(?svc, ?host), not hasDependent(?svc, ?svc)" .
```

Writing the negation directly as `not dependsOn(?other, ?svc)` is refused
with `unsafe negation: variable not bound by a positive atom`, because
`?other` appears nowhere else. A one-argument head such as `orphan(?svc)` is
refused as `non-binary head atom`.

The stratifier places `unused_service` above `has_dependent`, and
`has_dependent` above `depends_on_transitive`, so the negation reads the
complete `dependsOn` relation, derived transitive edges included. This is
stratification at work: it ensures negation only reads "finished"
relations.

## Step 6: Go Reactive

Running `quipu reason` manually is fine for batch processing, but in a
live system you want derived facts to update automatically when base facts
change.

Reactive evaluation is an **observer registered on an open store**. It
re-derives inside the process that registered it, on every later
`transact()` made through that same store handle. That makes where you
register it matter.

### The CLI flag is process-local

```bash
quipu reason --reactive --rules my-rules.ttl --db lab.db
```

This evaluates the rules, registers an observer on the store it opened,
prints `reactive observer registered`, and then exits, taking the observer
with it. A later `quipu knot` is a separate process with no observer, so
its writes do **not** re-derive anything. Builds without the
`reactive-reasoner` feature refuse the flag; the default `full` build
includes it.

### A long-lived server keeps derivations fresh

`quipu-server` registers a reactive reasoner at startup from the rules stored
in the shapes table, and loading rules through `/shapes` swaps them in
live. Store the rule file under a name, then write through the server:

```bash
quipu shapes load homelab-rules my-rules.ttl --db lab.db
quipu-server --db lab.db --bind 127.0.0.1:3030
```

Add a new dependency through the server, for example with `POST /knot`:

```bash
curl -s localhost:3030/knot -X POST \
  -H "Content-Type: application/json" \
  -d '{"turtle": "@prefix hw: <http://example.org/homelab/> . hw:grafana hw:dependsOn hw:traefik ."}'
```

The server's reactive reasoner:

1. Sees that `dependsOn` changed
2. Finds `depends_on_transitive` uses `dependsOn` in its body
3. Re-evaluates that rule, to a fixpoint because it is recursive
4. Derives new transitive edges (grafana now transitively depends on
   pihole, via traefik)

A recursive rule, or a group of rules that feed each other, reaches the same
closure here as `quipu reason` would, at any depth. When two rules derive the
same fact, it stays until neither rule supports it.

The derived facts are written as part of the same request, so when the
response returns a composed `FROM … FROM …#inferred` query already sees
them.

Without a server, rerun the reasoner after each batch of CLI writes:

```bash
cat > grafana-dep.ttl <<'EOF'
@prefix hw: <http://example.org/homelab/> .
hw:grafana hw:dependsOn hw:traefik .
EOF
quipu knot grafana-dep.ttl --db lab.db
quipu reason --rules my-rules.ttl --db lab.db
```

The rerun reports `depends_on_transitive  1`: the new grafana → pihole edge.

### How the Reactive Reasoner Avoids Loops

When the reactive reasoner writes derived facts, those writes are also
transactions. To prevent infinite recursion, the observer checks the
`source` field of every incoming transaction. If it starts with
`"reasoner:"`, the observer skips it. This is simple, correct, and
zero-cost.

## Step 7: Ask "What If?" with Speculate

The most powerful feature of the reasoner is counterfactual reasoning.
Instead of actually removing a host from your graph, you can ask "what
would happen if I removed it?" and get a precise answer.

`Store::speculate` applies hypothetical datums inside a SQLite savepoint,
calls your closure with a **read-only** `&Store`, and always rolls back.
The closure cannot run `evaluate` (that needs `&mut Store`), so you get
derived facts into the hypothetical state by registering a reactive observer
first: the hypothetical write is an ordinary `transact()`, which fires it.
From the Rust API:

```rust
use std::sync::Arc;

use quipu::reasoner::{evaluate, parse_rules};
use quipu::{Datum, Op, ReactiveReasoner, Store, Value};

let mut store = Store::open("lab.db")?;
let ruleset = parse_rules(&std::fs::read_to_string("my-rules.ttl")?, None)?;
let now = "2026-04-04T00:00:00Z";

// Bring the companion graph up to date, then keep it current in this process.
evaluate(&mut store, &ruleset, now)?;
store.add_observer(Arc::new(ReactiveReasoner::new(ruleset)));

// Hypothetical: retract every asserted runsOn edge into korimako.
let korimako = store.lookup("http://example.org/homelab/korimako")?.unwrap();
let runs_on = store.lookup("http://example.org/homelab/runsOn")?.unwrap();
let retractions: Vec<Datum> = store
    .current_facts()?
    .iter()
    .filter(|f| f.attribute == runs_on && f.value == Value::Ref(korimako))
    .map(|f| Datum {
        entity: f.entity,
        attribute: f.attribute,
        value: f.value.clone(),
        valid_from: now.into(),
        valid_to: None,
        op: Op::Retract,
    })
    .collect();

// Base facts plus the companion graph that holds derivations.
let on_korimako = "PREFIX hw: <http://example.org/homelab/>
    SELECT DISTINCT ?svc
    FROM <urn:quipu:graph:root> FROM <urn:quipu:graph:root#inferred>
    WHERE { ?svc hw:runsOn hw:korimako }";

let before = quipu::sparql_query(&store, on_korimako)?.rows().len();
// Ask "what if?": the closure reads the hypothetical state.
let during = store.speculate(&retractions, now, |s| {
    Ok(quipu::sparql_query(s, on_korimako)?.rows().len())
})?;

println!("services on korimako: {before} now, {during} if korimako went down");
```

The store is **unchanged** after `speculate()` returns. The hypothetical
facts were applied inside a SQLite savepoint and rolled back, together with
anything the observer derived from them. The repository test
`tests/book_tutorial_examples.rs` runs this example; on the sample data it
reports four services now and none in the hypothetical.

This is ideal for:

- **Pre-change impact assessment**: "What breaks if I decommission this host?"
- **Capacity planning**: "What if I move these containers to a new host?"
- **Incident simulation**: "What's the blast radius of this failure?"

## Step 8: Debugging Rules

### Common Errors and Fixes

**"rule "r" head variable ?host is not bound in the body"**

Every variable in the head must appear in at least one positive body atom.
If your head mentions `?host`, make sure `?host` appears in a positive body
atom, not just under negation.

**"uses unsupported feature: unsafe negation: variable not bound by a
positive atom"** and **"non-binary head atom"**

See Step 5: atoms take exactly two arguments, and a negated atom's
variables must all be bound by positive atoms.

```turtle
# Bad: ?host not in body
rule:head "runsOn(?svc, ?host)" ;
rule:body "dependsOn(?svc, ?x)" .

# Good: ?host bound by the second body atom
rule:head "runsOn(?svc, ?host)" ;
rule:body "dependsOn(?svc, ?x), assignedTo(?svc, ?host)" .
```

**Historical errors you will no longer see** (lifted 2026-08-27,
quipu-923): `"two-atom body must share exactly one variable"` and `"body
with more than 2 atoms"`. Bodies of any length now compile to a join
pipeline — `p(?a, ?b), q(?b, ?c), r(?c, ?d)` works directly, atoms may
share zero, one, or both variables, and `not q(?x, ?y)` applies stratified
negation when `?x` and `?y` are bound by positive atoms. Decomposing a long body into intermediate predicates (the old
workaround) still works and remains useful when an intermediate relation is
worth naming or reusing.

**"rule set is not stratifiable: negation cycle through \[...\]"**

Your rules have a cycle through negation. Rule A negates something rule B
produces, and rule B negates something rule A produces. The fix is to
restructure so negation only flows in one direction (from higher strata
to lower ones).

### Inspecting Derived Facts

Derived facts live in the companion inferred graph (quipu-0b6), so select it
— or compose it with the base — explicitly:

```bash
quipu read "SELECT ?e ?a ?v FROM <urn:quipu:graph:root#inferred> WHERE { ?e ?a ?v }" \
  --db lab.db
```

To re-run the reasoner and see what changed:

```bash
quipu reason --rules my-rules.ttl --db lab.db
```

If the report shows `asserted 0, retracted 0`, the derived facts are
already up to date — nothing changed since the last run.

## Your Complete Ruleset

Here's the full `my-rules.ttl` from this tutorial:

```turtle
@prefix rule: <http://quipu.local/rule#> .
@prefix ex:   <http://example.org/rules/> .

ex:homelab a rule:RuleSet ;
    rule:defaultPrefix "http://example.org/homelab/" .

# Transitive dependency closure
ex:depends_on_transitive a rule:Rule ;
    rule:id "depends_on_transitive" ;
    rule:head "dependsOn(?a, ?c)" ;
    rule:body "dependsOn(?a, ?b), dependsOn(?b, ?c)" .

# Transitive runsOn closure
ex:runs_on_transitive a rule:Rule ;
    rule:id "runs_on_transitive" ;
    rule:head "runsOn(?svc, ?host)" ;
    rule:body "runsOn(?svc, ?mid), runsOn(?mid, ?host)" .

# Package impact: which services are affected by a package?
ex:affected_by_package a rule:Rule ;
    rule:id "affected_by_package" ;
    rule:head "affectedByPackage(?svc, ?pkg)" ;
    rule:body "usesPackage(?svc, ?pkg), installedIn(?pkg, ?container)" .
```

## What's Next

- [The Reasoner](../concepts/reasoning.md) — how it works under the hood
- [Reasoner Reference](../reference/reasoner.md) — complete rule syntax and API
- [Impact Analysis](../recipes/impact-analysis.md) — more patterns for blast radius queries
- [The Homelab Operator](homelab-operator.md) — model your infrastructure from scratch
