# Seeds routed-store lab: comment retrieval still differs

## Current-main acceptance harness

`acceptance.py` extends this fixture for the phase-four lab. It checks comment retrieval
and the six-fact parent join before substring/search and the remaining matrix.
It checks the explicit Seeds 0.33.0 history refusal separately from history
parity. Operations use the central `/query` and `/update` client path; only the
history refusal selects a private graph-set profile. This does not qualify the
opt-in graph-set client's receipt/recovery protocol.

The timing arms each use 20 distinct items, 20 idle updates and 20 concurrent
loaded updates against one synthetic 20,000-fact ROOT publication. Distinct
items avoid measuring competing item revisions. Both arms use the same client
workload. Start/end offsets establish overlap. Failed updates remain raw
observations and cannot supply successful-update percentiles. The ROOT write's
terminal reply and a subsequent fact count are retained. The legacy publish
must actually exceed 30 seconds; payload size alone is not proof.

The initial setup attempt is preserved in [setup-pause-results.json](setup-pause-results.json):
substring backfill refused during its scheduled UTC minute 10–20 pause.
No matrix or timing row ran in that attempt. The retry uses the normal
scheduled admission window, without changing the server's pause policy.

```sh
just --command python3 docs/probes/seeds-routed-lab/acceptance.py \
  --binaries TARGET/debug --seeds-client SEEDS_TARGET/debug/sd \
  --quipu-sha FULL_QUIPU_SHA --seeds-sha FULL_SEEDS_SHA \
  --output docs/probes/seeds-routed-lab/results.json
just --command python3 -m unittest discover \
  -s docs/probes/seeds-routed-lab -p 'test_*.py'
```

## Historical blocked runs

This is a disposable source qualification, with no production configuration or
rollout. Acceptance remains **BLOCKED**. The two initial server failures are
resolved; comment creation is acknowledged on both servers, but the composed
comment-family join returns an empty successful result on routed storage.

## Pins and fixture

- Main server: `31e5631dd418260461121626ff42ca8032df078e` (#1440).
- Separate substring server: `592552f7437857fffc724833e63739b6b828e1a0`
  (#1442 head, not merged at the source fetch).
- Seeds source: `ab17b41a28cff68c3cfde6ed8328a59b52dce89d` (#397).
  Its version output is still `0.31.18`, with a null build commit; the explicit
  source SHA and executable SHA-256 distinguish it from the installed client.
- Probe source: `c507cd9b` (full SHA in each results file).
- Quipu builds: `--locked --no-default-features --features full`.

Project, ephemeral, provenance, archive and operation-log graphs share one
owner. ROOT stays legacy; `central_reads = true`. The fixture uses the normal
TLS enrollment/fencing path and fresh synthetic `FAKE_*` lab bearers. Seeds uses
its user-level `read_token_file` with a named bearer. No production credentials
are read. The owner is respaced offline into term space 3 before enrollment:
the original fixture overlapped ROOT term space and could not qualify composed
reads. Each file receives explicit offline substring backfill. All servers,
witnesses and temporary stores are cleaned up on success or failure.

## Before and after

The original [blocked baseline](blocked-baseline.json) is retained unchanged.
The [previous main rerun](previous-main-results.json) and [substring-head rerun](substring-results.json)
retain every command, client response, control and raw substring duration.

| Row | Before: c29534cf | Main: 31e5631d | Substring head: 592552f7 |
| --- | --- | --- | --- |
| Single member, authenticated | 403 | 200 | 200 |
| Two members, one owner plus ROOT | 400: 3 graphs, limit 2 | 200 | 200 |
| No authority | 403 | 403 | 403 |
| Unbounded `GRAPH ?g` | 400 | 400 | 400 |
| Unavailable owner | 403, masked | 503 incomplete-read | 503 incomplete-read |
| Deterministic create and show | Routed create refused | Same ID, revision 1 | Same ID, revision 1 |
| Update and show | NOT RUN | Same title, revision 2 | Same title, revision 2 |
| Stale revision | NOT RUN | Both exit 4 | Both exit 4 |
| Comment creation | NOT RUN | Both acknowledge comment 1 | Both acknowledge comment 1 |
| Comment retrieval | NOT RUN | Legacy: 1; routed: 0 | Legacy: 1; routed: 0 |

The precise failing operation is `sd comments list sd-w6lhqe9r6`: legacy
returns comment 1, author `lab`, text `Lab comment`; routed returns `[]`, exit 0.
Direct subject reads return all six comment facts from **both** servers. The
following join returns six rows on legacy and zero on routed at both pins:

```sparql
SELECT ?s ?p ?o WHERE {
  GRAPH <https://example.org/project/lab> {
    ?s <https://schema.org/parentItem> <https://seeds.local/item/sd-w6lhqe9r6> .
    ?s ?p ?o
  }
}
```

This isolates an observable composed-read join discrepancy; it does not assert
an implementation cause or lost writes. No server or Seeds source is changed
by this PR. The probe stops at this mismatch. CAS claim, dependencies,
readiness/list, close and history are NOT RUN. Matching earlier replies compares
IDs and revisions while excluding physical transaction numbers and wall-clock
fields; it is not a history or provenance-ordering proof.

## Substring measurements

Each row has 20 requests with `X-Quipu-Require-Substring: v6`, after the same
created title is present. Successful replies contain the expected item and
`X-Quipu-Substring-Index: v6`. Durations include loopback HTTP overhead.
The two independent fixture runs ran concurrently; these are diagnostic
latencies, not an isolated contention benchmark.

| Server pin | Mode | Refusals | p50 ms | p95 ms |
| --- | --- | --- | --- | --- |
| 31e5631d | Legacy | 0/20 | 4.54 | 5.51 |
| 31e5631d | Routed | 20/20 | 1.55 | 1.87 |
| 592552f7 | Legacy | 0/20 | 4.70 | 6.21 |
| 592552f7 | Routed | 0/20 | 14.64 | 20.26 |

Main routed replies are HTTP 400, `substring contract cannot join a composed
read`. The substring head removes that refusal for this prepared fixture;
it does not resolve the comment join discrepancy.

The long ROOT publish/item-update timed pair is **NOT RUN** because the matrix
fails. The item-update timing arrays remain empty. No item-update p50/p95,
30-second legacy control, batch/provenance parity or phase-4 PASS is claimed.

## Reproduce

Build the exact Quipu and Seeds pins above in private source checkouts using
`just --command cargo build`. Obtain the target directory with
`just --command cargo metadata --no-deps --format-version 1`. Quipu needs both
`--bin quipu --bin quipu-server`; Seeds needs `--bin sd` with `native,shacl`.
Python 3.11+ and OpenSSL must be on PATH.

```sh
just --command python3 docs/probes/seeds-routed-lab/probe.py \
  --binaries TARGET/debug --quipu-sha FULL_QUIPU_SHA \
  --seeds-client SEEDS_TARGET/debug/sd --seeds-sha FULL_SEEDS_SHA \
  --output local-results.json
```

Normal execution exits 1 on the comment discrepancy. Add `--expect-comment-gap`
for the focused blocked-baseline check: it exits 0 only when all HTTP controls
pass, earlier matrix comparisons pass, and the exact acknowledged-comment and
six-versus-zero join discrepancy reproduces. It leaves status BLOCKED.
The remaining matrix code is unqualified until that boundary is repaired.

```sh
just --command python3 docs/probes/seeds-routed-lab/verify.py
just docs check
just docs build
```
