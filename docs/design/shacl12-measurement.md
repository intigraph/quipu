# SHACL 1.2 measurement

> **Historical measurement.** The engine versions below (0.3.36 baseline,
> 0.3.40 comparison) were current when this was measured. Current main pins
> rudof 0.3.42 (`Cargo.toml`); its ledger is in
> [shacl12-measurement-refresh.md](shacl12-measurement-refresh.md). The counts
> here are kept as recorded and are not re-run against 0.3.42.

The measurement adapter exercises `validate_shapes` and the real `/knot`
handler with identical, absolute RDF terms. It changes neither the production
engine nor the production write gate. The existing SHACL 1.0 ratchet remains
separate.

## Reproduce

Check out `w3c/data-shapes` at
`bbd8296379a019802b014ccf8d8597089bf8354d`. Build the adapter:

```sh
just --command cargo build --locked --features dev-tools --bin quipu-shacl-conformance
just --command python3 benchmark/public/shacl12.py \
  --suite /path/to/data-shapes/shacl12-test-suite/tests \
  --adapter /path/to/quipu-shacl-conformance \
  --revision source-and-engine-version \
  --output verdicts.json --earl draft-earl.ttl
```

The suite checkout must be clean at the requested revision. Discovery follows
`mf:include` and RDF lists, admits only `sht:approved` entries and rejects cycles,
duplicate test identities and graphs outside the suite. At this revision there
are 592 reachable approved tests: 274 validation tests, 276 direct node-expression
tests and 42 inference tests. The independent SPARQL-RL manifest is outside this
root inventory. No file enumeration or remembered suite total supplies the
denominator.

`--inspect <ttl> --base <iri>` exposes the adapter's RDF 1.2 parser for discovery.
It preserves literal datatypes and accepts triple terms and annotations. Python
does not parse the RDF fixtures. `--base` and `--shapes-base` normalize relative
IRIs in their respective documents before either validation path runs.

## Reading the results

The current runner compares whole-graph results as complete RDF report graphs,
including result cardinality, source shapes, typed values, paths, messages and
nested details. Blank report structure nodes are compared up to a shared bijection. Reports
referencing blank or triple terms in the input remain unjudged until their
fixture-scoped identity can be compared.
This is a **strict** comparison: additional engine-generated messages or details
also differ. Only a complete match emits `earl:passed`; boolean-only write
matches still emit `earl:cantTell`. Errors and timeouts remain `cantTell`.

Direct `EvalNodeExpr` actions invoke the pinned engine's parser, compiler and
native evaluator. The expected RDF list is compared with the returned terms,
preserving order unless `sht:ignoreOrder` permits a multiset comparison;
cardinality, datatypes and language tags remain significant. Expected results
never supply the evaluator's answer. Blank-node or triple-term expression
outputs remain unjudged pending fixture-scoped identity comparison.

Use `--batch-only` to measure reports and expressions without independent write
probes. The inventory remains all 592 approved tests; disabled write probes are
explicitly untested. `--report-rdf` on the adapter exposes the complete report
from the same processor used by `Validator::validate`; it is available only in
the existing `dev-tools` build. Production feedback and admission are unchanged.

The write score uses the `single` complete-document mode. Every other mode is
also recorded, with every judged disagreement against whole-graph validation,
even when the whole-graph verdict is itself wrong. Independent split writes
commit separately: rejecting an incomplete prefix can be correct and does not
by itself prove a gate defect. Empty writes, missing verdicts, parser failures,
unsupported-feature refusals, timeouts and expected SHACL failure tests remain
unjudged rather than counting as correct rejection.

An empty data document produces no writes in any split mode. Its write verdict
is therefore unknown, even if whole-graph validation returns `conforms: true`.
The committed ledgers below are historical measurements from before this empty
write safeguard; their recorded counts have not been remeasured with it.

`Infer` actions still have no execution API: neither the pinned engine nor the
inspected 0.3.40 engine supplies an inference-rule processor. These 42 cases
remain explicitly unsupported, including expected failure cases. A processor
implementation or a separately selected dependency is required before the
harness can compare inferred triples. Running ordinary validation and calling
an empty graph an inference result would give false evidence.

## Engine comparison

