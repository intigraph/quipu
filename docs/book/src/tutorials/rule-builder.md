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
create a quick test store:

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
reasoner: 1 rules across 1 strata — asserted 3, retracted 0

per-rule contributions:
  runs_on_transitive    3
```

Three new facts were derived. The reasoner found that traefik, grafana,
and prometheus all transitively run on korimako (via webproxy or directly).

Query the derived facts. Derived facts live in the companion inferred graph, so the query composes it
with ROOT explicitly; without the two `FROM` clauses it sees asserted facts only.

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

The transitive `runsOn` edges are now first-class facts — no property paths
needed. Every SPARQL query, every API call, and every agent context lookup
benefits.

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

No property paths, no `dependsOn+` — the transitive closure is already
in the store's companion inferred graph.

## Step 5: Understanding Stratification

Let's look at what happens when you have multiple rules that depend on each
other. Your complete ruleset now has:

1. `depends_on_transitive` — reads and writes `dependsOn`
2. `runs_on_transitive` — reads and writes `runsOn`
3. `affected_by_package` — reads `usesPackage` and `installedIn`, writes
   `affectedByPackage`

The reasoner stratifies these automatically:

- **Stratum 0**: Base facts (`usesPackage`, `installedIn`) — no rules
  produce these, so they're treated as ground truth.
- **Stratum 1**: All three rules. Rules 1 and 2 are self-recursive (they
  read their own output), but there are no cross-rule dependencies, so
  the stratifier groups them together.

The important principle: **positive recursion is fine within a stratum**.
The evaluator runs all rules in a stratum to fixpoint together. What
*isn't* allowed is negation within a cycle. None of these rules use negation,
so stratification is straightforward.

Negation-as-failure is evaluated, with one safety rule: every variable in a
negated atom must already be bound by a positive atom in the same body. This
rule is refused at evaluation time with `unsafe negation: variable not bound by
a positive atom`, because `?other` appears only under `not`:

```turtle
# Refused: ?other is bound by no positive atom
ex:orphan a rule:Rule ;
    rule:id "orphan" ;
    rule:head "orphan(?svc, ?host)" ;
    rule:body "runsOn(?svc, ?host), not dependsOn(?other, ?svc)" .
```

Bind every negated variable positively instead:

```turtle
ex:unproxied a rule:Rule ;
    rule:id "unproxied" ;
    rule:head "unproxied(?svc, ?host)" ;
    rule:body "runsOn(?svc, ?host), not proxiedOn(?svc, ?host)" .
```

The stratifier places `unproxied` in a higher stratum than any rule that
derives `proxiedOn`, so the negation only reads a "finished" relation.

## Step 6: Go Reactive

Running `quipu reason` manually is fine for batch processing, but in a
live system you want derived facts to update automatically when base facts
change.

Reactive evaluation lives in a long-running process, not in a CLI call.
`quipu reason --reactive` (which needs a build with the `reactive-reasoner`
feature, and is refused otherwise) registers an observer only on the store
handle of that one command. The observer is gone when the command exits, so a
later `quipu knot` in another process is **not** re-derived.

For a live system, run the server from a build with the `reactive-reasoner`
feature (the `full` feature set includes it). At startup the server registers a
reactive reasoner over the rules stored with your shapes. A `POST /shapes` load
then swaps the ruleset without a restart:

```bash
quipu shapes load lab-rules my-rules.ttl --db lab.db   # store the rules
quipu-server --db lab.db                              # registers the reasoner
```

Every write that goes through that server (REST, MCP, episodes) then triggers
re-derivation of the affected rules. Add a new dependency through it:

```bash
curl -s localhost:3030/knot -H 'content-type: application/json' -d '{
  "turtle": "@prefix hw: <http://example.org/homelab/> . hw:grafana hw:dependsOn hw:traefik ."
}'
```

The reactive reasoner:

1. Sees that `dependsOn` changed
2. Finds `depends_on_transitive` uses `dependsOn` in its body
3. Re-evaluates that rule
4. Derives new transitive edges (grafana now transitively depends on
   pihole, via traefik)

The derived facts are written by the observer after the triggering write
commits, with `source = "reasoner:<rule-id>"`.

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

From the Rust API:

```rust
use quipu::reasoner::parse_rules;
use quipu::store::{Datum, Store};
use quipu::types::{Op, Value};

let mut store = Store::open("lab.db")?;
let ruleset = parse_rules(&std::fs::read_to_string("my-rules.ttl")?, None)?;

// Hypothetical: retract all runsOn edges to korimako
let koror_id = store.lookup("http://example.org/homelab/korimako")?.unwrap();
let runs_on_id = store.lookup("http://example.org/homelab/runsOn")?.unwrap();

let retractions: Vec<Datum> = store
    .current_facts()?
    .iter()
    .filter(|f| f.attribute == runs_on_id && f.value == Value::Ref(koror_id))
    .map(|f| Datum {
        entity: f.entity,
        attribute: f.attribute,
        value: f.value.clone(),
        valid_from: "2026-04-04T00:00:00Z".into(),
        valid_to: None,
        op: Op::Retract,
    })
    .collect();

// Ask "what if?". The callback gets a read-only `&Store`, so it cannot call
// `evaluate` (which needs `&mut Store`). Register the reactive reasoner first
// (requires the `reactive-reasoner` feature): it re-derives inside the
// speculative savepoint, and the callback reads the result.
store.add_observer(std::sync::Arc::new(quipu::ReactiveReasoner::new(ruleset)));
let still_on_korimako = store.speculate(&retractions, "2026-04-04T00:00:00Z", |s| {
    match quipu::sparql::query(s,
        "SELECT ?svc FROM <urn:quipu:graph:root> FROM <urn:quipu:graph:root#inferred> \
         WHERE { ?svc <http://example.org/homelab/runsOn> \
         <http://example.org/homelab/korimako> }")? {
        quipu::sparql::QueryResult::Select { rows, .. } => Ok(rows.len()),
        _ => unreachable!("SELECT returns rows"),
    }
})?;

println!("If korimako went down: {still_on_korimako} services would still run on it");
```

The store is **unchanged** after `speculate()` returns. The hypothetical
facts, and anything the observer derived from them, were applied inside a
SQLite savepoint and rolled back.

This is ideal for:

- **Pre-change impact assessment**: "What breaks if I decommission this host?"
- **Capacity planning**: "What if I move these containers to a new host?"
- **Incident simulation**: "What's the blast radius of this failure?"

## Step 8: Debugging Rules

### Common Errors and Fixes

**"head variable ?z is not bound in the body"**

Every variable in the head must appear in at least one positive body atom.
If your head mentions `?z`, make sure `?z` appears in a body atom (not
just under negation).

```turtle
# Bad: ?host not in body
rule:head "runsOn(?svc, ?host)" ;
rule:body "service(?svc)" .

# Good: ?host bound by second body atom
rule:head "runsOn(?svc, ?host)" ;
rule:body "service(?svc), assignedTo(?svc, ?host)" .
```

**Historical errors you will no longer see** (lifted 2026-08-27,
quipu-923): `"two-atom body must share exactly one variable"` and `"body
with more than 2 atoms"`. Bodies of any length now compile to a join
pipeline — `p(?a, ?b), q(?b, ?c), r(?c, ?d)` works directly, atoms may
share zero, one, or both variables, and `not q(?x, ?y)` applies stratified
negation. Decomposing a long body into intermediate predicates (the old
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
