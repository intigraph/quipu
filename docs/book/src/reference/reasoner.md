# Reasoner Reference

Complete reference for the Quipu reasoner: rule syntax, CLI, Rust API, error
catalogue, and current limitations.

> **Placement (quipu-0b6, 2026-08-27).** Derivations are written to the
> premise graph's companion inferred graph (`<graph>#inferred`; ROOT's is
> `urn:quipu:graph:root#inferred`), never beside their premises. Premises are
> read from the graph *plus* its companion, so closure feeds further
> derivation. Compose reads with `FROM <urn:quipu:graph:root> FROM
> <urn:quipu:graph:root#inferred>`; migrate a pre-regime store with
> `quipu db migrate-inferred`.

## Reactive graph scope

Each committed transaction carries its authoritative graph in the observer
`Delta`. Reactive rules read that graph and its companion inferred graph;
derivations and withdrawals stay in that companion. A multi-graph batch
notifies each graph separately. A change in one project cannot update the
same rule's derivations in another project or in ROOT.

An engine write to a companion inferred graph belongs to its original premise
graph's closure. It re-evaluates rules over that premise and the same companion,
including changes introduced or withdrawn by OWL. It does not create a second
inferred plane or reinterpret ordinary companion derivations as promoted facts.

Loading a rule into a server also derives from the facts already there, and
removing one withdraws what only it derived; see
[`POST /shapes`](rest-api.md#post-shapes).

This applies only when the reactive reasoner is enabled and its rules are
loaded. Explicit `evaluate_in_graph` remains available for a reconciliation
or backfill; it is not a substitute for current reactive evaluation.

## Rule Syntax

Rules are written in standard Turtle files using the `rule:` vocabulary. The
reasoner reads any resource typed `rule:Rule` and ignores everything else, so
rules can live alongside SHACL shapes in the same file.

### Namespace

```turtle
@prefix rule: <http://quipu.local/rule#> .
```

| Property | Type | Required | Description |
|----------|------|----------|-------------|
| `a rule:Rule` | type | yes | Marks this resource as a rule |
| `rule:id` | string | no | Stable identifier used in provenance (`source = "reasoner:<id>"`). If omitted, the rule's subject IRI is used. Set it explicitly so provenance survives a subject rename |
| `rule:head` | string | yes | Head atom: `predicate(?var1, ?var2)` |
| `rule:body` | string | yes | Body atoms: `p(?x, ?y), q(?y, ?z)` |
| `rule:prefix` | string | no | Per-rule IRI prefix for bare predicate names |

### RuleSet Container

An optional `rule:RuleSet` resource sets defaults for all rules in the file:

```turtle
@prefix ex: <http://example.org/> .
@prefix rule: <http://quipu.local/rule#> .

ex:my_rules a rule:RuleSet ;
    rule:defaultPrefix "http://aegis.gastown.local/ontology/" .
```

| Property | Type | Description |
|----------|------|-------------|
| `a rule:RuleSet` | type | Marks this resource as a ruleset |
| `rule:defaultPrefix` | string | Default IRI prefix for all rules in this file |

### Prefix Resolution Order

When the reasoner encounters a bare predicate name like `dependsOn` inside a
head or body string, it resolves the full IRI using this precedence:

1. **Per-rule** `rule:prefix` property (highest priority)
2. **Ruleset** `rule:defaultPrefix` property
3. **Caller-selected fallback** (lowest priority): the configured store namespace
   for CLI/server calls, or the explicit library argument.

Without a non-empty prefix, bare predicates and named IRI terms refuse; fully
qualified rules remain valid. The parser never guesses a namespace. Existing
per-rule and ruleset declarations still take precedence; no store namespace is
changed by parsing or evaluating rules.

### Atoms and Terms

An atom is `predicate(arg1, arg2)`. Arguments can be:

| Term | Syntax | Example | Notes |
|------|--------|---------|-------|
| Variable | `?name` | `?svc` | Bound by body atoms, projected into head |
| Bare name | `name` | `dependsOn` | Expanded with prefix resolution |
| Full IRI | `<http://...>` | `<http://ex.org/p>` | Used as-is, no expansion |
| String | `"value"` | `"active"` | Parsed, but no rule with one can run (`string constant in head atom` / `body atom`) |

A variable or bare name cannot contain whitespace, quotes, brackets or commas.
A function call such as `count(?y)` is refused as one: rules have no
aggregates.

### Body Syntax

Body atoms are comma-separated. Whitespace is flexible:

```text
dependsOn(?a, ?b), dependsOn(?b, ?c)
```

Negation uses the `not` keyword:

```text
reachable(?x, ?y), not blocked(?x, ?y)
```

Every atom, negated or not, is binary. A unary `not blocked(?y)` is parsed
but refused as a `non-binary body atom`. To test a one-place
property, store it as a binary predicate, for example a reflexive
`blocked(?y, ?y)`.

Negation is **stratified negation-as-failure** (since 2026-08-27,
quipu-923): a negated atom filters out rows matching the predicate's tuples
from lower strata. Every variable in a negated atom must be bound by a
positive atom (unsafe negation is rejected), and NAF is evaluated over the
graph's materialized state — an open-world caveat to keep in mind when a
predicate is only partially recorded.

### Supported Rule Shapes

Since 2026-08-27 (quipu-923) rules compile to a general left-deep join
pipeline, so the old 1-atom/2-atom shape caps are gone:

- **Any number of body atoms** — each further positive atom joins into the
  accumulated bindings on the tuple of its shared variables.

  ```turtle
  rule:head "path3(?a, ?d)" ;
  rule:body "edge(?a, ?b), edge(?b, ?c), edge(?c, ?d)" .
  ```

- **Any number of shared variables** between atoms — including zero (a
  cross join) and both columns (an intersection).
- **Repeated variables within an atom** — `p(?x, ?x)` is an equality
  selection over reflexive tuples.
- **Constants in body atoms** — a selection. An un-interned constant in a
  *positive* atom makes the rule unsatisfiable (derives nothing) rather than
  erroring. In a *negated* atom it can never match, so the negation is
  vacuously true and filters nothing.
- **Stratified negation** — `not q(?x, ?y)` antijoins against the negated
  predicate's lower-stratum tuples.

Constraints that remain:

- Head and body atoms must have exactly 2 arguments (binary predicates)
- At least one positive body atom
- Every head variable and every negated-atom variable must be bound by a
  positive atom
- No string literals in atoms (facts are reference triples)

### Complete Example

```turtle
@prefix rule:  <http://quipu.local/rule#> .
@prefix ex:    <http://aegis.gastown.local/rules/> .
@prefix aegis: <http://aegis.gastown.local/ontology/> .

ex:aegis a rule:RuleSet ;
    rule:defaultPrefix "http://aegis.gastown.local/ontology/" .

# Transitive dependency closure (positive recursion)
ex:depends_on_transitive a rule:Rule ;
    rule:id "depends_on_transitive" ;
    rule:head "depends_on(?a, ?c)" ;
    rule:body "depends_on(?a, ?b), depends_on(?b, ?c)" .

# Host-level runs_on closure
ex:runs_on_transitive a rule:Rule ;
    rule:id "runs_on_transitive" ;
    rule:head "runs_on(?svc, ?host)" ;
    rule:body "runs_on(?svc, ?container), runs_on(?container, ?host)" .
```

### Safety Checks

`quipu shapes load`, `POST /shapes` and an accepted shape proposal refuse a
shape set with a rule that cannot run, before storing it. They check everything
on this page, including the [constraints on rule shapes](#supported-rule-shapes)
and negation cycles with the rules already stored.

The parser itself enforces these safety properties:

- **Range restriction**: every variable in the head must appear in at least
  one positive body atom. A head variable that only appears under negation
  is rejected.
- **Non-empty body**: rules with empty bodies are rejected.
- **Valid syntax**: malformed head or body strings produce errors that name
  the specific rule and the parse location.

---

## CLI: `quipu reason`

Run the reasoner against a store.

```bash
quipu reason [--rules <file.ttl>] [--reactive] [--db <path>]
```

### Flags

| Flag | Default | Description |
|------|---------|-------------|
| `--rules <file>` | `shapes/aegis-rules.ttl` | Path to Turtle file containing rules |
| `--reactive` | off | Register a `ReactiveReasoner` observer after evaluation (requires the `reactive-reasoner` feature, which the default build includes) |
| `--db <path>` | config default | Store database path |

### Output

This sample run evaluates two rules.

```text
reasoner: 2 rules across 1 strata — asserted 5, retracted 0

per-rule contributions:
  depends_on_transitive    3
  runs_on_transitive       2
```

The report shows:

- Total rules and strata evaluated
- Aggregate asserted/retracted counts
- Per-rule breakdown of new assertions

### Examples

Run with the default aegis rules:

```bash
quipu reason --db homelab.db
```

Run with custom rules:

```bash
quipu reason --rules my-rules.ttl --db homelab.db
```

`--reactive` registers an observer on the CLI's own store handle, and that
handle is dropped when the command exits. It keeps nothing fresh after
`quipu reason` returns. For continuous derivation, run `quipu serve`: a
writable server registers the reactive reasoner at startup, using the rules
loaded in its shapes table (see [Reactive Evaluation](#reactive-evaluation)).

---

## Rust API

### Parsing

```rust
use quipu::reasoner::{parse_rules, RuleSet};

let turtle = std::fs::read_to_string("rules.ttl")?;
let ruleset: RuleSet = parse_rules(&turtle, Some("http://my.org/"))?;
```

Pass `None` if the rules supply their own prefixes or use full IRIs.

`RuleSet` contains:

- `rules: Vec<Rule>` — rules ordered by subject IRI (the parser collects
  triples into a sorted map), not by their order in the Turtle source
- `default_prefix: String` — resolved default prefix

`parse_rules` stops at the first bad rule. `check_rules` takes the same
arguments and returns `Checked { ruleset, rejected }`: the rules that can run,
and each other one with its error.

### Evaluation

With the `ruleset` above, run a one-time evaluation on ROOT. The caller
needs a mutable store and can use `Result<(), Box<dyn std::error::Error>>`
to propagate both store and reasoner errors with `?`.

```rust
use quipu::reasoner::{evaluate, EvalReport};
use quipu::store::Store;

let mut store = Store::open("homelab.db")?;
let report: EvalReport = evaluate(&mut store, &ruleset, "2026-04-04T12:00:00Z")?;

println!("asserted: {}, retracted: {}", report.asserted, report.retracted);
for (rule_id, count) in &report.per_rule {
    println!("  {}: {}", rule_id, count);
}
```

For a named premise graph, use
`evaluate_in_graph(&mut store, &ruleset, timestamp, graph_id)` with its
registered graph ID. Both calls write to the selected graph's companion.

`EvalReport` fields:

| Field | Type | Description |
|-------|------|-------------|
| `asserted` | `usize` | Total new derived facts |
| `retracted` | `usize` | Total retracted derived facts |
| `strata_run` | `usize` | Number of non-empty strata executed |
| `per_rule` | `Vec<(String, usize)>` | Per-rule assertion counts |

### Historical edition evaluation (native library)

The native library exposes a separate historical path. The `timestamp` argument
of `evaluate` stamps a current evaluation; it does not select historical
premises or a historical rule edition. The file-based CLI above keeps its
existing behavior. No historical CLI flags are provided by this library API.

Use the following sequence for an independently retained raw SQLite artifact:

1. Verify a detached `SignedHistoryAttestation` with
   `history_attestation::verify_history_attestation`. The caller supplies a
   trusted `HistoryCoverageGrant`, including the external policy revision,
   reviewed evidence bytes and digest, issuer key, exact artifact digest,
   source lineage, catalogue and premise graphs, and both coverage intervals.
   A key or completeness assertion supplied by the manifest itself is not
   authority. Missing, expired, ambiguous or mismatched evidence refuses.
2. Call `raw_history::admit_raw_history` with those verified terms, the exact
   retained bytes (at most 256 MiB), a `RawHistoryRequest { valid_at, as_of_tx }`,
   configuration,
   the caller's policy store, and the actual admission time. It verifies the
   digest, SQLite integrity, lineage, real transaction boundaries and graph
   registration, and refuses attachments and active frozen providers. The
   reader owns a private immutable copy; it does not snapshot a live service.
   ROOT is explicitly `urn:quipu:graph:root`, reserved graph zero; an unknown
   named graph never falls back to ROOT.
3. Call `governed::evaluate_governed_history(&source, ruleset_iri)`. Catalogue
   membership is read at the transaction cut, then the edition is selected
   independently by its valid-time applicability. Premises are read from the
   admitted premise graph at both pins. Current inferred companions and
   current shape sets do not participate. Evaluation occurs in isolation
   without writing derivations into the retained source.

`GovernedHistoricalAnswer` returns the selected edition identity, executable
Turtle digest and applicability interval, the exact signed source terms,
transaction cut, original admission time and sorted derived IRI tuples. It is
an illustrative model answer, not a legal judgment or a captured derivation
proof. Rule parsing alone does not establish that a vocabulary is loaded or
that primary text supports the model.

The selector refuses absent, overlapping, malformed or digest-mismatched
editions. Its bounded profile permits at most 64 editions, 4,096 catalogue
triples and 1 MiB of catalogue text; execution permits at most 64 uniquely
identified rules. Premise evaluation permits at most 10,000 tuples and 64
predicates. A smaller positive configured SPARQL output ceiling remains in
force, with a reserved sentinel row: reaching the ceiling is a capacity
refusal, not a truncated successful answer. Zero means no configured output
ceiling, while these profile bounds still apply. Query deadlines and join
budgets remain enforced for premise extraction. The same absolute deadline
also covers derivation. Historical derivation streams one binding at a time,
refuses before inserting a sentinel-sized derived relation, and shares one
candidate-work budget across rules, strata and fixed-point rounds (at most
1,000,000 candidate steps, reduced by a smaller positive caller row cap or
configured join cap). It admits at most 64 body atoms per rule. Capacity or
deadline exhaustion refuses the whole answer; it never returns a successful
partial closure. This bounded historical evaluator does not change the legacy
file evaluator.

A matching artifact digest, store ID or known transaction cannot prove
history completeness. That authority must come from the independently
reviewed coverage grant, including pre-window facts needed by the catalogue
and premises. This API supplies no producer certificate, issuer registration,
live schema activation or automatic trust-policy loader. Preserve UNKNOWN
when those prerequisites are unavailable. Retaining an old receipt does not
extend its admission validity.

### Bounded standards mapping

This profile makes a conceptual mapping to
[LegalRuleML 1.0, sections 4.3.1, 4.3.5 and 4.4](https://docs.oasis-open.org/legalruleml/legalruleml-core-spec/v1.0/os/legalruleml-core-spec-v1.0-os.html).
LegalRuleML separates legal entry, efficacy and applicability and supports
source associations and temporal parameters for parts of rules. Here, one
immutable executable edition has one applicability interval and separately
linked primary sources. That interval is not its assertion time, execution
time, event time, legal entry or efficacy. This is not LegalRuleML XML
interchange or a conformance claim.

The catalogue reuses DCMI `isVersionOf` and `source`, PROV `value`, SPDX checksum
terms and [OWL-Time](https://www.w3.org/TR/owl-time/) interval/instant
relationships. Half-open applicability intervals, whole-second UTC and exact
executable-byte SHA256 are application profile choices; OWL-Time does not
mandate these choices.

Unsupported constructs include temporal associations below edition granularity,
legal authority and jurisdiction reasoning, deontic operators, defeasible
priorities, penalties and reparations, legal completeness, and civil calendar
arithmetic. Synthetic transition facts are precomputed inputs, not calculated
legal deadlines. A reviewed teaching-case oracle is required before presenting
any jurisdiction-specific example as an accepted model result.

### Reactive Evaluation

Reactive evaluation requires the `reactive-reasoner` feature. The default
build includes it through `full`. For a minimal CLI build use
`cargo build --bin quipu --no-default-features --features shacl,reactive-reasoner`.
The CLI requires `shacl` and refuses `--reactive` if built without
`reactive-reasoner`.

On a writable server, `quipu serve` registers the observer even when the
shapes table contains no rules. It derives facts only after rules are loaded.
`POST /shapes` puts changed rules in force without a restart. A stored rule that
cannot run is named in the server log and left out; the others stay live.
Followers skip registration.
Library callers register the observer themselves as shown below.

```rust
use quipu::reasoner::reactive::ReactiveReasoner;
use std::sync::Arc;

let observer = Arc::new(ReactiveReasoner::new(ruleset));
store.add_observer(observer.clone());

// A change to a rule input triggers re-evaluation.
store.transact(&new_facts, timestamp, Some("agent"), Some("discovery"))?;

// Check stats:
let stats = observer.stats();
println!("triggers: {}, asserted: {}", stats.triggers, stats.total_asserted);
```

`ReactiveStats` fields:

| Field | Type | Description |
|-------|------|-------------|
| `triggers` | `usize` | Successful evaluations of affected rules |
| `total_asserted` | `usize` | Cumulative assertions across all triggers |
| `total_retracted` | `usize` | Cumulative retractions across all triggers |

The reactive reasoner:

- Fires after commits, not on every `transact()` call without exception. It
  skips transactions whose `source` starts with `"reasoner:"` (its own
  output) or is the inferred plane's bookkeeping or migration source, and
  does nothing for a delta that touches no predicate a rule depends on
- Computes the transitive closure of affected rules via dependency analysis
- Re-evaluates only the affected strata, not the entire ruleset

### Speculate

```rust
let root_facts = store.speculate(&hypothetical_datums, timestamp, |view: &Store| {
    view.current_facts()
})?;
// store is unchanged — the hypothetical was rolled back
```

Call `speculate` on a mutable store. This example returns ROOT facts only.
For derived facts, [query the companion inside the closure](../concepts/reasoning.md#speculate-what-if-queries).

The closure receives a shared `&Store` with the hypothetical facts applied,
and must return `quipu::Result<R>`. When the closure returns, all changes
are rolled back via `ROLLBACK TO SAVEPOINT`.

You cannot call `evaluate` inside the closure: it needs `&mut Store` and
returns the reasoner's own `Result`. Two alternatives work. If a reactive
reasoner is registered on the store, it fires inside the speculative fork,
so it can update affected rules before the closure runs. For a
one-off evaluation, run `evaluate` against a disposable copy of the store.

### Core Types

```rust
// A term in an atom's argument list
pub enum Term {
    Var(String),    // Variable (without leading ?)
    Iri(String),    // Full IRI
    Str(String),    // String literal
}

// A predicate application: pred(arg1, arg2)
pub struct Atom {
    pub predicate: String,  // Full IRI after expansion
    pub args: Vec<Term>,
}

// A body literal
pub enum BodyAtom {
    Positive(Atom),
    Negative(Atom),  // Evaluated as stratified negation-as-failure
}

// A Horn clause rule
pub struct Rule {
    pub id: String,         // Provenance identifier
    pub head: Atom,
    pub body: Vec<BodyAtom>,
}
```

---

## Error Reference

All errors are variants of `ReasonerError`.

### `Turtle`

```text
rule Turtle parse error: <details>
```

The Turtle file itself failed to parse as valid RDF. Check for unclosed
strings, missing prefixes, or invalid IRIs.

### `MissingProperty`

```text
rule "R1" is missing required property rule:head
```

A resource typed `rule:Rule` lacks a required property. Every rule needs
`rule:head` and `rule:body`. `rule:id` is optional; without it the rule's
subject IRI is used, and that IRI is what the message names.

### `BadSyntax`

```text
rule "R1" rule:head: expected `(` in atom "foo bar"
```

A head or body string couldn't be parsed as atoms. Check for missing
parentheses, unbalanced commas, or invalid variable syntax.

### `UnboundHeadVariable`

```text
rule "R1" head variable ?z is not bound in the body
```

The head references a variable that doesn't appear in any positive body
atom. Every head variable must be range-restricted — it must appear in at
least one positive body literal so the reasoner knows what values to bind.

### `UnstratifiableCycle`

```text
rule set is not stratifiable: negation cycle through ["p", "q"]
```

The ruleset contains a cycle through negation: rule A negates predicate P
which rule B produces, and rule B negates predicate Q which rule A produces
(or a self-negation like `p :- not p`). Break the cycle by restructuring
your rules so negation only flows "downward" between strata.

### `Unsupported`

```text
rule "R1" uses unsupported feature: non-binary body atom
```

The rule parsed and stratified successfully, but uses a shape the evaluator
doesn't handle. Current unsupported features (the 3-atom, negation,
constant, and repeated-variable rejections were lifted 2026-08-27,
quipu-923):

| Feature | Message |
|---------|---------|
| Non-binary atoms | `non-binary head/body atom` |
| Purely negative body | `body needs at least one positive atom` |
| Unsafe negation | `unsafe negation: variable not bound by a positive atom` |
| Unbound head variable | `head variable not bound by a positive body atom` |
| Unknown head IRI | `head references an IRI that has never been interned`. Library and `quipu reason` only: a server and `quipu shapes load` make the constants of a rule's head known, so the rule can be the first to use them |
| String literals | `string constant in head atom` / `string constant in body atom` |

### `Store`

```text
store error: <sqlite error details>
```

A store operation failed during evaluation (reading facts, writing
derivations). This typically indicates a database problem, not a rule
problem.

---

## Provenance Tags

Every derived fact is written in a transaction with structured provenance:

| Field | Value |
|-------|-------|
| `source` | `reasoner:<rule-id>` (e.g., `reasoner:depends_on_transitive`) |
| `actor` | `reasoner` |

These are fields of the **transaction**, not of the fact. A SPARQL result
row carries neither, and a Rust `Fact` carries its `tx` id but no `source`,
so filtering query output for the string `reasoner:` finds nothing.

Derived facts are also not in the premise graph. They are written to its
companion inferred graph (for ROOT, `urn:quipu:graph:root#inferred`). Read
them by naming that graph:

```bash
quipu read "SELECT ?e ?v FROM <urn:quipu:graph:root#inferred> WHERE {
  ?e <http://aegis.gastown.local/ontology/depends_on> ?v .
}" --db homelab.db
```

To attribute a single fact to its rule, use `quipu explain` (or
`POST /explain`), which reports the deriving source and the premises. To
attribute in bulk, join each fact's `tx` to the transaction log
(`GET /transactions`), which carries `source` and `actor`.

---

## Limitations

**Binary predicates only.** Head and body atoms must have exactly 2
arguments. This covers the vast majority of RDF-style relations
(`subject predicate object`) but can't express ternary or higher-arity
relations directly.

**Full re-derivation.** Each evaluation pass re-derives all facts for every
rule in the affected strata, then diffs against the old state. The cost
depends on the size of those strata and the joins in their rules.

**No aggregation.** There's no COUNT, SUM, MIN/MAX in rules. Use SPARQL
for aggregation over derived facts.
