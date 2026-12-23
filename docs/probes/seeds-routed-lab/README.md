# Seeds routed-store lab

See [graph variables on a split store](graph-variable.md) for paired `GRAPH ?g`
queries and the Seeds 0.45.0 inbox, before and after the fix.

See [read-only credentials](read-only.md) for the write refusal matrix on a
central server and an owner server.

See the [Seeds 0.44.10 probe](release.md) for the newer matrix,
owner-qualified history, refusal controls and timing criteria.

## Historical Seeds 0.33.0 qualification

The [exact-main qualification](main.md) passes the final lab brief at Quipu
`3a4717b47e68522e03b99540c283001b645e0958`: routed updates succeed 20/20,
p95 is 5.48 seconds versus legacy 98.37 seconds, and ROOT publication takes
1.064 times legacy. [Raw evidence](results.json) includes all timings and
preflight observations. This is a disposable lab result; the earlier blocked
observations below retain their original source pins.

## Historical pre-fix qualification

The earlier lab repairs the former comment/search gaps, but phase-four
acceptance remains **BLOCKED**. During a long ROOT publication, all 20 routed
item updates fail with HTTP 503 `incomplete-read` at the client's old-vocabulary
check. No production configuration or Seeds/Quipu source is changed.

## Pre-fix results at `2c964331`

- Quipu server/CLI source: `2c964331c5d2ec7335fa1b3a76c70ef257c01fc4`.
- Seeds 0.33.0 source: `e6c9ace61e207f6c29d2e6b150bc92abfe91ced4`
  (the peeled `seeds-ai-v0.33.0` tag), built with `native,shacl`.
- Quipu build: `--locked --no-default-features --features full`.
- [Matrix replay](matrix-baseline.json) and [timed run](timed-results.json) retain raw
  commands, replies, binary hashes, probe hashes and source pins. Physical
  scratch/binary paths are replaced by `$LAB`/`$BIN`.

| Row | Result |
| --- | --- |
| Deterministic create IDs, show and update revisions | PASS |
| Stale revision | PASS: exit 4 on both |
| Comment create/list and parentItem join | PASS: same nonempty comment; six facts on both |
| Search | PASS: same logical client output |
| Substring v6 | PASS: 20/20 each, identical response bodies and v6 headers |
| Dependency add/remove and ready decisions | PASS |
| List, show, close | PASS |
| CAS claim race | PASS: exactly one exit 0 and one exit 4 per server |
| Explicit routed-history refusal | PASS: legacy exit 0; routed exit 2, `history_unsupported_routed` |
| History equality | FAIL: routed history remains unsupported |
| Unavailable owner / no authority / unbounded GRAPH | PASS: 503 incomplete-read / 403 / 400 |
| Long ROOT publish plus 20 overlapping updates per server | FAIL: routed 0/20 successful updates |
| Complete batch/provenance ordering, crash/replay and cross-file reference proof | NOT RUN |

The timed run's `--result-json` history error redacted the specific code, so its
history check is retained as false. A matrix-only replay uses ordinary `--json`
and verifies the exact code. It does not repeat or replace the timed observations.
`matrix_complete` means the enumerated client operations and expected refusal
were checked; it does not claim history parity or the full design acceptance.

| Arm | Idle success p50/p95 (s) | Loaded success p50/p95 (s) | Loaded success | ROOT publish (s) |
| --- | --- | --- | --- | --- |
| Legacy | 0.269 / 0.309 | 90.531 / 90.543 | 20/20 | 89.436 |
| Routed | 0.391 / 0.435 | unavailable | 0/20 | 115.400 |

All 20 loaded requests in each arm started within that arm's publish interval.
Both publications returned HTTP 200/count 20,000 and ROOT read-back counted
20,000 facts. Routed failed-attempt p50/p95 is 15.067/15.105 seconds; those
numbers are **not** successful item-update latency. The legacy control exceeds
30 seconds and demonstrates the delay. These are debug builds on a shared
host, without this job compiling concurrently; they do not establish a
production capacity limit.

The observed failure boundary is the client's initial central vocabulary read,
before its update is sent. This does not prove that the owner writer itself is
blocked. Repair or qualify that read path under ROOT contention, then rerun the
timed pair before admitting routing. No successful-update routed p95, history
parity, batch/provenance parity or phase-four PASS is claimed.

## Pre-fix acceptance harness at `2c964331`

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
  --output local-results.json
just --command python3 -m unittest discover \
  -s docs/probes/seeds-routed-lab -p 'test_*.py'
just --command python3 docs/probes/seeds-routed-lab/verify_current.py
```

## Historical blocked runs

For the later ROOT snapshot fix and isolated publication-time comparison,
see [the ROOT follow-up](root-isolated.md). The earlier observations below
remain tied to their original pins.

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
