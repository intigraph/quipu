# SHACL 1.2 inference rules in rudof

Status: design proposal, 2026-12-06. No rules processor or upstream contribution
is delivered by this document. The proposed first change needs an upstream issue
and implementation before it can become a pull request.

## Recommendation

Add an explicit, in-memory inference operation to rudof's `shacl` crate. Start
with SPARQL rules and a correct fixed-point scheduler. Reuse the existing target,
condition-validation, and node-expression machinery in later increments. Keep
inference separate from ordinary validation until entailment integration is
implemented and tested.

Do not implement the feature inside Quipu or substitute Quipu's RDFS closure for
the W3C rule programs. Quipu can adopt a released rudof API afterward. When this
proposal was written (2026-12-06), Quipu pinned `shacl` 0.3.36 with default features disabled.
`main` now pins `shacl`, `rudof_rdf` and `rudof_iri` at exactly 0.3.42, still with
default features disabled (`Cargo.toml`). This proposal changes neither the pin
nor write-time validation behavior.

Status on `main`: no inference pass exists. Shape admission refuses rule
constructs (`sh:rule`, `sh:SPARQLRule`, `sh:construct`, `sh:entailment`) in
`src/shacl_feature_matrix.rs`, with a named refusal per term in
`src/shacl_feature_matrix_tests.rs`. Everything below that describes placement,
scheduling, fixtures and pull requests is intended behavior.

## Source baseline and measured scope

Inspected the remote default branch on 2026-12-06:

