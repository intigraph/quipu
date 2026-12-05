# Finite native shadow activation packet

Status: preparation only. **NO GO.** No production enrollment setter or consumer
launcher exists in the qualified source. This document does not enable either.
The disposable paired measurement is separate from operator activation.

## Source and qualification

The producer and bounded fixture consumer are prerequisites. Pin the exact
landed source, installed binary and serving process separately before any GO.
The paired benchmark is an ignored unit test, `paired_writer_measurement`,
compiled only with `cfg(test)`. It attaches the process-only observer through
the existing test-local seam. It cannot enroll a production route.

Set `QUIPU_PAIRED_SOURCE` to the exact tested source commit and
`QUIPU_PAIRED_OUTPUT` to a new private JSONL file. Execute the filtered ignored
test only under the admitted resource envelope and HOME escape guard. The
output file is created exclusively with mode 0600; preserve raw receipts before
using `scripts/bench/census-paired-report.py` for summaries. The report requires
a complete receipt, all eight parity controls, and 1000 unique samples per arm.

Each case uses two independently prepared disposable seeds, 500 signed
challenges each. Both arms clone the same seed, signer, challenges, assertions,
clock, statement inputs and initial facts. Run OFF then ON in block zero, ON then
OFF in block one. Setup/signing, opening, queue draining, output and cleanup are
outside timed writes. Files use the normal store's SQLite settings; no cache
eviction is attempted. First-write versus warmed distributions can be inspected
in raw sample order; neither is a proven cold OS cache measurement.

The reservation interval runs from the native writer-acquisition UPDATE's trace
start through the final outer RELEASE profile callback. It includes acquisition
and tracing overhead, and is a conservative reservation proxy, not an isolated
lock-held timer. Ordered expanded SQL and bindings are hashed with length framing
for every sample; returned receipt/error bytes are also compared between arms.
Both arms incur the same digest/trace instrumentation. Throughput is completions
per summed timed write duration, excluding setup and reporting, not offered load.

Cases are committed signed writes, native authority refusal, no-data atomic
settlement, and deterministic native queue-lock contention. No-data exercises
the existing atomic seam without a receipt capture. Queue contention deliberately
loses exactly one native capture per ON write; it is not competing SQLite writers.
All capture reports remain `capture-observed` and unclassified. Copied bytes
count normalized value/time payload lengths, not allocator or total resident bytes.
Process status/I/O and source database file sizes are raw shared-process
observations; they do not attribute separate read/sink I/O or allocation costs.
The new source receipt index is present in BOTH arms: this comparison does not
qualify index migration or pre-index versus indexed writer cost.

## Admitted disposable envelope

Dearing's item ruling admits one full attempt: at most two build jobs/two bench
threads, 2 GiB RSS, 2 GiB additional disk, 12 GiB disk and 8 GiB available-memory
floors at launch, build at most 20 minutes, measurement at most five minutes.
No gaming/media hold; the local Plex player must be idle at launch. A second
attempt requires a new admission and the first receipt. Stop on mismatched
SQL/return bytes, unexpected loss, identity drift or a resource bound. Numerical
qualification fails if ON minus OFF p99 reservation exceeds 2 ms, or throughput
falls more than 10 percent. These limits do not grant live activation.

## Proposed finite live window — not executable

The proposal is one authenticated attested-write route, one store/epoch, one
generation, at most 1000 verified positive-data receipts or ten minutes,
whichever comes first. Start within 60 seconds of a separately recorded GO;
otherwise that GO expires. Persist and read back the approved boundary before
attachment. Persist a closing disposition at the first time/receipt ceiling.
An unknown transition remains an incomplete interval, never a complete prefix.

The following manifest fields must be filled with independently verified exact
identities in the eventual GO. UNKNOWN fields below prohibit execution.

| Field | Current receipt / required admission |
| --- | --- |
| Producer/consumer source | Pin landed commits and exact installed/serving process; source alone is insufficient |
| Route | Proposed attested-write only; exact transport/allowlist UNKNOWN |
| Store ID / epoch / graph | UNKNOWN; do not infer from a fixture or service name |
| Principal / grant / auth class | UNKNOWN; declared actor is not authority |
| Profile digest / load generation / mapping | UNKNOWN; producer currently lacks a complete witness |
| Base authority / immutable preimages | UNKNOWN; native captures cannot establish these |
| Receipt retention / source cut / append proof | UNKNOWN; a scan cursor is not completeness |
| Generation / authenticated boundary | UNKNOWN; fixture Binding is not EnrollmentBoundaryV1 |
| Private sink path / owner / retention | UNKNOWN; propose owner-only directory, 64 MiB page ceiling plus separately admitted journal headroom |
| Custody and purge authority | UNKNOWN; no automatic pruning or value export |
| Execution / stop owner | Proposed Malcolm; requires Dearing staffing receipt at GO |
| Source/sink owner acceptance | Dearing bench admission only; live custody receipt pending |
| Grant / Ian consultation | Pending lead staffing; not inferred from earlier design acceptance |
| Root c57/c64 live GO | ABSENT |

## Abort and rollback

No live admission until maximum-size writers, true writer contention, isolated
allocation/copy time, separate source-read and sink I/O, index/migration cost,
and resource/journal peaks are qualified or explicitly narrowed by the operator.
The paired fixture result cannot waive these missing receipts.

Proposed live aborts include any store/epoch/profile/principal/generation drift,
SQL or receipt mismatch, missing history, an unverifiable boundary, a collision,
consumer deadline or capacity exhaustion, queue loss, memory/disk ceiling, or
writer latency/throughput regression beyond the admitted numerical limits.
An indeterminate probe stops enrollment; it does not count as clean.

Rollback first disables the admitted producer attachment, then stops only the
owned consumer after a bounded drain or records an incomplete closing interval.
Those control actions require a separately implemented and reviewed runtime
path: none is invented by this packet. Preserve sink records, receipt history,
quarantine, cursor and gaps. Use the exact normal source inverse/prior binary
only if its separate deploy admission requires it. Never rewind the database,
delete to reset counters, reconstruct missing preimages live, or auto-reenable.
