# Bounded ORDER keys

The same 2,000-row VALUES query with four 16,385-byte literal ORDER keys previously returned 2,000 rows while retaining about 127 MiB above the process baseline. Watch the corrected private in-memory fixture refuse with an explicit retained-key budget error, then sort an ordinary numeric control correctly. No result is silently capped or ORDER key suppressed.

This delta recording replays the genuine independent measurement from candidate `94db3d948fb4dcb6ceb6149ac809a1f3be0f6f9e`, then calls corrected source `76bbbbc8908212d876f87ccba8f5cf2776c27cbd`. The original query/header recording remains separate. The new bound is 65,536 entries and 8 MiB of accounted retained keys and sort bookkeeping; it is not a total query RSS ceiling. A single evaluated expression is transient before accounting. Resolved IRI strings share cached storage, and stable sorting polls the query deadline without reevaluating keys.

A separate matched Linux process-peak measurement used the same 74,492-byte query under 512 MiB / zero swap / one CPU / 20 seconds: refusal, peak delta 9,992 KiB. These private measurements do not establish installed behavior or concurrent-service memory bounds.

## Replaying against newer source

The native [full sorter](../../../../src/sparql/order.rs) switches to
[private spill runs](../../../../src/sparql/order/spill.rs) above 4,096 rows
or above 65,536 entries (rows × ORDER expressions). Equality alone does
not trigger spill. Eligible LIMIT queries can instead use a
[bounded top-k heap](../../../../src/sparql/order/top.rs). See the
[70,000-row spill demo](../../order-spill-demo/README.md) for a full sort.

Each run has budgets of 16,384 entries and 2 MiB, with a 1 MiB record
limit, at most 128 runs and 256 MiB of writes. Exceeding these quotas
returns `ORDER BY retained key budget or native spill quota exceeded`.
Smaller full sorts and WebAssembly full sorts retain the in-memory limits.
The recorded fixture has only 8,000 entries across 2,000 rows. It still
exceeds the byte budget in memory and refuses without spilling.

[Recorded output](output.log) · [Timing](timing.log) · [Retained before](before.txt)

Replay downloaded files with `scriptreplay --log-out output.log --log-timing timing.log`. Reproduce the fixture from the repository root with `bash docs/probes/pr-demos/order-key-budget/run.sh`. No network, credentials or production store is used.
