# OWL Ontology Layer

Quipu implements a subset of OWL 2 RL and RDFS. The table below lists the
supported axioms. Ontologies define class hierarchies, property characteristics, and constraints
that Quipu uses to materialize inferred facts and, because
`owl.validate_on_write` defaults to `true`, enforces at write time.

## Loading an Ontology

Ontologies are OWL axioms expressed in Turtle format. Load one via the CLI or
MCP tool:

```bash
quipu ontology load aegis-ontology ontology.ttl --db quipu.db
```

Or via the MCP `quipu_load_ontology` tool:

```json
{
  "action": "load",
  "name": "aegis-ontology",
  "turtle": "@prefix ex: <http://example.org/> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> . ex:Dog rdfs:subClassOf ex:Animal .",
  "timestamp": "2026-04-13T00:00:00Z"
}
```

By default, both load paths perform three steps.

1. Parses the Turtle and extracts OWL/RDFS axioms
2. Persists the ontology in SQLite (like SHACL shapes)
3. Materializes entailments into the fact log

To run a fresh pass over all loaded ontologies after adding data,
call the same tool with `{"action": "materialize", "timestamp": "2026-04-13T00:01:00Z"}`.

## Supported Axioms

| Axiom | Effect |
|---|---|
| `rdfs:subClassOf` | Transitive closure: instances of a subclass are also instances of all superclasses |
| `owl:disjointWith` | Write-time validation (on by default): rejects an entity typed with two disjoint classes |
| `rdfs:subPropertyOf` | Materialization: a fact under a subproperty is restated under every superproperty (transitive) |
| `owl:inverseOf` | Materialization: `(a P b)` produces `(b Q a)` |
| `owl:FunctionalProperty` | Write-time validation (on by default): a later value supersedes the current one; two competing values in one batch are rejected |
| `owl:SymmetricProperty` | Materialization: `(a P b)` produces `(b P a)` |
| `owl:equivalentClass` | Materialization: instances of A become instances of B and vice versa |
| `owl:TransitiveProperty` | Materialization: full closure — `(a P b)`, `(b P c)` produce `(a P c)`, chained to fixpoint |
| `owl:equivalentProperty` | Materialization: facts under either property are restated under the other |
| `rdfs:domain` / `rdfs:range` | Materialization: infers type from property usage |
| `owl:sameAs` | Materialization: identity closure (symmetric + transitive), and every fact about one individual is restated about its co-referents. **Subjects and objects only — predicates are not rewritten.** See below |

> `owl:TransitiveProperty` and `owl:equivalentProperty` were parsed and counted
> but **not materialized** before 2026-08-27 — the same silently-dropped shape
> `rdfs:subPropertyOf` had before aegis-qfncf. Loading one reported success and
> derived nothing.

### `owl:sameAs`: identity comes from your DATA, not from the ontology

Every other axiom in the table is read from the ontology document you load.
`owl:sameAs` is **not** — it is read from the graph itself, because identity
between individuals is asserted as ordinary data (the `quipu align` verbs and
`/knot` both write it). You do not declare `owl:sameAs` in an ontology; you
assert it about two things, and materialization picks it up:

```turtle
@prefix ex: <http://example.org/> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .

ex:dolt owl:sameAs ex:doltLan .
ex:dolt ex:hosts   ex:beads .
```

After materialization `ex:doltLan ex:hosts ex:beads` is entailed, and the
identity itself is closed both ways and through chains: with `a sameAs b` and
`b sameAs c`, facts about `a` reach `c`.

> ⚠️ **Predicates are not rewritten.** If you assert `owl:sameAs` between two
> PROPERTIES, the identity itself is closed, but facts are **not** restated
> under the co-referent property — `ex:box ex:hosts ex:svc` with
> `ex:hosts owl:sameAs ex:runs` does **not** entail `ex:box ex:runs ex:svc`.
> This is OWL 2 RL's `eq-rep-p`, and it is not implemented: the rule language
> (`reasoner/ast.rs`) can only put variables in argument position, so a rule
> quantifying over the predicate is not expressible. Use `owl:equivalentProperty`
> instead, which IS materialized and is the right axiom for saying two
> properties mean the same thing. Tracked as the named gap on aegis-yro9m.