| Source | Revision | Observation |
| --- | --- | --- |
| [rudof](https://github.com/rudof-project/rudof/tree/2bc0499c1e20e3e2fd4289c4a446e149dc7ef268) | `2bc0499c1e20e3e2fd4289c4a446e149dc7ef268` | Default branch is `master`; workspace version is 0.3.43. |
| [W3C data-shapes](https://github.com/w3c/data-shapes/tree/bbd8296379a019802b014ccf8d8597089bf8354d) | `bbd8296379a019802b014ccf8d8597089bf8354d` | `gh-pages`; includes the inference specification and fixtures. |
| rudof's data-shapes submodule | `a7f5f90686fcc4d023834d07e100d1fda6814a58` | Does not contain the current `tests/inference-rules/` directory. |

These are public source revisions, not measurements of installed software.
The inspection found no rule AST, inference operation, or `sht:Infer` runner in
the inspected SHACL source. `ASTSchema` holds shapes, prefixes, and a base IRI.
`ManifestWalker` discovers `Validate` and `EvalNodeExpr` entries only.

At the W3C revision above, recursive traversal of
`tests/inference-rules/manifest.ttl` reproduces the target of **42 approved Infer
cases**, plus **6 Validate cases**. The top-level directory contains 36 Infer
and 6 Validate cases; the included `rdfs/` manifest adds six Infer cases.
An additional approved fixture, `rdfs/rdfs1.ttl`, exists on disk but is not
reachable from that manifest. A directory scan therefore overcounts the Infer
suite as 43. See the [complete inventory](shacl12-inference-inventory.md).

All 49 fixture manifests parsed with PyOxigraph 0.5.13, including the unlisted
fixture. RDFLib 7.4.0 fails on
`run-once-example.ttl`, which contains RDF 1.2 triple terms. This is an inventory
parser limitation, not a rule execution result. No inference pass rate was
measured, and parsing fixtures does not establish rudof conformance.

## What the fixtures require

| Capability | Representative cases | Consequence |
| --- | --- | --- |
| Global and shape SPARQL rules | `global-symmetric`, `rectangle-simple`, `multiple-rule-types` | Discover rules independently of shapes; bind `this` only for shape rules; choose one supported type. |
| Prefix declarations | `rectangle-prefixes` | Resolve SHACL declarations and query prefixes; Turtle prefixes alone are insufficient. |
| Targets, conditions, deactivation | `rectangle-condition`, `deactivated-shape`, `condition-shape-class-superclass` | Recompute against the current evaluation graph; distinguish a false condition from evaluation failure. |
| Layers and ordering | `same-order`, `rule-order-visibility`, `layers-decimal` | Compare integer/decimal values numerically; isolate equal-order rules and each focus node. |
| Iteration and run-once | `layers-example`, `run-once-shared-shapes`, `run-once-blank-node-feed` | Track executions by rule identity; deduplicate overlapping targets; detect actual new triples. |
| Triple rules | `TripleRule-cross-product`, `TripleRule-global`, `TripleRule-example-childCount` | Evaluate node expressions, defaults, and the Cartesian product; globals have no focus node. |
| Triple validity and failure | `TripleRule-skips-ill-formed`, `TripleRule-failure` | Skip invalid generated RDF triples; propagate node-expression evaluation failures. |
| Rule templates | Four `SPARQLRuleTemplate-*` cases | Parse parameter declarations, required/optional bindings, and query prefixes. |
| Derived and temporary triples | Three `expectedPredicate-*` cases, `temp-triples-example` | Track origin separately from graph membership so cleanup preserves independently inferred triples. |
| Base graph access | `base-graph` | Expose immutable base data through `urn:graph:base`, alongside the evaluation graph. |
| Rule sets and entailment | Five `rules-entailment-*` cases | Select and compose rule sets before validation; do not execute unrelated rules. |
| Custom processor refusal | Three `ruleProcessor-unknown-*` cases | Resolve included rule sets and fail on unsupported processor declarations. |
| RDFS rule programs | Six included `rdfs/*` cases | Execute supplied SPARQL rules and separate input files; no built-in RDFS shortcut. |
| RDF 1.2 output | `run-once-example` | Preserve triple terms and compare blank-node structures correctly. |

The [pinned W3C specification](https://github.com/w3c/data-shapes/blob/bbd8296379a019802b014ccf8d8597089bf8354d/shacl12-inference-rules/index.html)
defines the execution contract used here. Older SHACL-AF implementations are useful
references, but their ordering and iteration behavior needs a fresh comparison.

## Placement in the current workspace

| Area | Existing source | Proposed responsibility |
| --- | --- | --- |
| Vocabulary | `rudof_rdf/src/rdf_core/vocabs/` | Rule, rule-set, processor, and `sht:Infer` terms. |
| Parsing | `shacl/src/rdf/`, `shacl/src/ast/schema.rs` | A rule-set parser and AST preserving identity, metadata, and shape links. |
| Compilation | `shacl/src/ir/schema.rs`, `shacl/src/ir/node_expr.rs` | Compile triple expressions and condition shapes; validate rule metadata. |
| Execution | New `shacl/src/rules/` | Scheduler, inference state, limits, typed errors, and rule executors. |
| Query backend | `rudof_rdf/src/rdf_impl/oxigraph/in_memory.rs` | Typed CONSTRUCT output, parsed queries, real pre-bindings, and explicit datasets. |
| W3C harness | `shacl_testsuite/src/manifest/`, `shacl_testsuite/src/runner/` | Infer input/result parsing and a distinct inference outcome. |
| Test registration | `shacl/tests/shacl_testsuite.rs` | Register Infer cases alongside existing kinds without silently blessing failures. |
| Public API | `rudof_lib/src/api/shacl/` | An explicit inference builder after the core API settles. |
| Validation integration | `shacl/src/validator/` | A later entailment preprocessing step using the inferred union. |

Use the existing consolidated `shacl` crate. The older `shacl_ast` and
`shacl_validation` crate layout does not describe this baseline. No new crate is
needed initially. Updating the W3C submodule also introduces unrelated suite
changes; review and classify those separately from adding Infer support.

The current `QueryRDF::query_construct` returns a serialized string. The in-memory
implementation returns empty output when its query store is absent. The processor
must initialize that store explicitly and propagate errors. Prefer a typed query
adapter; repeated serialize/parse cycles risk blank-node identity and format loss.
`RdfData` can also aggregate endpoints, so the initial operation should accept an
explicit local graph rather than silently executing against remote sources.

`IRNodeExpr::evaluate` currently requires a focus term. Global triple rules require
evaluation without one. Add a deliberate optional-focus path; do not invent a
sentinel RDF node that could escape into results. Existing condition-validation
caches and target indexes also need renewal when the evaluation graph changes.

## Execution contract

Proposed API shape, subject to upstream agreement:

```text
compile_rules(shapes_graph, selection) -> CompiledRuleSet | CompileError
infer(base_graph, compiled_rules, limits) -> InferenceResult | InferenceError
InferenceResult = inferred_graph + execution_counts
```

Keep base and shapes graphs immutable. Maintain an inference graph separately;
the evaluation graph is their specified union, not every graph in a dataset.
Return only inferred triples absent from the base graph. Publish the result only
after successful execution; limits and query failures must not look like success.

For each layer in ascending numeric order:

1. Compute the layer's expected derived triples once.
2. Execute run-once rules in ascending order groups.
3. Iterate ordinary rules, in ascending order groups, until no new triples appear.
4. Remove derived triples and their annotations unless rules also inferred them.

After all layers, remove temporary triples and their annotations. Never delete
base data during cleanup. Represent base, derived, temporary, and inferred origins
explicitly; membership in multiple origins must survive removal of one origin.

Every rule in an equal-order group reads the same snapshot. Compute its deduplicated
focus-node set from non-deactivated linked shapes and conditions at that snapshot.
Each focus-node execution reads that same snapshot. Union all group output before
advancing to the next group. A shape rule with no targets executes zero times; a
global rule executes without a focus binding. Shared rules execute once per
distinct focus node, irrespective of the number of linking shapes.

Use decimal arithmetic already available through `rust_decimal`, with checked
conversion and explicit rejection for unsupported numeric ranges. Do not sort
lexically or convert order/layer values to floating point. Apply bounded iteration
and output limits because blank-node-generating CONSTRUCT rules need not terminate.

Parse queries before execution. Use parsed-query bindings for `this` and template
parameters rather than replacing text inside strings, comments, or variable names.
Keep base-graph naming separate from caller-supplied named graphs. The initial
backend should use local data and the existing feature boundaries.

Unsupported active rule types, processors, or selected features produce a typed
failure. Multiple types permit one supported interpretation; they do not require
executing the same rule twice. A failure expected by a W3C fixture must exercise
its intended error path, not accidentally pass because all inference is unsupported.

## First upstream pull request

Proposed title: `feat(shacl): add an explicit SPARQL rules inference operation`.
Open an upstream feature issue first, following
[rudof's issue policy](https://github.com/rudof-project/rudof/blob/2bc0499c1e20e3e2fd4289c4a446e149dc7ef268/dev-docs/contributing/issues.md).
Agree on the subset and API there before making the public contribution.

Keep the first implementation to default-layer SPARQL rules: explicit inference,
global and shape execution, existing class targets, prefix resolution, boolean
deactivation, equal-order snapshot isolation, fixed-point iteration, and limits.
Reject selected layers, conditions, run-once, triple rules, templates, derived
triples, and custom processors until their implementations exist. Do not reject an
irrelevant vocabulary term merely because it appears somewhere in the data graph.

Use ten W3C fixtures as the first acceptance set:

| Expected success | Expected rule failure |
| --- | --- |
| `rectangle-simple`, `rectangle-prefixes`, `rectangle-deactivated` | `SPARQLRule-syntax-error` |
| `deactivated-shape`, `global-symmetric`, `same-order` | `unknown-rule-type` |
| `SPARQLRule-focus-nodes-isolated`, `multiple-rule-types` | |

Add local tests for base immutability, no partial output on error, limit exhaustion,
query-store initialization, unsupported-feature errors, and blank-node identity
across iteration. Demonstrate those failures before implementation. Verify that
the syntax-error fixture reaches the query parser, not unsupported-feature refusal.

Estimated size: **1,000–1,400 hand-written Rust lines**, including the Infer adapter
and tests, spread over small modules; fixture data and documentation are additional.
This is a planning estimate, not a measured patch. If the typed query adapter
requires a broad backend change, split it into a preparatory PR with regression
tests before the processor PR. Do not expand the first PR to claim all 42 Infer cases.

Pin or deliberately update the W3C submodule and retain its license attribution.
Parse `mf:action` data/shapes locations independently, relative to the manifest.
Support inline triple lists, `rdf:nil`, external result graphs, and `sht:Failure`.
Compare the inferred delta by graph isomorphism, including RDF 1.2 triple terms;
never compare blank-node labels or serialize-and-sort output strings.

Focused commands for the implementation, to be run in rudof:

```sh
cargo test -p shacl --test inference_rules
cargo test -p shacl_testsuite --test infer_manifest
cargo test -p shacl --test shacl_testsuite -- rectangle-simple
cargo test -p shacl --test shacl_testsuite -- SPARQLRule-focus-nodes-isolated
cargo test -p shacl --no-default-features --lib rules
```

These are proposed test targets; they do not exist at the inspected revision.
Run native and WebAssembly feature checks required by rudof before publication.
Update its manual, crate README, and Unreleased changelog for the new operation.
Keep existing validation and node-expression cases green. Do not rewrite the
failure baseline to conceal newly failing cases.

## Subsequent increments and completion evidence

1. Add conditions, explicit ordering/layers, base graph access, and run-once
   scheduling. Reuse the six included RDFS cases as multi-iteration controls;
   run the unlisted `rdfs1` fixture explicitly as an additional control.
2. Add triple rules, optional-focus expressions, product generation, and template
   parameter compilation. Exercise positive results and intended failure paths.
3. Add expected-derived/temporary triple lifecycle, RDF 1.2 annotations, and
   rule-set selection and validation entailment. Preserve origin during cleanup.
4. Add the library/CLI integration and downstream adoption after the API settles.

At each increment, publish the exact upstream revision, suite revision, complete
entry-level results, and categorized unsupported cases. Keep Infer and Validate
denominators separate. Full acceptance needs an implemented and tested upstream
PR, not just this design, fixture parsing, or a renamed skipped category.
