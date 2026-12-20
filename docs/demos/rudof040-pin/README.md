# Rudof 0.3.40 dependency qualification

> **Superseded by 0.3.42.** The git pin below had no version requirement, so
> crates.io refused to publish quipu-ai 0.19.14 and 0.19.15. The three crates
> now use crates.io `=0.3.42`, the first release all of them share. Upstream
> changes from 0.3.40 to 0.3.42 are an opt-in valid/invalid subgraph sink
> (`ShaclConfig::with_valid_sink`, unused by quipu) and an `is_isomorphic` fix
> in `rudof_rdf` for RDF 1.2 graphs (not called by quipu). Validation code paths
> quipu uses are unchanged. After the move, `shacl12_engine` (4 tests), the
> SHACL-filtered library tests (257 passed, 1 ignored) and the
> `quipu-shacl-conformance` unit tests (12) pass, and
> `cargo package --locked --no-verify` succeeds. CI now runs that packaging
> check on non-draft pull requests when classification succeeds and
> selects the check job (`ci_check=true`).

The SHACL engine and both direct RDF dependencies use upstream tag `0.3.40`,
revision `c39aceb8d84c1c459d15f1865370dfea96fcebfb`. A matching `shacl` package
is not published on crates.io. The exact git revision keeps the three packages
and their upstream workspace dependencies together. Native, Python and WASM
consumer lockfiles retain this source identity.

## Validation

The SHACL 1.2 measurement adapter from PR #1516, revision
`78262b0168aed89630153499c73a6aff0eb3a719`, was temporarily applied to both
builds. The production adapter and write gate were restored afterward.
The W3C suite was clean at `bbd8296379a019802b014ccf8d8597089bf8354d`.

| SHACL 1.2 Validate actions | 0.3.36 | 0.3.40 |
| --- | ---: | ---: |
| Matching boolean verdicts | 128 | 136 |
| Mismatches | 44 | 36 |
| Unjudged errors | 102 | 102 |

These are boolean verdict matches, not complete validation-report conformance.
Direct node-expression and inference actions remain untested by this adapter.
The improved cases are `targetWhere-001`, `expression-001` through
`expression-003`, and `nodeByExpression-001` through `nodeByExpression-004`.
No previously matching whole-graph boolean verdict regressed.
The [per-case ledger](verdicts.json) retains all 274 validation action identities
and both complete-document paths' before/after judgements.

The separate SHACL 1.0 harness at suite revision
`9c863967bceaef1a87c24e4dd761eda763823120` retains all 98 Core matches;
the 22 SHACL-SPARQL cases remain explicitly unsupported. The existing
unsupported-feature and cycle guards remain in place.

Consumer regression tests exercise conditional `sh:targetWhere` selection,
required-property rejection, and Unicode string lengths measured in characters.
Run them with:

```sh
just test --locked --no-default-features --features shacl --test shacl12_engine
just test --locked --no-default-features --features shacl --lib shacl
```

## Resource comparison

The same repository-share producer fixture was copied before measurement:
413,882 triples, 83,521,466 bytes of `export.nt`, and 314,454 bytes of shapes.
Each fresh process ran `quipu validate --shapes shapes.ttl --data export.nt`
with `RAYON_NUM_THREADS=2`, measured by GNU time. Both binaries used the
unoptimized dev profile with debug information disabled and only `dev-tools`
enabled. This measures standalone validation, not a producer unit or server.

Initial samples overlapped compilation and are retained only as observations:
0.3.36 used 4,540,048 KiB peak RSS and 36.40 seconds; 0.3.40 used
4,541,708 KiB and 43.88 seconds. Both returned success. These samples do not
establish a latency regression or improvement.

The sequential repeat after compilation produced:

| Engine | Peak RSS (KiB) | Wall time (seconds) | Exit status |
| --- | ---: | ---: | ---: |
| 0.3.36 | 4,516,872 | 44.10 | 0 |
| 0.3.40 | 4,507,076 | 35.58 | 0 |

All four processes returned identical validation output. Peak memory is
effectively unchanged. The host was shared and library tests overlapped the
repeat; the observed time variation does not establish a speedup.

Qualification also passed 254 SHACL-filtered library tests (one ignored) and
eight selected integration tests covering the engine, subclass targets,
retraction rejection and SHACL configuration.

Rollback is an ordinary source revert restoring the previous pins and all four
consumer lockfiles. This qualification performs no deployment.
