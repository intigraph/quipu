# Reasoner adoption: rules, fluents and lemma shapes

> Created: 2026-12-23
> Status: DESIGN. This page changes no runtime behaviour and activates no rule.
> Checked against `main` at `8c544f999`; examples run on a scratch 0.19.28
> server built from `ba927da87`.
> Related: [reasoner.md](reasoner.md),
> [entailment-regime.md](entailment-regime.md),
> [named-graphs.md](named-graphs.md),
> [fluents-v1-contract.md](fluents-v1-contract.md),
> [reasoner reference](../book/src/reference/reasoner.md)

## Decisions

| # | Question | Decision | Code needed | Owner |
|---|---|---|---|---|
| 1 | Who does what | Rules derive relations, Observables hold values, lemma shapes check, the host admits | No | Quipu |
| 2 | Literals | Use the producer's IRIs where they exist. Add string and integer constants in the object position of body atoms. Do not route status through fluents | Yes | Quipu |
| 3 | Premise scope | Keep one premise graph per run. Cross-graph questions stay queries. Let a rule set name the graphs it runs in | Yes | Quipu |
| 4 | Comparison, arithmetic, aggregation | Arithmetic and aggregation stay out for good, and so does anything that reads the clock. Add `!=` between bound variables when a rule needs it | Later | Quipu |
| 5 | Who reads the inferred graph | Named readers only, each with a fallback query. Replace the two current freshness signals with one based on the rule's own premises | Yes | Quipu for the signal, each reader for its fallback |
| 6 | `rdf:type` wakes | Yes: wake a dependent rule only when the derived head can match its body atom | Yes | Quipu |

None of these reverses a recorded ruling. Decision 3 keeps the named-graphs
ruling; changing that ruling would need the operator.

## Evidence

The starting point is the reasoner lab of 2026-12-23
(`docs/probes/reasoner-lab-20261223/README.md` in the maintainers' private
operations repository). It ran version 0.19.5. Two of its findings are out of
date on `main`:

