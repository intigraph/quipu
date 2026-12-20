# SHACL 1.2 write parity

The regression gate executes all 274 approved `Validate` actions reachable from
the pinned SHACL 1.2 manifest. It compares boolean whole-graph verdicts with the
real `/knot` gate in seven split orders. It also stages each order into one
complete document and submits it atomically. These are different contracts:
independent commits must each be admissible, including their intermediate states.

```sh
just --command cargo build --locked --features dev-tools --bin quipu-shacl-conformance
just --command python3 benchmark/public/shacl12_parity.py \
  --suite /path/to/data-shapes/shacl12-test-suite/tests \
  --adapter /path/to/quipu-shacl-conformance \
  --output /tmp/shacl12-write-parity.json \
  --ledger benchmark/public/shacl12-results/write-parity.json
```

The suite must be clean at `bbd8296379a019802b014ccf8d8597089bf8354d`.
The command builds the adapter against the engine the checkout pins (rudof
0.3.42 on current main). The sections below are chronological: "Measured before
and after" records the 136-pass baseline, and "Unsupported-feature admission
update" records the later change. The committed ledger reflects the latest
state: 128 whole-graph passes, 37 judged split disagreements and 58 unjudged
refusals.
CI runs this gate beside the SHACL 1.0 write-path ratchet. Its committed
[ledger](../../benchmark/public/shacl12-results/write-parity.json) preserves
the exact whole-graph passing inventory, every judged disagreement (including
whole-graph failures), every unjudged split, and a case-specific explanation.
New or stale differences/refusals and lost whole-graph coverage fail the gate.
Operational errors cannot become SHACL rejection verdicts. Empty documents
have no committed write and remain unjudged. This boolean test does not claim
complete report, expression-action, or inference conformance.

## Explicit incremental refusal

`sh:targetWhere`, `sh:expression`, `sh:nodeByExpression`, reifier shapes and
dynamic deactivation can read dependencies outside the existing incremental
context and ownership plan. Previously a split could silently accept an invalid
final graph. The write-savepoint gate now returns `CannotVerify` for a write
using these reachable, active features when the destination has prior history.
This is a capability refusal, not a claim that the data violates SHACL. It rolls
the transaction back. Even constant expression constraints conservatively use
this contract; no incremental expression dependency planner is claimed.

Submit one complete document into a fresh graph, or run whole-graph validation
separately. Fresh-graph transactions check all violation components for these
features, including expression components previously filtered out by the
incremental component allowlist. Statically deactivated shapes impose no new
obligation. This change does not widen graph selection or read other datasets.

## Remaining limits

The ledger explicitly refuses to claim independent-split parity for the
remaining cases. Complex path and nested/qualified-shape dependencies, subclass
target activation, shared blank-node structures, and report severity admission
are separate existing limitations. A complete-document match does not establish
support for those incremental dependencies. The exact affected cases and modes
are retained rather than hidden behind a category-wide exception.

SHACL report conformance and write admission also differ for Warning/Info:
the report can be nonconforming while the gate admits a nonblocking result.
Changing that local admission policy is outside this parity fix. The ledger
names the affected independent splits; the completed documents measured here
still agree with their whole-graph booleans.

## Measured before and after

At the pinned suite revision, 136 of 274 validation cases match the expected
whole-graph boolean; 36 return a different boolean and 102 have no whole-graph
verdict. Before this change, source `bfe17704` has 54 judged independent-split
disagreements across 15 cases. Afterward there are 37 across 10 cases. Of these,
51 before and 34 after belong to cases matching the expected whole-graph verdict.
No completed atomic split disagrees with any of the 172 judged whole-graph
booleans; the gate asserts equality for all seven orders of all 136 passing cases.

There are 52 explicit incremental capability refusals and six existing sequence
cardinality-path refusals. These 58 unjudged pairs are **not** parity passes.
The whole-graph passing inventory remains 136 cases. The before/after independent
counts include the whole-graph mismatch `conformance-disallows-001` so that a
wrong whole-graph result cannot hide a differential result.

Every remaining judged disagreement is listed below. The ledger supplies its
exact modes and both verdicts; all other capability refusals are listed there too.

| Case | Explicit limit on independent-split parity |
| --- | --- |
| `core/complex/shacl-shacl` | Incomplete self-validating shape/list prefixes are invalid; submit atomically. |
| `core/path/path-complex-002` | Complex path dependencies exceed the incremental context plan. |
| `core/path/path-sequence-003` | Changes to incoming sequence dependencies do not trigger full revalidation. |
| `core/property/property-001` | Nested property-shape closure across separate subjects is incomplete. |
| `core/property/qualifiedMaxCount-001` | Qualified counts depend on nested shapes outside the cardinality plan. |
| `core/targets/targetClass-002` | Separately written subclass structure can activate existing targets. |
| `core/targets/targetClassImplicit-001` | Implicit target activation through subclass structure has the same limit. |
| `core/validation-reports/conformance-disallows-001` | Whole-graph mismatch plus report/admission severity semantics. |
| `core/validation-reports/conformance-disallows-002` | Report conformance and nonblocking severity admission differ. |
| `core/validation-reports/shared` | Shared blank-node shape/report dependencies span independent commits. |

## Unsupported-feature admission update

The feature admission matrix changes eight formerly matching whole-graph
booleans into explicit `unsupported SHACL feature` refusals. The parity ledger
now retains 128 whole-graph passes and records each removed case under
`admission_changes`, with its exact feature and case-specific reason. These
refusals are not conformance passes. The gate logic and its exact inventories
of 37 split disagreements and 58 incremental refusals are unchanged.

| Case | Refused feature |
| --- | --- |
| `core/misc/message-002` | Constraint-triple `sh:message` annotation |
| `core/misc/message-003` | Constraint-triple `sh:message` annotations |
| `core/misc/severity-003` | Constraint-triple `sh:severity` annotation |
| `core/misc/severity-006` | Constraint-triple `sh:severity` override |
| `core/node/uniqueValuesFor-004` | `sh:uniqueValuesFor` |
| `core/property/class-002` | List-valued `sh:class` |
| `core/property/values-001` | Computed `sh:values` |
| `sparql/property/property-sparqlExpr-001` | `sh:sparqlExpr` |

Ordinary shape messages and severities and scalar class parameters remain
admitted. Earlier matching booleans for these eight cases did not establish
support for the refused features. Reproduction uses the pinned suite and the
300-second default timeout shown above; the separate 30-second measurement
snapshot is not the parity gate's ledger.
