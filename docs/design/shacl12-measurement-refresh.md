# SHACL 1.2 measurement refresh

This snapshot refreshes measurement evidence only. It changes no engine,
shapes, harness behavior or write admission policy. All validation uses local
fixtures and disposable stores; no production graph is probed or written.

## Pins and scope

- Quipu source: `5d00d7a541813c6d3368ec0ab5a2793e1696ebb0`.
- Engine: rudof `shacl` 0.3.42, resolved by the source's `Cargo.lock`.
- Test suite: `bbd8296379a019802b014ccf8d8597089bf8354d` in
  [w3c/data-shapes](https://github.com/w3c/data-shapes).
- Normative comparison: [Core Working Draft, 26 November 2026][core] and
  [SPARQL-Related Features Working Draft, 19 November 2026][sparql].
  These are working drafts, not Recommendations. The suite pin is independent
  of the publication dates; this snapshot does not claim complete draft coverage.

[core]: https://www.w3.org/TR/2026/WD-shacl12-core-20261126/
[sparql]: https://www.w3.org/TR/2026/WD-shacl12-sparql-20261119/

The existing `shacl12.py` runner discovers approved entries by following the
manifest, rather than enumerating fixture files. Strict report comparison and
ordered expression results are separate from boolean write verdicts.
`shacl12_parity.py` additionally compares seven independent and atomic split
orders against whole-graph booleans. An operational error is never a SHACL
rejection. Inference actions have no adapter execution API and remain unsupported.

## Reproduction

Use the pinned source, a clean suite checkout and the existing harnesses:

```sh
just shacl12 checkout
just shacl12 build
just shacl12 test
```

Resolve `ADAPTER` to the built `debug/quipu-shacl-conformance` in Cargo's target
directory. Set `SUITE` to the absolute path of
`target/shacl12-suite/shacl12-test-suite/tests`, then run:

```sh
just --command python3 benchmark/public/shacl12.py \
  --suite "$SUITE" --adapter "$ADAPTER" \
  --revision 5d00d7a541813c6d3368ec0ab5a2793e1696ebb0 \
  --output target/shacl12-refresh.json --earl target/shacl12-refresh.ttl \
  --jobs 2 --timeout 30
just shacl12 check --results target/shacl12-refresh.json
just shacl12 control --results target/shacl12-refresh.json
just --command python3 benchmark/public/shacl12_parity.py \
  --suite "$SUITE" --adapter "$ADAPTER" --timeout 30 \
  --output target/shacl12-parity-refresh.json \
  --ledger benchmark/public/shacl12-results/write-parity.json
```

The committed JSON snapshots retain the prior measurement harness output, with
repository and suite paths normalized and the local adapter digest omitted.
The source revision and suite revision above identify this measurement; the
ledger-only publication refresh does not claim a new engine execution. Timeout is an `error` reason in the existing schema;
the measurement summary separates that reason without changing the harness.

## Thirty-second snapshot

The [strict report/expression and independent-write ledger][results] contains
592 unique approved reachable IDs: 274 `Validate`, 276 `EvalNodeExpr` and 42
`Infer`. The ID/action inventory matches the committed baseline inventory.
The passing-ID ratchet is green at all 144 strictly compared passes; its planted
regression control also rejects the deliberately failed baseline ID.

| Measurement | Pass | Fail | Error excluding timeout | Unsupported | Timeout |
| --- | ---: | ---: | ---: | ---: | ---: |
| Strict batch reports / expressions | 144 | 125 | 281 | 42 | 0 |
| Independent single-write boolean | 135 | 36 | 102 | 318 | 1 |

The 318 unsupported write actions are 276 direct expression actions and 42
inference actions; these actions have no write verdict. Errors include adapter
refusals, expected-failure cases without a comparable judgement and comparisons
requiring fixture-scoped blank/triple identity. They are not conformance passes.

The [30-second split-parity ledger][parity30] retains all 274 validation IDs.
It records 135 whole-graph boolean matches, 31 judged split differences and 58
explicit unjudged pairs. `core/complex/shacl-shacl` times out for this combined
probe, so the parity gate reports eight stale-ledger checks. This is an
incomplete timed measurement, not evidence that the corresponding six known
split differences disappeared. The separate independent-write probe also times
out on this case. The strict batch invocation completes without a timeout.

[results]: ../../benchmark/public/shacl12-results/shacl12-rudof-0.3.42.json
[parity30]: ../../benchmark/public/shacl12-results/write-parity-0.3.42-30s.json
