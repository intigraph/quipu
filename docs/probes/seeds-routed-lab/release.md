# Seeds 0.44.10 routed-store probe

## Results on 2026-12-23

**Qualification failed.** Routed updates all succeeded and ROOT publication
stayed within budget. Legacy writes timed out, leaving no success-only
latency baseline. The routed client also failed both pinned reads.

[Timed run](release-timed.json) contains both publications, their readbacks,
all samples and every client reply. The run used the working copy before
the first harness commit. Its `probe_sha` identifies the checkout base.
File digests are kept privately.
No build ran alongside timing. Both servers stopped and temporary stores
were removed.

| Arm | Idle p50 / p95 (s) | Loaded successes | Loaded p50 / p95 (s) | ROOT (s) |
| --- | --- | --- | --- | --- |
| Legacy | 0.103 / 0.156 | 0/20 | undefined | 188.570 |
| Routed | 0.168 / 0.207 | 20/20 | 1.983 / 2.313 | 217.496 |

Both arms started 20 concurrent updates during one 20,000-fact ROOT
`POST /knot`. Both returned 200 and read back 20,000 facts. All routed
updates finished during publication. The duration ratio was 1.1534
(limit 1.25). The legacy time to a failure at p95 was 122.457 seconds.
It cannot substitute for the successful p95 required by the half-latency
threshold.

**Quipu** owns the legacy contention investigation. For
`sd update <id> --title "Timing N"` with N from 20 through 39, legacy
returned exit 8, `INDETERMINATE`, timed out reading the update response,
and could not confirm the write on readback. Routed returned exit 0 with
the updated item. See commands 153–172 and 213–232 respectively, matching
by title, in the timed run. Final disposition of the legacy writes is
unknown. No write was retried.

## Matrix and controls

[Matrix rerun](release-matrix.json) covers operations and controls on fresh
stores. The timed run's `tree_facts` mismatch came from a one-second clock
difference inside the serialized parent edge. The rerun parses that field
and checks the other edge components. It also restores the explicit
six-fact parent join and checks the historical title directly.

**Seeds** owns the client pin handling. The four failures below use the
creation transaction after editing the title. The complete commands and
both outputs are in the matrix ledger at the indicated indexes.

| Operation | Legacy | Routed | Commands |
| --- | --- | --- | --- |
| `sd list --at 2` | 0, original item under `issues` | 1, HTTP 400 | 50–51 |
| `sd show sd-w6lhqe9r6 --at 2` | 0, original item array | 1, HTTP 400 | 52–53 |
| Same list, routed profile | 0, original item under `issues` | 5, `REFUSED` | 54–55 |
| Same show, routed profile | 0, original item array | 5, `REFUSED` | 56–57 |

The central errors say `composed reads require plain current queries`.
The profile errors say `pilot has no historical read path; no legacy fallback`.
A direct Quipu query using a scalar legacy pin and the routed owner
coordinate returned the original title on both arms (requests 4–5).
The separate `history` command returned all eight revisions on both arms.

Creation, exact duplicate refusal with and without `--strict`, revision
conflict, comments, search, substring queries, dependency changes, ready,
recursive ready, list limits, stats, info, close and reopen matched.
Two distinct actors raced with one observed revision. Each arm had one
success and one conflict (exit 4). Seeds 0.44.10 exposes no haul command.

Missing and invalid bearers each returned 403. With the owner file
unavailable, the query returned 503 `incomplete-read` and `sd list`
returned exit 1 with the same HTTP status and outcome.

## Reproduction

Use Quipu 0.19.28 from main at
`3506d1297f5958d9f787336013b0e61029233152` (both CLI and server)
and the release build of Seeds with `native,shacl` from
`seeds-ai-v0.44.10`, peeled commit
`ee5f9c3e082c94d2b077f8e40ee1f682fb7c1a0a`.
The packaged client reports a null commit. The release tag supplies
its source identity. Check the versions and tag before running.

Start outside UTC minutes 10–20, when index backfill is paused.
Use a quiet slot, no concurrent builds, and a disposable directory on
a volume with 20 GiB free. From the repository root, with both Quipu
binaries in the same directory on PATH and Python 3.11 or later:

```sh
quipu --version
quipu-server --version
sd version --json
git ls-remote --tags --sort=-v:refname https://github.com/intigraph/seeds.git \
  'seeds-ai-v*' | head -2
mkdir .lab
probe=docs/probes/seeds-routed-lab
env -i PATH="$PATH" TMPDIR="$PWD/.lab" HOME="$PWD/.lab" \
  just --command python3 -B "$probe/acceptance.py" --current \
  --binaries "$(dirname "$(command -v quipu)")" --seeds-client "$(command -v sd)" \
  --seeds-sha ee5f9c3e082c94d2b077f8e40ee1f682fb7c1a0a \
  --quipu-sha 3506d1297f5958d9f787336013b0e61029233152 \
  --output .lab/run.json
just --command python3 -B "$probe/evidence.py" .lab/run.json
```

The harness records measurements even when parity
fails. The evidence checker exits 1 on failed checks. Add `--matrix-only`
to the harness for an untimed diagnostic. To check the committed observations,
including the expected failures, run
`just --command python3 -B -m unittest discover -s "$probe" -p 'test_*.py'`.
The archived JSON uses `$SEEDS_BIN/sd` for the executable and compact
formatting. The lab uses loopback servers,
generated fixture credentials and synthetic records. The harness stops
its servers and removes the temporary stores on exit.

## Reading the evidence

The control keeps everything in one store. With `central_reads` enabled,
the routed server keeps ROOT in the legacy file and the project, ephemeral,
provenance and associated archive and operations graphs together in the
Seeds owner file. Standard operations use the central endpoints. The named
reader is registered with both read paths. For owner history and the
additional profile pin checks, the routed client uses
`SEEDS_GRAPH_SET_PROFILE` and the named reader as its primary token.

Matrix entries index the zero-based `commands` and `requests` arrays.
Each pair puts legacy first. Race commands are grouped by server in
completion order. JSON comparisons retain revisions and array order,
normalize the lab URL, clock fields and physical transaction numbers,
and compare racing actors by winner and loser. History separately requires
the routed owner and epoch, increasing transactions, and revisions 1–8.
Stored project triples are compared as unordered sets with clock values
normalized, including the creation time embedded in dependency origins.
Raw replies retain those values. Neither metadata nor status equality
alone proves that the other graphs have identical contents.
