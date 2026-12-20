# Offline composed read profile

Use this Linux test only with explicit authorization for a stopped, disposable,
fully published snapshot. It exercises one routed file with two named members.
It never starts a server or opens a writer. The synthetic test runs with
`cargo test -p quipu-ai --no-default-features --lib synthetic_composed_phases`.

## Inputs and isolation

Verify the restored copy and its catalog against the approved evidence before
running. Require exclusive offline custody, no pending recovery, and matching
database, WAL and shared-memory files. Never substitute original files, remove
sidecars, use immutable mode, copy credentials or mount the containing directory.
Stop on any missing prerequisite or isolation failure.

Set absolute paths in Bash. `LEGACY` and `OWNER` point to the two database files,
`CATALOG` to the active graph-set catalog, and `MEMBERS` to a private file outside
the evidence containing just two distinct member IRIs, one per line, without
angle brackets. Put the single-read member first. The test verifies the catalog
routes, store identities and epochs. It refuses an applied participant batch.
The laboratory uses a test identity and a read transaction on the static owner
in place of live authentication, routing, writer fences and queueing.

Build before mounting anything. On a Linux host with Bubblewrap, jq, a merged
/usr and permission for isolated namespaces, run once under the approved CPU
and memory limits. Disable core dumps. Only temporary storage is writable.
The fixture needs existing WAL and SHM files even when a WAL is empty.

```bash
set -euo pipefail
ulimit -c 0
binary=$(cargo test --release --locked --no-default-features -p quipu-ai \
  --lib --no-run --message-format=json |
  jq -r 'select(.reason=="compiler-artifact" and .target.name=="quipu"
    and .profile.test and .executable != null) | .executable')
test -x "$binary"
args=()
for suffix in '' -wal -shm; do
  args+=(--ro-bind "${LEGACY}${suffix}" "/input/legacy.db${suffix}"
         --ro-bind "${OWNER}${suffix}" "/input/owner.db${suffix}")
done
bwrap --unshare-all --die-with-parent --clearenv --new-session \
  --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
  --dev /dev --proc /proc --tmpfs /tmp --dir /input \
  --ro-bind "$binary" /profile "${args[@]}" \
  --ro-bind "$CATALOG" /input/catalog.json --ro-bind "$MEMBERS" /input/members \
  --chdir / -- /profile offline_composed_phases --ignored --nocapture \
  --test-threads=1 --format terse 2>/dev/null
```

## Reading the measurements

Keep all three timing records in order. The first uses a single GRAPH pattern
with LIMIT 1. The second joins both GRAPH patterns on subject, predicate and
object. The third repeats the first. There is no warmup or owner removal.
Keep the ten-second deadline even if capture overruns it. A late sample is
diagnostic only. Never use a subsequent success to replace a failed first read.

Sum the following nanosecond fields to recover each `wall_ns` exactly.

- `queue_ns` is zero for synchronous offline execution.
- `precheck_ns` covers the physical term-space check.
- `attach_ns` covers SQLite attachment only.
- `snapshot_ns` covers remaining mount setup, schema validation and snapshot pinning.
- `view_ns` covers opening the attached cut, including the second term-space
  check, alias construction, graph registry and memory configuration.
- `query_ns` runs through evaluation and JSON value construction.
- `serialize_ns` starts at the annotation callback and includes bounded encoding
  and the final response checks.
- `other_ns` includes checkout, admission, owner transaction, fence check,
  test identity, cleanup and residual overhead.

An unreached phase records zero. Inspect both `complete` and `deadline_reached`.
The budget is 1024 MiB with four reservations, 16 MiB each for runtime and view,
64 MiB per query and a 1 MiB response cap. Process setup, HTTP transport and
live contention are outside the clock. Compare first and repeated single reads
separately. A single repeat cannot establish a steady-state distribution.