- **Recursion on reactive writes is fixed** (#1892). The lab's recursion probes
  now give the full closure after a reactive write: 7 of 7 pairs, and the next
  full run changes nothing.
- **The nested-loop join is gone** (#1892). `src/reasoner/project.rs` indexes
  each atom on a column that is already bound.

These findings still hold on 0.19.28:

- `POST /shapes` answers 200 for a rule that cannot run.
- One unsupported rule fails the whole `POST /reason`, so valid rules beside it
  derive nothing.
- Loading a rule derives nothing until a full run or a matching write.
- Removing a rule leaves its derived facts behind.

Reactive cost of one single-triple write, p50 of the post-commit `hooks` stage:

| Store and rules | New `Commit` | New `blockedOn` edge | New `partOf` edge |
|---|---|---|---|
| 21.7k triples, 1 rule | 42 ms | 0.2 ms | 0.2 ms |
| 21.7k triples, 6 rules | 53 ms | 102 ms | 50 ms |
| 217k triples, 1 rule | 101 ms | 0.2 ms | 0.1 ms |
| 217k triples, 6 rules | 327 ms | 492 ms | 255 ms |

Read these as ratios, not as a benchmark. Each figure is seven writes on a
shared, heavily loaded host. The 217k run kept its database in memory and the
21.7k run did not, so compare rows only within one store size. The lab measured
whole-write latency on a different machine, where the 217k `Commit` write went
from 37.5 ms with one rule to 1,236 ms with six.

## 1. Division of labour

We use four terms from the W3C Holon Community Group discussions. This is
Quipu's working use of them, not a position of that group.

| Part | Holon term | Holds | Does not hold |
|---|---|---|---|
| Datalog rule | Lambda: a function over selected state that returns a proposed change | Relations between things: closure, coverage, eligibility | Counts, current values, anything that depends on the time of reading |
| Fluent and Observable | Fluent: a property with its history | Values reduced from observations by `latest`, `max`, `sum` or `set`, pushed on the feed | Ordinary slots such as a work item's status or assignee |
| SHACL shape on a derived relation | Lemma: a condition that must hold if a competency question is answered correctly | A pass or fail check | New facts |
| Host admission | Boundary of the holon | The decision to promote a derived fact | Automatic promotion |

**A rule run is a function of its premises.** It reads one graph and that
graph's companion, and writes a delta to the companion `<g>#inferred`. The rule
does not decide what is true in `<g>`. Promotion is a separate act by the host.
The promotion API is not built ([entailment-regime.md](entailment-regime.md) §3),
so nothing here depends on it.

**Rules and Observables are not connected today.** An Observable reads fluents,
and a fluent reads observations written through the fluent adapter. A derived
fact is not an observation. To count a derived relation, use SPARQL `COUNT` over
both graphs. If a count must be pushed on the feed, a producer has to append
observations. `sum` adds deltas, so that producer must not send totals. A graph
is limited to 128 base fluents and 128 Observables, so use them for a few
board-level figures and never one per work item.

**A lemma is necessary, not sufficient.** An empty derived relation passes every
lemma, so a lemma cannot show that a rule derived everything it should. Only the
parity check in [Rollout checks](#rollout-checks) shows that.

**Do not load lemma shapes as rejecting shapes.** The write gate gives two wrong
results on derived facts. Both were reproduced in the fixture:

- **A `sh:maxCount` or `sh:disjoint` violation refuses the derived write after
  the triggering write has committed.** The caller gets HTTP 400, the base fact
  stays and the derivation is missing. The next `POST /reason` also fails.
- **A missing `sh:minCount` value is not refused at all.** The same shape does
  refuse a direct write.

Run lemma shapes with `quipu validate` over an export of both graphs instead.

## 2. Literals

A rule atom matches IRIs only, and this can fail silently:

- `status(?x, "open")` is refused when the rules run.
- `status(?x, ?s)` runs and derives nothing when the values are strings. The
  engine does not load literal-valued facts at all.

Less of the board depends on literals than the lab assumed. Seeds already
publishes IRIs for two of the three keys:

| Board key | Literal | IRI form published today | Enough for a rule? |
|---|---|---|---|
| Owner | None | `schema:agent` pointing at a principal | Yes. "Unowned" is negation over it |
| Status | `seeds:status "open"` | `schema:actionStatus` | Partly. Open, deferred and blocked items all have `schema:PotentialActionStatus` |
| Lane | `seeds:lane "later"` | None | No |

So "is this blocker finished" can be a rule now. "Is this item exactly open, in
lane later" cannot.

| Option | Verdict | Reason |
|---|---|---|
| Literal constants in atoms | **Chosen**, in a narrow form | The rule tests the same value that SPARQL readers filter on. There is no second copy to keep in step |
| Status as an IRI | Use it where the producer already has one | Asking every producer for a parallel IRI predicate creates two values that can disagree |
| Status through fluents | Rejected | The fluent contract keeps status and ordinary assignees out. The 128-fluent limit rules out per-item values. No fluent-current premise exists |

The narrow form:

- A constant may be a plain string or an integer, only as the object of a body
  atom, positive or negated.
- Matching is exact RDF term equality. `"open"` does not match `"open"@en`.
- There are no literal variables, no joins on literals and no literals in heads.
- The constant is pushed into the premise load, as bound IRI objects are today,
  and the wake check compares it with the value that changed.
- A body atom whose variable object meets only literal values is reported when
  the rules run, so the silent case above becomes visible.

An integer constant also covers `priority(?x, 0)`, which removes most of the
need for comparison.

## 3. Premise scope

A run ranges over one premise graph. [named-graphs.md](named-graphs.md) §7.3
gives the reason: a conclusion drawn from two graphs belongs to neither.

The motivating question is "which items does this directive govern". The
directive's `trackedBy` edge is in ROOT and the items' `isPartOf` edges are in a
project graph. In the scratch fixture the rule derived nothing in either graph,
and this query returned both items:

```sparql
PREFIX aegis: <http://aegis.gastown.local/ontology/>
PREFIX schema: <https://schema.org/>
SELECT ?directive ?item
FROM <urn:quipu:graph:root>
FROM <https://example.org/project/lab>
WHERE {
  ?directive aegis:trackedBy ?epic .
  ?item schema:isPartOf ?epic .
}
```

| Option | Verdict | Reason |
|---|---|---|
| Keep it as a query | **Chosen** | Always current, and the reader names the graphs |
| Copy the needed edges into one graph | Rejected | The copy goes stale, and it looks like an asserted fact in a graph whose writer never stated it |
| A declared premise dataset per rule set | Deferred | It needs answers about output placement, labels and read access |

Reopen the third option when a cross-graph query is measured as too slow for a
named reader. That design must at least write to an inferred graph owned by the
dataset, never to a premise graph's companion. It must give the output the meet
of the premise labels, and require read access to every premise graph. It would
also amend the named-graphs ruling.

**Rule sets need a scope of their own.** A loaded rule currently runs in every
graph that receives a matching write. In the fixture, rules meant for the project
graph also derived facts in ROOT's companion after one ROOT write. Add an
optional, repeatable property on `rule:RuleSet` that names its premise graphs.
Without it, today's behaviour stays.

The same change must record which rule set a rule belongs to. All loaded shape
sets are parsed as one document, and the first `rule:defaultPrefix` found applies
to every rule without its own prefix. Until this is fixed, write full IRIs or set
`rule:prefix` on each rule.

## 4. What the rule language gains

| Feature | Decision | Use instead |
|---|---|---|
| Count, sum, min, max | Out for good | An Observable, or SPARQL over both graphs |
| Arithmetic | Out for good. Creating new values can stop a recursive rule from terminating | SPARQL `BIND` |
| Anything using the current time | Out for good. The answer changes with no write to wake the rule | SPARQL at read time |
| String functions | Out for good | Have the producer publish the value |
| Constant equality | Add (decision 2) | |
| `?a != ?b` on bound variables | Add when a selected rule needs it. It only filters, so rules still terminate | SPARQL `FILTER` |
| `<`, `>` on literals | Not now. A short list of integer constants covers the priority cases | One rule per value |
| Atoms with one argument | Not needed | Repeat the variable: `blocked(?x, ?x)` |
| Atoms with three or more arguments | Not needed | Model the relation as a node |

Prefer a repeated variable to `rdf:type` for derived one-place properties. The
stratifier compares predicates and ignores the class, so a rule that derives one
class while negating another is refused as a negation cycle through `rdf:type`.

## 5. Readers and staleness

A plain query never sees derived facts. A reader opts in with
`FROM <g> FROM <g#inferred>`, or with `entailment: "rdfs"` on the default scope.

| Reader | Reads derived facts? | Condition |
|---|---|---|
| Camayoc effective work priority | Yes. Its rules and stored query already name both graphs | Keep its rule that a failed or stale read is UNKNOWN |
| Directive coverage report | First new reader, ROOT only | Report-only until parity holds |
| Readers of converged classes, such as `GitCommit` | Yes | Name ROOT and its companion |
| Lemma check | Yes, both graphs | Runs outside the write path |
| Seeds board lists | Not yet | Needs decisions 2 and 5 and a parity run |
| Claiming or dispatching work | No | Always decide from asserted facts |

Neither current freshness signal answers "is this relation up to date":

| Signal | What it reports | Problem |
|---|---|---|
| `derivedAsOfTx` on the companion | Head transaction at the last rule run | It does not move when no rule wakes, so it falls behind the head while the closure is still correct. It covers the whole companion, so a later success by one rule can hide an earlier failure of another |
| `entailment.worstLagSeconds` | Newest `valid_from` in the graph minus the newest in its companion | One unrelated comment moved it from 0 to 2 seconds in the fixture, with the closure still correct |

**Replacement.** For each rule, report the last transaction it evaluated
successfully. The relation is stale if a later transaction in the premise graph
changed a fact that the rule's body could match. Compute this at read time, so
that ordinary writes stay free. Return UNKNOWN when it cannot be computed. A rule
that failed or never ran then shows as stale without a separate alarm.

Until that exists, a reader must not treat either signal as proof of freshness.
It runs the defining SPARQL query on a schedule, compares the results, and uses
that query whenever they differ.

## 6. `rdf:type` wakes

A write already wakes a rule only if the changed object matches the constant in
the rule's body. That check stops at the first rule. The step from a woken rule
to its dependents compares predicates only (`build_rule_dependents` in
`src/reasoner/reactive.rs`). A rule that derives `type(?x, GitCommit)` therefore
wakes every rule with `rdf:type` in its body, whatever class it names.

**Decision: a producer wakes a consumer only if the producer's head can match one
of the consumer's body atoms.** Two arguments can match when either is a variable
or both are the same constant. This applies to subject and object, and to
positive and negated atoms.

This is safe. A tuple that cannot match an atom cannot add or remove a result of
that rule, and a rule that is not woken keeps its stored output. A variable class
in a head, such as `type(?x, ?c)`, still wakes every type rule.

At 217k triples a `Commit` write costs 327 ms with six rules and 101 ms with the
one rule that applies, so the saving there is at most about 226 ms. Do it before
adding rules over `rdf:type`. Two related changes are separate work:

- Stop the chain when a producer's delta is empty.
- Compare classes in the stratifier, when a selected rule needs it.

## Rule selection

Use a rule when every answer is yes:

1. Is the answer a relation between things, not a number or a current value?
2. Are all premises in one graph, and stored as IRIs?
3. Does it change only when a premise changes, never with the clock?
4. Is it read much more often than its premises are written?
5. Does it name a competency question and a reader?

| Question | Use | Status |
|---|---|---|
| Subclass or legacy-class convergence | Rule | Shipped: the class-subsumption rule file in `shapes/` |
| Impact closure over `depends_on`, `runs_on` | Rule | Shipped as a rule file in `shapes/` |
| Active blockers up the chain | Rule, with `MIN(priority)` in SPARQL | Shipped in Camayoc: `rules/priority-inheritance.ttl` |
| Directive to tracked work, inside ROOT | Rule | Next pilot |
| Directive to the children of a tracked epic | Query over two graphs | Decision 3 |
| Blocked and unblocked items | Rule | Possible now, example below |
| Ready items: exactly open, unowned, in a lane | Query | Rule after decision 2 |
| How many items are blocked | SPARQL `COUNT`, or an Observable if it must be pushed | |
| Current status or assignee | Ordinary slot | |
| Overdue, stale, active in the last hour | Query | Depends on the clock |

### Example: blocked and unblocked

These rules use the vocabulary Seeds publishes today:

```turtle
@prefix rule: <http://quipu.local/rule#> .
@prefix r: <https://example.org/rules/> .

r:done-completed a rule:Rule ; rule:id "done-completed" ;
    rule:prefix "https://example.org/board#" ;
    rule:head "done(?x, ?x)" ;
    rule:body "<https://schema.org/actionStatus>(?x, <https://schema.org/CompletedActionStatus>)" .

r:done-failed a rule:Rule ; rule:id "done-failed" ;
    rule:prefix "https://example.org/board#" ;
    rule:head "done(?x, ?x)" ;
    rule:body "<https://schema.org/actionStatus>(?x, <https://schema.org/FailedActionStatus>)" .

r:blocked a rule:Rule ; rule:id "blocked" ;
    rule:prefix "https://example.org/board#" ;
    rule:head "blocked(?x, ?x)" ;
    rule:body "<https://scbrown.github.io/quechua/ns#blockedOn>(?x, ?y), not done(?y, ?y)" .

r:unblocked a rule:Rule ; rule:id "unblocked" ;
    rule:prefix "https://example.org/board#" ;
    rule:head "unblocked(?x, ?x)" ;
    rule:body "<http://www.w3.org/1999/02/22-rdf-syntax-ns#type>(?x, <https://schema.org/Action>), not done(?x, ?x), not blocked(?x, ?x)" .
```

- `blocked` negates `done` instead of requiring a live blocker. A blocker that is
  missing, or is in another graph, then counts as blocking.
- `unblocked` is not `ready`. It includes deferred items and items whose status
  is the string `"blocked"`.
- A rule matches one spelling of a predicate. The `blockedOn` term also has a
  `https://w3id.org/intigraph/quechua/ns#` form. Data that uses it needs its own
  rule.

### Example: a lemma shape

If "what can I start?" is answered correctly, no item is both blocked and
unblocked, and no finished item is unblocked:

```turtle
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix board: <https://example.org/board#> .
@prefix ex: <https://example.org/> .

ex:UnblockedLemma a sh:NodeShape ;
    sh:targetSubjectsOf board:unblocked ;
    sh:property [ sh:path board:unblocked ; sh:disjoint board:blocked ] ;
    sh:property [ sh:path board:unblocked ; sh:disjoint board:done ] ;
    sh:message "An unblocked item must be neither blocked nor finished" .
```

`sh:disjoint` works here because each derived property repeats its subject.

## Rollout checks

Take one rule set at a time. Each step has to pass before the next one.

| Step | Check | Pass |
|---|---|---|
| 1. Fixture | Run the rules on a scratch store. Add, change and remove one premise of each kind | Expected rows each time, including after removal |
| 2. Load | Run `POST /reason` with the rules passed inline on a scratch copy | HTTP 200 and every rule listed in `per_rule`. A 200 from `POST /shapes` proves nothing |
| 3. Backfill | Run `POST /reason` once per premise graph after loading | A second run asserts 0 and retracts 0 |
| 4. Parity | Compare the relation with its defining SPARQL query, in both directions, over at least a week of normal writes | No difference that outlasts the write that caused it |
| 5. Lemma | Run `quipu validate` on an export of both graphs, plus one deliberately broken export | The real export passes and the broken one fails |
| 6. Cost | Compare the `hooks` stage before and after, for writes that wake the rules and writes that do not | Under 100 ms p95 added for writes that wake a rule, no change for others |
| 7. Access | Read as a client that may see only the premise graph, then only the companion | No derived fact reaches a client that cannot read its premises |
| 8. Switch | Move one reader and keep its old query as the fallback | The reader reports stale or UNKNOWN instead of an empty list |

To roll back, move the reader to its fallback query first and then remove the
rule set. Removing a rule leaves its derived facts in the companion, and nothing
updates them afterwards. No reader may use that relation again until they are
cleaned up.

## Follow-up work

In order. All of it is in Quipu unless a row says otherwise.

| Work | From | Blocks |
|---|---|---|
| Refuse a bad rule at load. Backfill on load, clean up on removal | Evidence | Every rollout |
| Per-rule time, wake and failure counts for each write | Rollout step 6 | Every rollout |
| Wake dependents only when the head can match | Decision 6 | More rules over `rdf:type` |
| Per-rule freshness computed from premises | Decision 5 | Switching any reader |
| Premise graphs and rule membership on `rule:RuleSet` | Decision 3 | Rules for one project graph |
| String and integer constants in body atoms | Decision 2 | Rules for ready items |
| Directive coverage pilot in ROOT, report-only | Rule selection | |
| Blocked and ready pilot (Seeds owns the reader) | Rule selection | |

## Not covered

- Whether re-deriving whole rules is enough, or the engine needs delta
  evaluation. Measure that again once decision 6 is in.
- The OWL materializer, apart from its shared companion graph.
- Promotion of derived facts.
- Stores larger than 217k triples on the current build.
