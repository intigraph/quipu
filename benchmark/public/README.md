# Public benchmark evaluation

This directory runs version-pinned, public benchmark material against an
ephemeral Quipu store. It does not use a production graph.

## CI expectations and release reports

`expected-results.json` is the stable regression contract: exact suite pins,
test identities, and expected pass or known failure. CI re-runs the suites and
fails on regressions, unexpected passes, missing/extra cases, or unknown result
states. An intentional behaviour change updates expectations in its reviewed
PR. CI never regenerates that file automatically. Review an explicit author
update with `python3 benchmark/public/expected_results.py --results-dir PATH --write`.

The v2 file groups repeated class and manifest prefixes; each outcome list
still contains every exact test ID. `prove_expected_compaction.py` independently
expands it and checks the canonical v1 SHA-256, suite count and case count in
CI. For the migration, `--legacy OLD.json` additionally checks literal equality
with the archived v1 file from commit `1d3909ff`. Future intentional expectation
changes must also review and update the proof anchor; no gate updates it.

Measured results, source revisions, timestamps and timings are retained in the
`conformance-run-SHA` CI artifact. Release runs publish the report and its
checksum as `conformance-report.tar.gz` release assets. Public docs stage the
latest release's verified report. Missing assets hold public deployment while
the source preview still builds; download or validation failures fail the job.
The release publisher rebuilds docs after publishing the assets. PR previews retain
the committed historical page. The committed `results/` files are historical
fixtures for renderer and expectation tests, not per-commit freshness claims.
Competitor ledgers remain pinned, committed data.

The stamp-provenance CI job and bot artifact contract are retired by this
workflow. Deployment still must retire the old bot, its cron and helper
admission exceptions through the normal reviewed paths. A source change alone
does not prove that retirement or the required seven days without chore PRs.

## SHACL 1.2 passing-ID ratchet

The required Conformance workflow measures all 592 approved, manifest-reachable
Validate, EvalNodeExpr and Infer entries at the suite revision pinned in
`shacl12.py`. `shacl12-baseline.json` commits only the strictly compared passing
IDs and the ID/action inventory fingerprint. It counts complete RDF reports and
ordered expression terms, never boolean-only matches, panics or timeouts.
Infer currently has no execution API and remains explicitly unsupported in the
run artifact; it contributes no passes. This baseline is partial coverage,
not a claim of full SHACL 1.2 conformance.

Reproduce CI with:

```sh
just shacl12 test
just shacl12 checkout
just shacl12 build
just shacl12 measure
just shacl12 check --previous-ref origin/main
just shacl12 control
```

Checkout creates `target/shacl12-suite` once; subsequent measurements reuse the
clean pinned checkout. Results and EARL are written under `target/` and retained
as CI artifacts. CI checks out the suite under the runner's temporary directory
and passes that path to measurement, keeping it outside the restored Rust cache.
The measurement skips independent write-path probes because
this ratchet covers the batch suite actions. The runner uses two workers and a
30-second per-invocation timeout; timeout outcomes cannot satisfy the baseline.

Every baseline ID must still pass: an equal-count replacement fails. New passes
also fail until the author runs `just shacl12 update` and commits the baseline
in the same PR. Updating refuses to drop old passes; CI additionally checks the
target branch's baseline to prevent deleting an expectation to conceal a loss.
The sole exception is `core/node/uniqueValuesFor-004`: its vacuous pass is
retired in favor of the intended unsupported-feature refusal, as explained in
`shacl12-results/write-parity.json`. All other passing IDs remain protected.
The positive-control command first requires a green real measurement, then
plants one failed baseline test in a temporary copy and requires the actual
check command to exit 1 naming that ID. CI runs this control on every run.

## SPARQL 1.1 syntax

The first executable slice scores the W3C RDF Tests SPARQL 1.1 query-syntax
manifest. It includes only Working Group-approved positive and negative syntax
tests. A positive test passes when Quipu's parser accepts it; a negative test
passes when Quipu emits its explicit `SPARQL parse error` diagnostic. Runtime
evaluation errors are therefore not misreported as grammar failures.

```sh
git clone https://github.com/w3c/rdf-tests /tmp/rdf-tests
git -C /tmp/rdf-tests checkout 369a90d1a60c021b746df2e411da0ff36258a758
python3 benchmark/public/sparql11_syntax.py \
  --suite /tmp/rdf-tests/sparql/sparql11/syntax-query \
  --quipu "$(cargo metadata --no-deps --format-version 1 | \
    python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/release/quipu" \
  --output benchmark/public/results/sparql11-syntax.json
```

The output records the suite revision, Quipu revision/version, per-test result,
and totals. The script refuses a dirty or differently pinned suite unless
`--allow-unpinned-suite` is explicit.

## Phase-one benchmark choices