At the time of this measurement the production pins were 0.3.36. `main` now pins
all three crates at 0.3.42 (see [the refresh](shacl12-measurement-refresh.md)).
The 0.3.40 experiment uses the clean upstream
`rudof-project/rudof` tag `0.3.40`, since crates.io does not publish a matching
`shacl` package. All three direct dependencies (`rudof_rdf`, `rudof_iri`, and
`shacl`) must come from that same tag. Restore both Cargo files after measuring;
the engine upgrade is a separate production change.

A complete W3C pass count still requires inference execution and fixture-scoped
identity comparison for blank-node expression outputs. Boolean agreement is
useful gap evidence but cannot replace those checks.

## Measured verdicts

The baseline is source revision `4a5574d8d1669fabf32a87eb592718995deaf245`
with the adapter instrumentation above. The comparison uses upstream tag 0.3.40
at `c39aceb8d84c1c459d15f1865370dfea96fcebfb`. Separate executable copies were
used for both runs. The [baseline ledger](../../benchmark/public/shacl12-results/shacl12-rudof-0.3.36.json)
and [comparison ledger](../../benchmark/public/shacl12-results/shacl12-rudof-0.3.40.json)
retain every test identity, verdict, unjudged case and split disagreement.
Repetitive per-write diagnostics are omitted from the committed snapshots.

| Section | Approved tests | Whole-graph matches, 0.3.36 | Whole-graph matches, 0.3.40 |
| --- | ---: | ---: | ---: |
| Core excluding targets | 151 | 117 | 117 |
| Targets | 11 | 8 | 9 |
| Node-expression constraints | 8 | 1 | 8 |
| Direct node-expression evaluation | 276 | Untested | Untested |
| SHACL-SPARQL | 98 | 2 | 2 |
| Inference rules, including six validation actions | 48 | 0 | 0 |
| Total | 592 | 128 | 136 |

The eight improvements are `targetWhere-001`, `expression-001`, `expression-002`,
`expression-003`, `nodeByExpression-001`, `nodeByExpression-002`,
`nodeByExpression-003` and `nodeByExpression-004`. No measured whole-graph
boolean verdict regressed. This does not establish a complete SHACL 1.2 pass
count.

Both complete-document paths score 128 matches, 44 mismatches, 102 errors and
318 untested actions on the baseline; the comparison scores 136 matches,
36 mismatches, 102 errors and 318 untested actions. No judged `single` write
disagrees with whole-graph validation. The two 30-second write-path timeouts were
repeated with a 300-second bound and completed; their retry identities are in
the ledgers.

Both engines refuse SHACL-SPARQL through the existing unsupported-feature
guard. The eight validation tests involving node expressions now agree with
their expected booleans, but the 276 direct expression tests still need their
own evaluator route. The 42 inference actions also remain untested. The six
inference-suite validation actions expose missing expected failure/entailment
behavior rather than supporting inference conformance.

Split disagreement exists in 12 baseline cases and 14 comparison cases.
The comparison introduces disagreements in `targetWhere-001`, `expression-002`
and `nodeByExpression-003`, while the disagreement in `nodeByExpression-001`
disappears. Some existing cases concern independent incomplete writes or blank
nodes; the per-mode evidence needs to be classified before changing production
admission. The payload-only positive control still disagrees on `maxCount-001`
in both engines.

Next: add complete report comparison and direct expression/inference execution,
then upgrade the engine separately with SHACL 1.0 regression and memory/latency
measurements. Keep split-parity fixes and public report submission separate.

## Report and expression probe

With the then-production 0.3.36 dependency, a batch-only run at the suite revision
above discovers 592 cases and executes all 276 direct expression actions.
Strict report matches are deliberately separate from the historical boolean
matches above.

| Action | Cases | Complete matches | Differences | Unjudged | Unsupported |
| --- | ---: | ---: | ---: | ---: | ---: |
| Validate | 274 | 12 | 128 | 134 | 0 |
| EvalNodeExpr | 276 | 109 | 0 | 167 | 0 |
| Infer | 42 | 0 | 0 | 0 | 42 |

These are strict harness results, not an official W3C implementation report.
The unjudged expression cases include engine refusals and expected failures;
arbitrary process errors do not establish a normative SHACL failure. Validation
unjudged cases include 32 reports needing fixture-scoped reference identity.
Extra generated report messages/details count as differences under the strict
comparison policy. No inference support is claimed by these measurements.