## Materialization

A full OWL pass reads ROOT and its companion. Unlike
[graph-scoped Datalog evaluation](../reference/reasoner.md#evaluation),
it takes no premise graph argument.

Materialized facts are written with `source = "owl:materialize"` into ROOT's
**companion inferred graph** (`urn:quipu:graph:root#inferred`, quipu-0b6) —
quarantined by placement, composed back in with
`FROM <urn:quipu:graph:root> FROM <urn:quipu:graph:root#inferred>`. When an
ontology changes, derived facts can be re-materialized.

Materialization runs to **fixpoint across axiom families**: a type introduced
by `rdfs:range` feeds the subclass closure of the next pass, and passes repeat
until one derives nothing new. Each pass derives only facts not already present,
so re-running
materialization at fixpoint is a no-op and the report counts stay honest.

The default `full` build includes both `owl` and `reactive-reasoner`.
On a writable server, the following default setting enables the OWL observer
independently of the Datalog rules in the shapes table.

```toml
[quipu.owl]
reactive_materialize = true
```

With an ontology loaded, relevant writes can extend the closure. The
observer seeds the next pass with assertions from the write. Retracting
a premise alone does not withdraw its old OWL conclusions. Setting
`reactive_materialize = false` disables the observer and leaves explicit
materialization available.

For example, save this hierarchy as `ontology.ttl`.

```turtle
# ontology (quipu ontology load)
@prefix ex:   <http://example.org/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix owl:  <http://www.w3.org/2002/07/owl#> .

ex:Dog    a owl:Class ; rdfs:subClassOf ex:Mammal .
ex:Mammal a owl:Class ; rdfs:subClassOf ex:Animal .
ex:Animal a owl:Class .
```

Assert the following data in ROOT, then run the CLI load command above
to materialize the hierarchy over that data.

```turtle
# data, asserted in ROOT
@prefix ex: <http://example.org/> .

ex:fido a ex:Dog .
```

After materialization this returns true:

```sparql
ASK FROM <urn:quipu:graph:root> FROM <urn:quipu:graph:root#inferred>
{ <http://example.org/fido> a <http://example.org/Animal> }
```

The materialized `ex:fido a ex:Animal` lives in the companion, not beside its
premises. A plain `ASK` over ROOT does not read the companion. It can still
return true, though, through a different mechanism: if the `rdfs:subClassOf`
triples are also asserted as ROOT data, query-time RDFS type expansion
answers a constant `?s a <Class>` pattern over ROOT from that hierarchy. So
with only the single data triple above and the hierarchy confined to the
ontology, the plain `ASK` returns false.

## Write-Time Validation

Two OWL constraints are enforced at write time by default when built with the
`owl` feature. Set `owl.validate_on_write = false` only for an explicitly
informal deployment. Before adopting new axioms, measure the existing graph:
turning an incompatible declaration into live policy can reject future writes
that touch historical drift.

**Disjoint classes**: If `ex:Person owl:disjointWith ex:Robot`, then an entity
cannot be typed as both. Attempting to assert `ex:alice a ex:Robot` when
`ex:alice a ex:Person` already exists returns a structured error and the write
is rolled back.

**Functional properties**: If `ex:ssn a owl:FunctionalProperty`, an entity can
have at most one current value. A later value supersedes the earlier one while
preserving history; two competing values in one batch are rejected because the
write provides no ordering.

Both reject the whole transaction: the constraint runs inside the write's
savepoint, so a violating batch commits nothing. Violations are reported
together rather than one per round-trip.

Constraints are evaluated against the **union of all loaded ontologies**, and a
`load` or `remove` through `POST /ontology` takes effect on the next write.

## Feature Flag

OWL support is behind the `owl` feature flag. It is part of the `full`
feature set, which is a default feature, so a default build includes it. Only
a build made with `--no-default-features` needs it named explicitly:

```bash
cargo build --lib --no-default-features --features owl
cargo build --bin quipu --no-default-features --features shacl,owl
```

The CLI binary requires `shacl`. The library can use `owl` independently.