| Layer | Public artifact | Decision |
|---|---|---|
| conformance | W3C RDF Tests, SPARQL 1.1 | Selected; syntax runner implemented here. Query-evaluation manifests are the next slice. |
| performance | WatDiv 0.6 | Selected over LUBM because its query-shape diversity directly tests pathological join shapes; its publisher supplies 10M, 100M, and 1B datasets. |
| extraction | Text2KGBench | Feasible in principle, but not store-only: it requires a frozen model/prompt configuration and ontology-guided triple scorer. Keep it in the Tambo end-to-end phase. |

## SPARQL 1.1 evaluation classes

The evaluation runner discovers the approved tests from the pinned W3C aggregate
manifests and publishes a separate ledger for query evaluation, protocol,
update, entailment, and result formats. Every executable case gets a fresh
temporary SQLite database; no production or developer store is reused.

The runner also starts `quipu-server` for the protocol, update and
result-format cases. It resolves that binary as the `quipu-server` sibling of
`--quipu` unless `--server` names another path, and it does so for every run,
including a single `--class`. Build both binaries; `quipu-server` needs the
`shacl`, `server` and `onnx` features, all enabled by default.

```sh
cargo build --release --bin quipu --bin quipu-server
QUIPU_BIN="$(cargo metadata --no-deps --format-version 1 | \
  python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/release/quipu"
python3 benchmark/public/sparql11_evaluation.py \
  --suite /tmp/rdf-tests/sparql/sparql11 \
  --quipu "$QUIPU_BIN" \
  --output benchmark/public/results/sparql11-evaluation.json
```

Add `--class query-evaluation`, `protocol`, `update`, `entailment`, or
`result-format` to reproduce one independently scored class. A completed run
writes the ledger and exits nonzero if any case has status `error`. A `failed`
case alone leaves the exit status at zero. Use
[`check_regression.py`](check_regression.py) to compare against the baseline.

The separate federated-query runner maps the W3C suite's declared example
endpoints to isolated local Quipu servers and scores all seven approved
`SERVICE` cases:

```sh
python3 benchmark/public/sparql11_federated.py \
  --suite /tmp/rdf-tests/sparql/sparql11 \
  --quipu "$QUIPU_BIN" \
  --output benchmark/public/results/sparql11-federated-query.json
```

This is distinct from `GraphProvider` whole-query fanout. `SERVICE` plans a
remote subquery but shares the operator-configured endpoint declarations and
labels. Variable endpoints are recorded as a deliberate policy deviation,
never omitted from the denominator.

At Quipu `a0fc8fc` and W3C RDF Tests `369a90d1`, the independently reported
results are:

| Class | Passed | Failed/error | Unsupported | Total |
|---|---:|---:|---:|---:|
| query evaluation | 77 | 72 | 19 | 168 |
| protocol | 0 | 0 | 34 | 34 |
| update | 0 | 0 | 37 | 37 |
| entailment | 0 | 0 | 70 | 70 |
| result format | 2 | 1 | 4 | 7 |

Unsupported rows are explicit per test. These results are never combined into
a single compliance score. The table is a historical result at that pin, and its
class-level gaps no longer describe the runner. It now executes HTTP
request sequences (protocol), SPARQL Update, named-graph fixtures, RDF
graph-result comparison and blank-node isomorphism. The runner executes
RDF and RDFS entailment cases and records D, OWL-RDF-Based, OWL-Direct and RIF
cases as unsupported.

The current expected outcomes in
[`expected-results.json`](expected-results.json) (schema v2) are 167 passes plus
one expected failure (`agg-min-02`) for query evaluation, 34 protocol passes,
93 update passes, 10 result-format passes, and 35 entailment passes with 35
expected failures. Those are recorded expectations for the regression check,
not the output of a run.

WatDiv is no longer blocked on a bulk loader. [`watdiv_ingest.py`](watdiv_ingest.py)
loads a pinned WatDiv dataset through `quipu ingest` and reports throughput as
the change in live facts measured before and after, never the parser's triple
count. Do not quote a large-scale comparison until the identical dataset has
been loaded into both Quipu and the comparator with measured counts.

## Claim boundary

This is a parser-conformance score, not a claim of full SPARQL 1.1 compliance.
Protocol, query evaluation, update, entailment, and result-format manifests are
reported as separate classes and must remain separate.

## Baseline result

At Quipu `857bc77f` plus the default-base parser fix and W3C RDF Tests
`369a90d1`, **86/86 approved query-syntax cases pass**. The final two cases both
depended on relative IRI resolution: `IN(1,<x>)` (`syntax-oneof-03.rq`) and a
relative graph IRI in a `CONSTRUCT FROM` query
(`syntax-construct-where-02.rq`). The JSON report carries the complete 86-case
ledger. This number says nothing about query-result correctness; evaluation
manifests are deliberately excluded.
