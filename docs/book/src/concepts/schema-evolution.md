# Schema Evolution

Quipu enforces strict ontology rules via SHACL shapes. When an agent writes
data that fails validation because the schema is too restrictive or missing a
class/property, it can **propose** a schema change instead of asking a human to
edit shapes manually.

## The Proposal Workflow

```text
Agent writes data → SHACL rejects it → Agent submits proposal → Approver accepts/rejects
```

Proposals follow a simple lifecycle: **pending → accepted** or **pending → rejected**.
Every proposal requires an explicit approver — there is no auto-accept.

## Proposal Kinds

| Kind       | Description                                    |
|------------|------------------------------------------------|
| `shape`    | New or updated SHACL shape (Turtle fragment)   |
| `ontology` | OWL axiom change (future)                      |
| `class`    | New RDF class definition                       |
| `property` | New or modified property definition             |

With the `shacl` feature, only `shape` proposals can update the shape registry. Accepting an
`ontology`, `class` or `property` proposal without a migration records the
decision on the proposal row; it does not apply OWL axioms or class/property
definitions to the store.

The [proposal tests](https://github.com/intigraph/quipu/blob/main/src/proposal_tests.rs)
read back the accepted decisions for all three non-shape kinds and check that
the shape registry, ontology registry and graph remain empty. For a shape
proposal, they check that a write with a required name succeeds and one without it fails.
The [migration tests](https://github.com/intigraph/quipu/blob/main/src/proposal_migration_tests.rs)
separately exercise a committed predicate rename and rollback when the new
shapes reject the migration.

## MCP Tools

### Submit a Proposal

```json
{
  "kind": "shape",
  "target": "PersonShape",
  "diff": "@prefix sh: <http://www.w3.org/ns/shacl#> .\n@prefix ex: <http://example.org/> .\n@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\nex:PersonShape a sh:NodeShape ; sh:targetClass ex:Person ; sh:property [ sh:path ex:email ; sh:datatype xsd:string ; sh:maxCount 1 ] .\n",
  "rationale": "Need email property for contact info",
  "proposer": "agent/data-enricher",
  "trigger_ref": "validation-failure-42"
}
```

Tool: `quipu_propose_schema_change`

### List Proposals

```json
{ "status": "pending" }
```

Tool: `quipu_list_proposals`

### Accept a Proposal

```json
{ "id": 1, "decided_by": "reviewer-1", "note": "Looks good" }
```

Tool: `quipu_accept_proposal`

With the `shacl` feature, accepting a **shape** proposal checks Turtle
syntax and parses the shapes with `Validator::from_turtle`. A failure leaves
the proposal pending. The proposal's `target` names the registry set,
independently of the shape IRIs in the document.

Before loading the document, `Proposal::reused_set` in `src/proposal.rs`
looks for **another name** holding exactly the same Turtle. It checks both
the SHA-256 digest and the original bytes.

- With no match, Quipu loads or updates the set named by `target`. Reordering
  triples or changing whitespace can therefore create a second copy under a
  new name even if the RDF is equivalent.
- With a match, Quipu reuses the first matching set in name order and skips
  the registry write. The MCP response names it in `reused_set` and the
  decision note records `reused_set=<name>`.
- If a match exists but `target` already holds different Turtle, Quipu
  refuses acceptance and leaves the proposal pending.

Successful acceptance records the approver and timestamp.

### Data Migrations

Changing a shape does not change the facts already stored. Renaming
`ex:name` to `ex:fullName` would otherwise leave every existing person with a
value the new shape ignores and without the one it requires. A proposal can
therefore carry a `migration`: an ordered list of operations, each of which
Quipu renders to a SPARQL Update template.

| `op` | Fields | Effect |
|------|--------|--------|
| `rename_predicate` | `from`, `to` | every `?s <from> ?o` becomes `?s <to> ?o` |
| `retype_class` | `from`, `to` | every `?s a <from>` becomes `?s a <to>` |
| `cast_datatype` | `predicate`, `datatype` | each literal value becomes `STRDT(STR(?o), <datatype>)` |
| `split_property` | `from`, `into: [{predicate, expression}]` | each value `?o` becomes one value per target, computed by a SPARQL expression over `?o` |
| `merge_property` | `from: [..]`, `to`, optional `expression` | values move to `to`; with `expression`, the sources' values `?v0`, `?v1`, … combine into one |
| `sparql` | `update` | a raw `DELETE/INSERT … WHERE`, `INSERT DATA` or `DELETE DATA` |

```json
{
  "kind": "shape",
  "target": "people",
  "diff": "@prefix sh: <http://www.w3.org/ns/shacl#> .\n@prefix ex: <http://example.org/> .\nex:PersonShape a sh:NodeShape ; sh:targetClass ex:Person ; sh:property [ sh:path ex:fullName ; sh:minCount 1 ] .\n",
  "proposer": "agent/modeller",
  "migration": [
    { "op": "rename_predicate", "from": "http://example.org/name", "to": "http://example.org/fullName" },
    { "op": "cast_datatype", "predicate": "http://example.org/age", "datatype": "http://www.w3.org/2001/XMLSchema#integer" }
  ]
}
```

The program is checked when the proposal is submitted:

- templates read and write the ROOT graph only, so `GRAPH`, `SERVICE`, `USING`
  and `WITH` are refused, including inside `EXISTS`;
- each `expression` must parse as exactly one SPARQL expression with no
  `EXISTS`, and the template uses the parsed form, never the submitted text;
- a migration whose `WHERE` matches, or whose program materializes, more than
  `server.update_full_copy_max_facts` facts is refused at accept and in a dry
  run. The shared program budget counts deletes and inserts before netting,
  including duplicate facts and facts that cancel out. Split larger programs
  into smaller migrations. Intermediate WHERE bindings also carry a row
  budget, so a filter or join may be refused even when its final result is
  small. A stricter native `max_join_rows` setting still takes precedence.

On accept:

1. Every operation is evaluated against the state before the migration,
   on the ROOT graph. The program's net change is
   `(before − deletes) ∪ inserts`.
2. The proposed shapes are loaded or reused, the decision is recorded, and the change set
   passes the write gate under the **new** shapes and vocabulary.
3. The change commits as **one transaction** with source `migration:<id>`.
   Old facts are superseded: their valid time closes at the decision instant
   and they are never rewritten, so an as-of read before the migration still
   returns them.

If any step fails, such as an ill-typed cast like `"abc"` to `xsd:integer` or a
value the new shapes refuse, the proposal stays pending, the shapes are
unchanged and no fact is written.

#### Dry run

`quipu_accept_proposal` with `"dry_run": true` accepts nothing and reports:

- `refused_before_migration`: violations the new shapes find in the facts
  stored today;
- `migration`: per operation, how many facts it supersedes and writes, plus
  samples;
- `refused_after_migration`: violations left once the migration has run;
- `gate.would_accept`: whether the acceptance would go through, with the reason
  when it would not.

A dry run needs only `id`; it returns before the `decided_by` check, so it does
not require an approver. `limit` sets the number of samples per operation:
default 50, capped at 1000.

#### Blast-radius plan and risk gate

The CLI, MCP and REST acceptance paths run the risk gate before calling the
store. Direct calls to `Store::accept_proposal` skip this planning step.
The plan writes nothing. `quipu propose plan <id>` prints it (`--format json`
for the structured form), `quipu_list_proposals` with `"plan": true` attaches
it to each pending proposal, and `quipu_accept_proposal` returns it as `plan`.
It reports:

- `classes` and `properties`: the terms the proposed Turtle names (target and
  `sh:class` classes, `sh:path` properties, typed RDFS/OWL classes and
  properties, and the ends of `rdfs:subClassOf`, `rdfs:subPropertyOf`,
  `rdfs:domain` and `rdfs:range`);
- `removed_terms`: for a shape proposal, the terms the current version of the
  target shapes names and the proposal drops;
- `instances_in_scope` and `newly_failing`: the ROOT focus nodes the proposed
  shapes select (explicit targets and shapes that are also classes), and how
  many of them would newly fail SHACL. Each is validated under the current
  shapes and under the shapes as they would stand after acceptance; only
  violations absent before acceptance are counted, keyed by focus node, source
  shape, path and constraint component. Each shape document retains its own
  prefixes and anonymous shape identities, so existing debt in another shape
  set is not blamed on the proposal. The counts are exact; at most 20 issues
  are listed;
- `stored_queries`: current stored queries whose template names a removed or
  modified term, or an existing class whose new constraints invalidate data,
  as `<iri>` or as `prefix:local` under a `PREFIX` it declares. Merely adding
  vocabulary with a broad domain or range does not charge unrelated queries;
- `named_graphs`: live named graphs containing a newly failing focus node,
  using the full set of nodes rather than the bounded issue sample;
- `snapshots`: frozen graphs whose data uses a removed or modified term;
- `risk`: a 0-100 score, its threshold, the verdict and every input with its
  points.

| Input | Points |
|---|---|
| `newly_failing_instances` | 0 for none; 20 for 1-9, 30 for 10-99, 40 for 100-999, 50 for 1000 or more |
| `stored_queries` | 5 each, at most 15 |
| `named_graphs` | 2 each, at most 10 |
| `snapshots` | 5 each, at most 10 |
| `removed_terms` | 5 each, at most 10 |
| `migration_ops` | 2 each, at most 5 |

The verdict is `pass` when the score is at or under the threshold, `fail` when
it is above it, and `undetermined` when the plan cannot be computed honestly:
SHACL compiled out, a SPARQL-based `sh:target`, a diff that is not Turtle
(such as a JSON patch), more than 50,000 focus nodes, or a store scan that
fails (a query deadline or row cap on a large store, for example); the plan
names the failed step and its count is unknown. A shape proposal
whose Turtle does not parse is not planned at accept; the accept refuses it
with its own message, as before. `quipu propose plan` exits 0, 1 and 2 for these. The threshold is 40
unless `QUIPU_PROPOSAL_RISK_THRESHOLD` sets another default, and a call can pass
`--risk-threshold` (CLI) or `risk_threshold` (MCP/REST).

Accept refuses a `fail` or `undetermined` plan, leaving the proposal pending,
unless the caller accepts the risk with a reason: `--accept-risk --reason
<why>` on the CLI, `"accept_risk": true, "risk_reason": "<why>"` over MCP and
REST. The decision note then records `accepted at risk <score>/<threshold>
(<verdict>): <why>`.

The gate is advisory against a moving store: the plan and the accept are
separate reads, not one transaction, so a write between them is not seen.

The plan covers ROOT instance data for the SHACL count. Named-graph data is
reported by graph, not validated, and a complex `sh:path` (inverse, sequence)
contributes no property to the term scan.

### Reject a Proposal

```json
{ "id": 1, "decided_by": "reviewer-1", "note": "Too permissive — would allow unconstrained strings" }
```

Tool: `quipu_reject_proposal`. As with accept, a request without `decided_by`
is refused.

## CLI

```bash
# List all pending proposals
quipu propose list --status pending

# Submit a proposal from a Turtle file
quipu propose submit shape PersonShape shape.ttl --proposer agent/enricher

# Plan: blast radius and risk score, no write (exit 0 pass, 1 fail, 2 undetermined)
quipu propose plan 1

# Accept (refused if the plan fails, unless the risk is accepted with a reason)
quipu propose accept 1 --note "Approved"
quipu propose accept 1 --accept-risk --reason "owner reviewed the 3 instances"

# Reject
quipu propose reject 1 --note "Needs tighter cardinality"
```

## Validation Hints

When `quipu_knot` rejects data due to SHACL violations, the response includes a
`hint` field pointing to `quipu_propose_schema_change`. When
`validate_or_reject` fails, the error message includes the same hint. This gives
agents a clear remediation path instead of a dead-end error.

## Design Notes

- The `proposals` table uses a text `diff` column so that SHACL shape diffs and
  future OWL axiom diffs can coexist. The `kind` column disambiguates.
- Without a migration, only shape proposals can update the registry. A
  migration writes facts only through the normal write path, in one
  transaction attributed to `migration:<id>`.
- Over MCP and REST there is no default approver: accept and reject refuse a
  request without `decided_by`. The `quipu propose accept|reject` CLI takes
  `--decided-by <id>` (or `--decided-by=<id>`); without the flag the CLI records
  `cli:<QUIPU_AGENT or USER>`, and with neither set it refuses rather than record an
  anonymous decision. A flag given with no usable value also refuses; it never falls
  back to the environment. A capability-based
  authorization system (`quipu.schema.approve`) is a future concern.

## Data-merge risk plans

The data merge planner uses the schema proposal planner's risk vocabulary and
0/1/2 verdicts: pass, fail, and not determined. The Rust API is
`quipu::merge_plan::plan`; its before/after inputs are N-Triples. Planning uses
private in-memory graphs and does not transact against the supplied store.
`merge_plan::verify` re-reads ROOT and recomputes the evidence. A sender's score
or verdict is never sufficient authority to write.

Data merge enforcement is an **explicit, inactive-by-default deployment stage**.
No policy is installed by source publication. The receiver process can admit a
policy through `QUIPU_MERGE_RISK_POLICY`, a JSON object containing:

- `threshold`: an integer from 0 through 100; pass means at or below it;
- `protected_classes`: absolute class IRIs, including the deployment's governance
  and credential classes and any other classes requiring a person;
- `protected_terms`: absolute policy, schema and credential term IRIs;
- `recall_queries`: the receiver's exhaustive catalog of concrete, deterministic
  SPARQL recall probes, keyed by name. `null` means coverage is not determined;
  an empty object explicitly admits that there are no registered recall probes.

The incoming share, profile, choices and reviewer name cannot select this policy.
A present but malformed policy refuses the operation. Empty protected-class
coverage also cannot pass. Activation and qualification against a deployment's
actual vocabulary and consumers remain separate from source acceptance.

When configured, all three store persistence paths—legacy share merge, legacy
fork promotion, and profiled partial/resumed merges—recompute the plan from the
actual ordered operations before receive or decision writes. Receipt-only
operations participate in protection checks. Fork promotion reserves its writer
before reading the merge sides. Existing authentication, graph authority, SHACL,
provenance, stale-input and transaction checks remain in force.

Protected-class checks use both states and subclass closure, so removing a type
cannot remove protection. High-risk or incomplete plans return the changed slots
as a decision report and write nothing. The conservative fallback holds the whole
merge; it does not apply a subset whose interaction has not been proved safe.
There is no reviewer-string or risk-reason override for automatic application.

If the before and after graphs together exceed 50,000 triples, the dependency
scan reports an undetermined result.

The qualified query surface is ROOT-only SELECT/ASK over bounded basic patterns,
joins, unions, minus, projection, distinct, and existence filters. Complete answer
bags preserve multiplicity. Variable-predicate and negative queries are evaluated,
not selected by text references to changed terms. Parameterized stored queries,
named datasets, remote services, functions, ordering, result slicing, OWL context,
and other unsupported algebra make the verdict not determined before evaluation.
A registered named graph or snapshot also leaves dependency coverage undetermined;
the report lists this context separately from intended write destinations.
Retained partial-merge ledger post-state coverage is not yet qualified and holds
those operations. No snapshot is modified.

The planner compares SHACL issue keys before and after, reusing the schema plan's
identity rule, and reports pre-existing debt separately from newly failing focus
nodes and issues. Missing required SHACL support, unknown target forms and scan
bounds cannot become zero-count successes. Reverse reference closure supplies the
ROOT dependent cone. The report binds receiver identity/head, graph hashes, active
shapes, query catalog and policy; persistence reports additionally bind actual
operations and receipt destinations.

Profiled plan previews include `risk_plan` and label its ROOT-only preview scope;
the writer recomputes its operation and ledger context. Git pendant merges remain
store-free and do not acquire deployment blast-radius authority from this API.
These limits are part of the contract, not evidence that unmeasured consumers are
unaffected.

The data-merge planner and deployment-policy adapters are native-only, alongside
the existing native share/session adapters. The Wasm library retains its existing
merge surface; it does not provide this receiver-policy enforcement.
