# Finite native shadow activation packet

Status: preparation only. **NO GO.** No production enrollment setter or consumer
launcher exists in the qualified source. This document does not enable either.
The disposable paired measurement is separate from operator activation.

**Qualification failed.** PR #1505 (`09b9efcfa`) preserved the failed run.
The [native hold reduction](native-shadow-hold-reduction.md) landed in
PR #1506 (`d4fb772f6`). It changed the input handoff after the measured
revision. Its effect on reservation time remains unknown. The original
attempt is spent. No rerun, wider ceiling or live activation is authorized.

## What the receipts establish

The measurements below describe the revisions and disposable workloads
named in each run. The paired comparison measures capture overhead with
the source index present in both arms. Keep migration, indexed write cost,
receipt reads and sink commits separate when interpreting the expanded
run. Its resource stop leaves qualification incomplete.

The [durable receipt window](shadow-merge-census.md#durable-receipt-window)
covers retained positive-data receipts only. A 1,064-receipt fixture needs
at least 17 pages at 64 positions per read. Replays consume page slots.
The five-second and 4 MiB source limits apply per read, separately from
the 4096-byte record and 64 MiB sink limits. They provide no bound on
total fixture disk use, journal growth or live writer overhead. An empty
page cannot prove complete capture. No production issuer supplies the
classification witness, and this packet grants no authority to start a
consumer, enroll a writer or rerun a fixture.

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

## Historical disposable envelope

The previous ruling allowed one full attempt with at most two build jobs,
two bench threads, 2 GiB RSS and 2 GiB additional disk. Launch required
12 GiB free disk, 8 GiB available memory, no gaming or media hold and an
idle local Plex player. Build time was capped at 20 minutes and measurement
at five minutes. Any further attempt requires new admission and the prior
receipt. Stop on mismatched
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

## First admitted attempt: failed partial qualification

Disposable source `b9ca481d546e88be0f9410efcedc3cfc48e31c1e` completed the
success case's two counterbalanced blocks: 1000 samples per arm, matching
ordered SQL/bindings and returned receipt bytes in both blocks, zero drops.
The process then stopped at the first authority-refusal sample because the
reservation timer did not recognize the rollback-path RELEASE callback.
The complete-run report must refuse this partial JSONL; other cases have no
qualified measurements. A new attempt needs a new admission.

| Success-case measurement | OFF | ON |
| --- | ---: | ---: |
| Reservation proxy p50 | 9.908213 ms | 9.862748 ms |
| Reservation proxy p95 | 13.958389 ms | 14.765667 ms |
| Reservation proxy p99 | 16.662857 ms | 21.042932 ms |
| Reservation proxy max | 24.115449 ms | 50.759447 ms |
| Timed completions/s | 88.881969 | 86.400718 |

ON minus OFF p99 is **+4.380075 ms**, exceeding the admitted +2 ms ceiling:
**FAIL**. Throughput delta is -2.791624%, within its separate -10% ceiling.
These are observed deltas, not attribution of the tail change to copy cost.
Sampling noise, filesystem/cache effects and uncontrolled shared-host load
remain limitations. Do not average away the failed p99 or substitute throughput.

The one attempt took 24.28 seconds, sampled peak RSS 72,372,224 bytes and
shared-filesystem allocation delta 48,730,112 bytes, with no supervisor resource
abort. Memory/disk sampling was 250 ms, not an exact transient allocation peak.
The HOME guard reported command failure with no detected HOME escape. Raw
samples and supervisor receipt are retained privately; their immutable hashes
belong in the work-item/knowledge receipt rather than value-bearing public labels.

## Admitted replacement: bounded fixture numerical checks passed

Dearing admitted exactly one replacement after the timer correction, preserving
the first failure. Source `91ccb24384f4feead5501967a139aea9679b1a92` completed
all four representable cases, 1000 samples per arm/case, with all eight exact
SQL/binding/return parity controls. These results do not erase the first failure
or qualify the unmeasured cases. Shared-host variance prevents interpreting
negative overhead as an optimization.

Each cell below is OFF / ON. Latencies are milliseconds.

| Case | p50 | p95 | p99 | max | Timed completions/s |
| --- | ---: | ---: | ---: | ---: | ---: |
| success | 10.640226 / 10.699708 | 17.981655 / 17.522777 | 23.398399 / 22.208381 | 70.724112 / 26.821905 | 74.394 / 75.241 |
| refusal | 8.695559 / 7.182901 | 13.591839 / 12.374722 | 18.079025 / 16.184883 | 60.506601 / 22.841470 | 60.727 / 72.440 |
| no-data | 0.068403 / 0.067854 | 0.100991 / 0.087305 | 0.133336 / 0.136397 | 0.296281 / 0.174912 | 6546.975 / 6724.315 |
| queue-contention | 10.748925 / 10.118999 | 17.895288 / 16.999607 | 24.024328 / 21.730931 | 71.207069 / 31.791794 | 73.812 / 78.488 |

All replacement p99 deltas and throughput deltas meet the admitted numerical
limits. The contention case deliberately drops exactly 1000 native captures
in the ON arm; other arms have zero drops. A dropped capture has no drained
payload to count: its raw copied-byte field is unmeasured, not zero copy work.
The recorded payload lengths describe drained captures, not allocation traffic.

The replacement took 87.09 seconds; sampled peak RSS
was 72,892,416 bytes and shared-filesystem allocation delta was
142,397,440 bytes, with no supervisor resource abort.

Private raw JSONL SHA256:
`8fd07aea1a9d2371c4089cd92c2896d3b9f6767d5ea0239ff19b0edbc6ab85fc`.

The disposition remains **NO GO**: first-attempt failure stands, missing
qualification and live identity/custody fields above remain open, and only a
separate recorded operator GO can authorize any future activation.

## Expanded qualification protocol: variance remains unqualified

The earlier attempts disagree. Their numerical outcomes are receipts, not an
operational overhead verdict. A separately admitted single expanded run uses
three success repetitions, each with 64 committed warm-up writes per arm discarded
and 1000 measured writes per arm. Each repetition has independent identical
seed snapshots; ten 100-write blocks interleave OFF/ON in entropy-seeded random
order. The raw receipt retains the seed and each block order. Report every
repetition's p99 delta and spread; the worst repetition must be within +2 ms.
The separate throughput floor still applies. Never pool repetitions to hide one
that exceeds the ceiling.

The same run also measures:

- Maximum accepted 32,768-byte challenges at 64 proposal datums: native provenance
  makes the capture exceed 64 datums, so ON drops the whole capture explicitly.
- Maximum capture-sized native writes: 55 proposal datums on one subject plus
  provenance yield exactly 64 native datums, again with 32,768-byte challenges.
- True local SQLite contention: a second connection holds `BEGIN IMMEDIATE`
  for four milliseconds. Busy callback counts prove which offered samples
  actually encountered contention; a scheduled offer alone is insufficient.
- Isolated capture allocation traffic and copy duration, OFF versus ON, in 1000
  windows per arm. A standalone Linux/glibc `LD_PRELOAD` test profiler counts
  requested malloc/calloc/realloc/aligned-allocation bytes and calls only between
  test-thread markers. It is never linked into the library or used on a service.
  The profiler has a known 37-byte allocation control. Counts are gross requested
  allocation traffic, not retained heap or SQLite memory attribution.
- Bounded receipt-read and separate sink-commit phases over 1064 captured fixture
  receipts. Process I/O counters bracket each phase; the source transaction must
  be closed before sink work. Warm-cache zero physical reads remain warm-cache
  observations, not absence of read cost. `rchar` includes the counter sampler.
- Index construction on 1064 existing receipts, then 1000 measured writes per
  arm comparing index absent/present with the observer OFF in both arms. This
  isolates the receipt index's normal write cost from capture cost.

All phases remain disposable under the original finite resource ceilings. No
source/sink I/O, allocation or migration receipt certifies production corpus
scale, durable enrollment, complete coverage or a live journal peak. A timed-out
or partial run remains unqualified. No benchmark result authorizes live
activation.

## Expanded one-run receipt: resource stop, qualification incomplete

Source `99606396407dce16890531fbe13b623e50f34381` passed 54 observer controls
and all repository checks before this separately admitted single run. The
supervisor stopped it after 132.42 seconds when the conservative shared-filesystem
allocation delta reached 2,191,163,392 bytes, above the 2 GiB ceiling. The retained
owned namespace measured 2,084,130,816 allocated bytes just after stopping. These
are different observations; the remaining shared delta is not attributed to this
run. Sampled peak RSS was 222,646,272 bytes. No retry was performed.

The maximum capture-sized case completed 1000 measured writes per arm after 64
warm-up writes discarded, with exact SQL/binding/return parity and zero drops:

| Reservation proxy | OFF | ON |
| --- | ---: | ---: |
| p50 | 40.059660 ms | 45.298178 ms |
| p95 | 58.166979 ms | 61.692516 ms |
| p99 | 79.089307 ms | 81.356128 ms |
| max | 120.368997 ms | 161.791166 ms |
| Timed completions/s | 19.343032 | 18.111329 |

The observed p99 delta is **+2.266821 ms**, above +2 ms; throughput delta is
-6.367685%. This is a failed single-case numerical check, not a causal attribution
or a completed variance verdict. The run stopped during the next case's warm-up.
True SQLite contention, the measured allocation windows, source/sink I/O, index
cost and all three variance repetitions were **not reached**. The standalone
37-byte profiler control passed; it does not replace the missing allocation run.
At the resource-stop report, overhead was unqualified; Dearing subsequently
dispositioned qualification **FAILED**. Activation remains **NO GO**.

Raw partial JSONL SHA256:
`7dc425ca10a2afe2832c1bb6619b308c38b2cf53dbdac93558b1d4812c891e92`.
The partial summary explicitly records `complete: false` and
`qualified_fixture_limits: false`; it must not be used as a successful report.
The command was terminated by the supervisor, and the HOME guard reported
command failure with no detected HOME escape. Failed fixtures and raw receipts
are retained privately.

The completed case retained three database copies of about 650 MB each; the
next phase could not fit with that retention layout. Before any newly admitted
attempt, redesign the disposable layout to reuse the completed ON store and
release successful paired copies after preserving their receipts. This would
reduce fixture storage, not the observed native writer delta. The measured large
case also consumed about 110 seconds of timed writes alone; the remaining full
matrix's time fit must be demonstrated within the original ceiling, or the lead
must admit separate bounded slices. No ceiling is widened by this proposal, and
no new measurement or source optimization is authorized by this failed receipt.

## Resource review before another attempt

**Recommendation for the lead**

Keep measurement stopped until a reviewed
fixture revision demonstrates a bounded storage layout and a time budget.
If the full matrix cannot fit, review each proposed slice separately before
any execution. A partial slice cannot qualify the full matrix.

> **Later source status.** The storage analysis below describes `7fa6c64f7`.
> The expanded fixture in current source has since adopted the proposed reuse.
> A test checks that only the verified ON database survives until the index
> pair reuses it, and the copy budget counts every other artifact of the run.
> These are source changes and test-only checks. They are not a new
> measurement, do not show that the time budget fits, and do not change the NO
> GO above. The paired measurement also refuses to run in a debug build.

### Where the space goes

At `7fa6c64f7`, `expanded_qualification_run` in
`src/store/attested_write/census_observer/native/paired/expanded.rs` keeps the
first case's `Material` alive across the remaining cases. Its directory owns
`off.db`, `on.db` and `completed.db`. In `expanded/writer.rs`, dropping the
seed connection leaves the index case's `seed.db` on disk. The index case
also clones both arms and writes another completed snapshot. Counting only
the active connections misses these files.

Using 650 MB per completed maximum fixture as a planning estimate, three
copies consume 1,950,000,000 bytes and leave 197,483,648 bytes below 2 GiB.
Two copies leave 847,483,648 bytes. Neither remainder is a measured peak.
The failed run exceeded the shared allocation limit by 43,679,744 bytes.

### Proposed fixture sequence

1. Keep all prior failed evidence under its existing custody. In a fresh
   private namespace, reserve space for the paired arms, journals, transient
   copies, raw receipts, sink and shared allocation drift before each phase.
   Stop if any bound is unknown or the projected total exceeds 2 GiB.
2. For maximum capture, preserve both arms' ordered SQL and binding digests,
   returned bytes, queue counters and timing samples. After parity succeeds,
   close both stores and retain the ON database as the downstream source.
   Verify its receipt count and content before releasing the disposable OFF
   copy. Skip the third snapshot. Keep failed artifacts on any discrepancy.
3. Complete isolated allocation windows and separate source-read and sink
   measurements before any index changes. Preserve the source transaction
   boundary and retain the phase I/O receipts. For the index comparison,
   prepare one identical pair from the closed source with the same signed
   inputs. Reuse one prepared database as an arm so the seed and two clones
   never coexist. Verify the 1,064 starting receipts and keep capture OFF
   in both arms. Account for index build space and subsequent database growth.
4. Release each successful fixture only after its raw receipts are secured.
   Run maximum-admitted, contention and each independent variance pair in
   separate disposable directories, one pair at a time. Preserve explicit
   whole-capture drops and confirmed contention counts.

### Time and evidence gates

The historical maximum case used about 107 seconds of timed writes. The
three success pairs add an estimated 80 seconds. That leaves about
113 seconds of the 300-second budget for all setup, warm-ups, remaining
cases, read and sink work, allocation windows, reporting and cleanup.
There is no evidence that these phases fit. Do not start the current runner.

For a new decision, supply the exact fixture commit, proposed phase budgets
and supervisor stop conditions against the historical envelope. Preserve
64 discarded warm-ups and 1,000 measured writes per arm per repetition,
the worst-repetition +2 ms p99 ceiling and the 10% throughput loss limit.
Report each repetition separately, including p50, p95, p99, maximum, throughput,
parity and losses. Missing phases stay unqualified. Any later activation
requires its own decision and all unresolved route and custody fields above.
