# Seeds routed-store lab: blocked at create

This is a disposable source qualification probe, not a production configuration
or rollout. The recorded run uses Quipu
`c29534cf1bc441481de750db354f20402ed802e1`, built with
`--locked --no-default-features --features full`, and Seeds `0.31.18`.
Seeds reports a null build commit; its source revision is UNKNOWN.

## Observed result

The legacy and routed servers start with the same empty logical graphs. The
routed server admits one enrolled owner over verified TLS to a loopback-only
conditional-object witness. Project, ephemeral, provenance, archive and operation
log graphs share that owner. ROOT stays in the legacy file; central reads are on.
The fixture uses fresh synthetic credentials, private temporary directories and
the normal enrollment/fencing CLI. All processes and temporary files are cleaned
up, including on failure.

| Check | Expected | Observed |
| --- | --- | --- |
| Legacy Seeds create | Success | Success, revision 1 |
| Routed Seeds create | Same ID/revision | HTTP 400 before writing |
| One routed member with shared bearer | 200 | 403 composed read denied |
| Two routed members plus implicit ROOT | One routed file plus ROOT | 400: selects 3 graphs, limit 2 |
| Routed member without authority | 403 | 403 |
| `GRAPH ?g` without `FROM NAMED` | 400 | 400 |
| Unavailable owner file | 503 incomplete-read | 403; authorization masks this control |

The first matrix operation fails: Seeds' vocabulary/presence preflight names the
project and ephemeral graphs. `GraphSetDataset::attach_limit` returns
`min(max_owners, 10) + 1`, which is 2 here, while `dataset_plan::plan` compares
that limit to the number of **logical graphs**, including implicit ROOT (3).
One owner containing multiple logical graphs therefore exhausts a physical-file
bound. Raising the configured owner count to hide this mismatch would change
the resource plan rather than qualify the requested one-owner configuration.

Separately, the shared bearer single-member control fails. Source inspection
shows the ordinary `/query` authorization path classifies it as an unprotected
read and attaches no shared-bearer request identity. The composed handler needs
that identity before capture. This cause is inferred from
`src/http_auth.rs`, `src/server/auth.rs` and `src/query_endpoint/composed.rs`;
the observed fact is the 403, not a qualified fix.

Update, CAS claim race, comments, dependencies, ready/list/show, close and history
parity are **NOT RUN**. The timed publish/update pair is **NOT RUN**: the raw
timing arrays are empty, and no p50/p95 or contention acceptance is claimed.
The unavailable-owner 503 remains unqualified. No Seeds source was changed.
The integration boundary needs repair before continuing the matrix and timings.

## Reproduce

Build the exact source pin using the repository's normal Cargo target wrapper:

```sh
just --command cargo build --locked --no-default-features --features full --bin quipu --bin quipu-server
just --command cargo metadata --no-deps --format-version 1
```

Use the reported target directory's `debug` subdirectory below. Python 3.11+
(including `hashlib.file_digest`), OpenSSL and `sd` must be on PATH.

```sh
just --command python3 docs/probes/seeds-routed-lab/probe.py --binaries TARGET/debug --output results.json
```

The probe accepts no service URL: it starts only its own loopback servers.
Normal execution exits 1 on this blocker. To verify this exact blocked baseline,
append `--expect-blocked`; that exits 0 only when legacy create succeeds, routed
create reproduces the 3-versus-2 refusal and the single-member control returns
403. It does not turn the lab result into PASS. A repaired boundary will require
extending the probe through the remaining matrix and timed pair.

The [raw results](results.json) retain each setup command and its duration,
client results, diagnostic HTTP controls, server binary digest and startup
admission evidence. Temporary paths are rendered as `$LAB` and binary paths as
`$BIN`. Command durations include process startup; they are not item-update
latencies. Ephemeral loopback port numbers and synthetic store/epoch identifiers
are retained as observed.
