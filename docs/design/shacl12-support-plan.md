# SHACL 1.2 support plan

Status: design, 2026-12-13. Tracking item `aegis-uig` (Stiwi 2026-12-06: "plan
for shacl 1.2 support and execute"). This page brings together the gap analysis
recorded on `aegis-vno1` (malcolm, 2026-12-10, against source `5d00d7a5`), the
ranking recorded there (dearing, 2026-12-10), and what has landed since. Status
claims below were checked against source `01e8f873`. Where this page and a later
measurement ledger disagree, the ledger wins.

It plans, and changes no behavior. Every behavior change below is its own pull
request with its own acceptance test.

## Rules for every slice

- **Measure, then admit, then change.** The 1.2 suite ledger and the feature
  admission matrix come before any change to validation behavior.
- **Enforced or refused, never ignored.** A 1.2 term that Quipu does not
  evaluate is refused where shapes enter (`src/shacl_unsupported.rs`,
  `src/shacl_feature_matrix.rs`). A slice that adds a feature removes that
  term from the matrix in the same pull request, and only once its tests pass.
- **One production validation change per Quipu release,** never during a
  blackout window.
- **Write admission does not move silently.** `Warning`/`Info` admission and
  the meaning of `conforms` change only with a separate ruling. Report fields
  can be added as metadata without changing admission.
- **The incremental write gate stays sound.** A feature that only whole-graph
  validation evaluates correctly is declared atomic-only
  (`src/shacl_write_paths.rs`) until a split-order test proves the incremental
  path.
- **Upstream first.** Quipu evaluates shapes through rudof (`shacl`,
  `rudof_rdf`, `rudof_iri`, pinned `=0.3.42` in `Cargo.toml`). A missing
  component belongs upstream in rudof. A Quipu-only engine is not planned.

## Baseline

| Fact | Value | Source |
| --- | --- | --- |
| Engine | rudof `shacl` 0.3.42 (crates.io) | `Cargo.toml`, #1562 |
| Suite | w3c/data-shapes `bbd82963`, 592 approved reachable IDs: 274 `Validate`, 276 `EvalNodeExpr`, 42 `Infer` | `shacl12-measurement-refresh.md` |
| Strict report/expression comparison | 144 pass, 125 fail, 281 error, 42 unsupported | same |
| Independent single-write boolean | 135 pass, 36 fail, 102 error, 318 unsupported, 1 timeout | same |
| Split-order parity (30 s) | 135 matches, 31 judged split differences, 58 unjudged | `write-parity-0.3.42-30s.json` |
| CI ratchet | the 144 passing IDs may not regress | `shacl12_ratchet.py`, #1523 |
| Feature admission | 19 predicates and 9 classes refused (list below), plus the SHACL-SPARQL set | `shacl_feature_matrix.rs`, #1593 |

The "609/609" figure quoted for other engines counts a different suite
revision. Quipu's figures are against the 592 IDs reachable at `bbd82963`.

Refused today (`shacl_feature_matrix.rs`):

- **Predicates:** `singleLine`, `someValue`, `memberShape`, `minListLength`,
  `maxListLength`, `uniqueMembers`, `rootClass`, `uniqueValuesFor`,
  `condition`, `values`, `shape`, `sparqlExpr`, `bodyExpression`, `rule`,
  `construct`, `dataGraph`, `shapesGraph`, `conformsToShapesGraph`,
  `entailment`.
- **Classes:** `ShapeClass`, `SPARQLConstraintComponent`, `SelectExpression`,
  `SPARQLExprExpression`, `SPARQLFunction`, `ListParameterExpressionFunction`,
  `SPARQLTarget`, `SPARQLTargetType`, `SPARQLRule`.
- **Reified constraints:** reified `severity`/`message`/`deactivated` on a
  constraint triple.
- **SHACL-SPARQL** (`shacl_unsupported.rs`): `sparql`, `select`, `ask`,
  validators, `SPARQLConstraint`, `ConstraintComponent`.

None of the 40 loaded shape sets uses an active 1.2 term (text audit
2026-12-10). No loaded set needs converting.

## Feature status

Normative references are the working drafts
[SHACL 1.2 Core, 2026-11-26](https://www.w3.org/TR/2026/WD-shacl12-core-20261126/)
and [SHACL 1.2 SPARQL, 2026-11-19](https://www.w3.org/TR/2026/WD-shacl12-sparql-20261119/).
They are drafts, not Recommendations, so this table is revisited when they move.

| Feature | Status in Quipu | Where |
| --- | --- | --- |
| SHACL 1.0 Core constraints, ordinary paths | Supported (not full conformance) | `src/shacl.rs` delegates to rudof |
| Node expressions, generalized `targetNode`, dynamic `deactivated` | Partial: evaluated; atomic-only on the write gate; incremental target completeness unproved | rudof `node_expr`; `shacl_write_paths.rs`; `shacl_focus_reach.rs` |
| `targetWhere` | Partial: atomic-only | rudof `targets/where_shape.rs` |
| `subsetOf`; pair constraints with path operands | Partial: `subsetOf` takes a path; `equals`/`disjoint`/`lessThan*` take an IRI, and a non-IRI operand is refused | rudof `ast/component.rs`; `src/shacl_feature_matrix.rs` |
| `reifierShape`, `reificationRequired` | Partial: atomic-only | rudof `shape_based/reifier_shape.rs` |
| Integer `sh:order` | Supported | rudof `non_shape/order.rs` |
| `Trace`/`Debug` severities | Partial: parsed; `conforms` counts Violation/Warning; admission blocks on Violation only | `src/shacl.rs` |
| `uniqueLang` with directional literals | Unproved | rudof `unique_lang.rs` |
| `name`/`description`/`codeIdentifier`/`unit`/... | Kept as metadata only | registry keeps the source |
| `singleLine`, `someValue` | Missing, refused | |
| `ShapeClass`, explicit `sh:shape` targets | Missing, refused; vocabulary discovery doesn't see them | `src/vocabulary.rs` |
| `memberShape`, `min/maxListLength`, `uniqueMembers` | Missing, refused | |
| `closed sh:ByTypes`; list-valued `class`/`datatype`/`nodeKind` | Missing, refused (the matrix now detects both forms, including empty and cyclic list heads) | `src/shacl_feature_matrix.rs`; rudof `closed.rs`, `class.rs` |
| `TripleTerm` node kind | Missing, refused | `src/shacl_feature_matrix.rs`; rudof `node_kind.rs` |
| `rootClass`, `uniqueValuesFor` | Missing, refused | |
| `values`, `condition`; computed (blank-node) `defaultValue` | Missing, refused | `src/shacl_feature_matrix.rs` |
| Plain `defaultValue` (IRI or literal) | Kept as metadata only; admitted | `src/shacl_feature_matrix.rs` |
| Reified per-constraint severity/message/deactivated | Missing, refused | |
| `conformanceDisallows`, `used*` report fields, incomplete-data reports | Missing | rudof report; `ValidationFeedback` |
| `dataGraph`/`shapesGraph` selection, imports | Missing, refused | `resolve_validation_shapes` |
| SHACL-SPARQL constraints and components | Missing, refused | `shacl_unsupported.rs` |
| SPARQL node expressions and functions | Missing, refused | |
| Rules (`Infer`, 42 tests) | Missing, refused (`sh:rule`, `sh:SPARQLRule`, `sh:construct`); upstream rudof design exists, no inference pass | `src/shacl_feature_matrix.rs`; `shacl12-inference-rules.md` |

### Structural acceptance is not engine support

A term that passes admission is not thereby evaluated, and a refused term is not
thereby unsupported by rudof. The table records the evidence for each gate as of 2026-12-19.

| Gate | Status on `main` | Fixture evidence |
| --- | --- | --- |
| Admission refusal of an unevaluated term | Implemented. Each matrix term has a named refusal; metadata and lookalike literals pass | `src/shacl_feature_matrix_tests.rs` (`feature_matrix_each_term_has_a_named_refusal`, `feature_matrix_identity_and_metadata_controls`) |
| Node expressions on the write gate | Partial. Native expressions run on atomic whole-graph checks with rudof 0.3.42. SPARQL expressions are refused | `src/shacl_write_paths.rs`, `tests/shacl12_engine.rs` and 276 `EvalNodeExpr` cases in `benchmark/public/shacl12-results/shacl12-rudof-0.3.42.json` |
| Complete incremental coverage per feature family | Intended, not implemented. Expression and dynamic-target writes on graphs with prior history return `CannotVerify` and roll back. See slice 12 | `shacl12-write-parity.md` records 58 unjudged refusals |
| Expression and report identity (`used*` fields, incomplete-data reports) | Intended, not implemented | None yet |
| Inference rules | Intended, not implemented. Rule terms are refused at admission and no `Infer` case runs | The matrix tests cover refusal. The ledger records 42 unsupported `Infer` cases |
| Shape version on validation feedback (`shape_tx`) | Open. As-of shape reads are available separately | No feedback fixture yet. See `shape-versioning.md` |

No row changes a default or activates a feature.

Fluent valid-time and retention gates are tracked separately in
[fluents-v1-contract.md](fluents-v1-contract.md#activation-and-implementation-gates).

## Slices

The order is dearing's ranking of 2026-12-10, adjusted only for what has landed
since. Each slice is one pull request unless stated. "Acceptance" is the test
that must pass before the slice merges. Every behavior slice also keeps the
1.0 conformance gate, the 1.2 ratchet and the feature-matrix corpus green.

### Landed

| Slice | Pull request | Acceptance it met |
| --- | --- | --- |
| 1. Measurement refresh | #1592 | Pinned source/engine/suite; stable IDs; timeouts separate from failures |
| 3. Feature admission matrix | #1593 (`aegis-xyf`) | One refusal fixture per active term; all loaded sets still load; registry and request paths atomic |
| Ratchet | #1523 | A planted regression fails CI |
| Write-gate parity ledger | `aegis-uig.4` | Split orders compared to whole-graph booleans |
| Expression execution in the adapter | #1518 | 276 `EvalNodeExpr` tests execute |

### Next, in order

1. **Report-term comparison gaps** (rank 3). Compare reports with
   fixture-scoped blank-node and triple-term identity, and judge expected-error
   tests.
   Acceptance: for every comparison family, one deliberately wrong report
   fails and the right one passes. EARL marks `passed` only for exact judged
   matches. The 281 `error` count falls and the passing set only grows (ratchet).
2. **Vocabulary for `ShapeClass` and explicit `sh:shape` targets** (rank 4).
   Teach `src/vocabulary.rs` and share import/export which classes a
   `ShapeClass` or explicit target sanctions, then lift the refusal.
   Acceptance: a class targeted only through `ShapeClass` survives load,
   share and import; an unknown class is still refused; the pinned suite cases
   for both target forms pass on whole-graph validation; the incremental path
   stays atomic-only.
3. **`sh:singleLine`** (rank 5). Upstream component in rudof, then a pin bump.
   Acceptance: the pinned suite cases plus CR, LF and CRLF boundaries and
   `singleLine false` pass; the loaded-set corpus replays unchanged.
4. **`sh:someValue`** (rank 6).
   Acceptance: zero, one and several candidate values and a nested shape pass;
   split-order parity matches whole-graph; the incremental path stays refused
   until that parity holds.
5. **Report severity and conformance fields, metadata only** (rank 7).
   Acceptance: each severity with an explicit `conformanceDisallows` set yields
   the exact report; the write gate's admit/refuse decision is unchanged for
   every severity, proved by a test that pins today's admission per severity.
6. **`memberShape`, then list length and `uniqueMembers`** (rank 8, two PRs).
   Acceptance: empty, proper, cyclic and malformed lists; traversal is bounded;
   suite cases pass.
7. **Pair constraints with path operands** (rank 9).
   Acceptance: forward, inverse and sequence operands; the existing IRI
   behavior of `seeds-gate`'s `sh:equals` is unchanged; split-order parity
   holds; no cross-graph read.
8. **List-valued `class`/`datatype`/`nodeKind` and `closed sh:ByTypes`** (rank 10).
   They are now refused at admission (`src/shacl_feature_matrix.rs`); this
   slice lifts that refusal once they are evaluated.
   Acceptance: each list member and a malformed list; inherited-property cases
   for `ByTypes`; every loaded set still loads.
9. **`values`, `defaultValue`, `condition`, whole-graph only** (rank 11).
   Acceptance: computed value lists, a missing focus node, and error versus
   false conditions; stored data is never mutated; declared atomic-only.
10. **RDF 1.2 term fidelity, then reified constraint metadata** (rank 12, two PRs).
    Acceptance: triple terms and directional literals round-trip with
    identity; `uniqueLang` respects direction; reified annotations report
    their exact source.
11. **`rootClass`, then `uniqueValuesFor`** (rank 13, two PRs).
    Acceptance: inherited class cases; duplicates across focus nodes,
    including after delete and replace; a bounded contract for global
    uniqueness on the write gate.
12. **Incremental planning for expressions and dynamic targets** (last).
    One feature family per PR.
    Acceptance: for that family, every split order matches the final
    whole-graph verdict, with resource bounds, and `CannotVerify` rolls back.

### Separate tracks

- **Dataset selection and imports.** Local graph selection comes first.
  Imports and any network fetch need their own authorization. W3C
  data-shapes #1476 (whether SHACL-SPARQL sees data and shapes graphs together
  with their names) needs a pinned decision first, because Quipu stores per
  named graph.
- **SHACL-SPARQL constraints, then custom components, then SPARQL node
  expressions.** The existing 22-case SHACL-SPARQL gate must pass before the
  refusal lifts (`aegis-1c8q`).
- **Rules (`Infer`, 42 tests).** An upstream rudof rules processor,
  then Quipu adoption, as designed in `shacl12-inference-rules.md`
  (`aegis-uig.3`). Rules never run inside ordinary validation.

## Open questions

- **Suite revision.** Moving from `bbd82963` to the current suite head
  changes the denominator. Re-pin and re-measure in one ledger PR before
  comparing with other engines' EARL reports.
- **Publishing an EARL report.** Add Quipu's report to w3c/data-shapes once the
  report-term gaps are closed, so the published numbers are judged comparisons.
- **Stale children.** `aegis-uig.1` (pin 0.3.40) was superseded by the
  0.3.42 crates.io pin (#1562). `aegis-uig.2` was delivered in part by #1518;
  its remaining work is the next slice above.
