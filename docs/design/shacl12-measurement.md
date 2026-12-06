# SHACL 1.2 measurement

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

JSON `passed` means agreement with the expected **boolean verdict only**.
It does not establish matching validation results, source shapes, messages,
paths, literal datatypes or blank-node identity. The draft EARL therefore maps
boolean matches to `earl:cantTell`, mismatches to `earl:failed`, and tests without
an execution API to `earl:untested`. Do not submit this draft as a full
implementation report.

The write score uses the `single` complete-document mode. Every other mode is
also recorded, with every judged disagreement against whole-graph validation,
even when the whole-graph verdict is itself wrong. Independent split writes
commit separately: rejecting an incomplete prefix can be correct and does not
by itself prove a gate defect. Empty writes, missing verdicts, parser failures,
unsupported-feature refusals, timeouts and expected SHACL failure tests remain
unjudged rather than counting as correct rejection.

Direct `EvalNodeExpr` and `Infer` actions have no execution API in this adapter;
they are unsupported by the measurement route. This is not a claim that the
underlying engine lacks these features. Validation tests using node expressions
or new targets still run through both real validation paths.

## Engine comparison

The production pins remain at 0.3.36. The 0.3.40 experiment uses the clean upstream
`rudof-project/rudof` tag `0.3.40`, since crates.io does not publish a matching
`shacl` package. All three direct dependencies (`rudof_rdf`, `rudof_iri`, and
`shacl`) must come from that same tag. Restore both Cargo files after measuring;
the engine upgrade is a separate production change.

A complete W3C pass count still requires report-term comparison and dedicated
execution of direct node-expression and inference actions. Boolean agreement is
useful gap evidence but cannot replace those checks.
