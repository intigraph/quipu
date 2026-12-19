# Native shadow hold reduction after failed qualification

**Qualification failed. Activation remains NO GO.** The expanded run exceeded
the p99 ceiling and stopped at the disk limit. PR #1505 (`09b9efcfa`) preserved
the failed receipt. PR #1506 (`d4fb772f6`) subsequently implemented shared
native input through the prepared holder in
`src/store/attested_write/census_observer/native/input.rs`. The failed run
predates that change. No new timing, rerun or wider ceiling is approved.
See the [activation packet](shadow-activation-packet.md#resource-review-before-another-attempt)
for the outstanding fixture changes and admission decision.

## Evidence and limits of attribution

Frozen source: `99606396407dce16890531fbe13b623e50f34381`. The completed maximum
capture case had 55 proposal datums, 64 materialized native datums and a 32,768-byte
challenge. After discarding 64 warm-up writes per arm, 1000 writes per arm had
identical ordered SQL/binding digests and returned receipt bytes, with zero loss.
The reservation proxy spans acquisition UPDATE start to outer RELEASE profile;
it includes acquisition, instrumentation and shared-host variance.

| Metric | OFF | ON | ON minus OFF |
| --- | ---: | ---: | ---: |
| Reservation p50 | 40.059660 ms | 45.298178 ms | +5.238518 ms |
| Reservation p95 | 58.166979 ms | 61.692516 ms | +3.526537 ms |
| Reservation p99 | 79.089307 ms | 81.356128 ms | +2.266821 ms |
| Timed completions/s | 19.343032 | 18.111329 | -6.367685% |

The observed p99 exceeds the 2 ms ceiling by **266,821 ns**. That is the gap in
this receipt, not an identified component cost or a promised saving. Differences
of percentiles do not add across components. Neither the median delta nor the
p99 delta may be assigned to malloc, copy or sealing without component evidence.
The earlier ordinary-input measurements disagree, and the expanded run reached
zero variance repetitions. Their spread is still unknown. The lead's FAILED
qualification disposition is distinct from a claim that any particular component
caused the regression.

The raw ON rows all report 60,734 normalized payload bytes. Reading one closed,
retained fixture snapshot without writing it and applying the native datum
construction rules reproduces that number:

| Copied material | Bytes per observation | Source-derived clone requests |
| --- | ---: | ---: |
| Proposal value strings | 26,500 | 7 nonempty String clones |
| Native provenance value strings | 32,866 | 6 nonempty String clones |
| Native valid-from timestamps | 1,280 | 64 nonempty String clones |
| Normalized tags and fixed numeric/reference values | 88 | Included in element clones |
| Native incoming vector | 64 elements; layout bytes not measured | 1 vector buffer, 64 Datum clones |
| Capture identity header | Bounded by existing 4 KiB metadata rule | 5 nonempty String clones |
| Principal provenance | Fixture has no scoped principal | 0 in this fixture |

Thus 60,646 bytes of String contents are duplicated per observation, plus the
vector's element representation and bounded header. The expected observer-only
allocation request count is **83**: 77 payload Strings, one vector buffer and
five header Strings. These are static estimates matched to recorded payload
sizes, not measurements from the allocation profiler. The expanded allocation
phase was not reached. The known 37-byte profiler control proves that control,
not the 83-request estimate or an allocator duration.

## What was inside the measured hold

The native admission body materializes the real owned Vec of datums and then
calls [native capture](../../src/store/attested_write/census_observer/native.rs).
The additional ON path does a bounded byte-count walk, snapshots authenticated
request provenance, checks scope/budgets, clones five header Strings, and executes
`datums.to_vec()`. That deep-clones the vector and its owned String values/times.

The process seal is a private constructor/domain, **not a new signature**. The
client signature check, native receipt hash, nonce consumption, authority checks,
SHACL admission and receipt SQL are existing authoritative work common to OFF/ON.
They must stay in their current native transaction and cannot be credited as
shadow overhead savings.

[Stage finish](../../src/store/attested_write/census_observer.rs) already stamps
completion and publishes queues after successful RELEASE or rollback, before
fallible post-commit hooks. Queue growth, consumer boxing, receipt verification,
canonical digest generation and separate sink transactions are already outside
the hold. Moving those again offers **zero hold-time saving**.

## Recommended first patch: share the actual owned input

The HTTP [attest handler](../../src/server/attest.rs) holds `s.write_lock()`
through the whole tool call. Moving a deep clone after SQLite RELEASE would
reduce the measured reservation proxy but leave that copy inside the outer
Store guard and inside end-to-end latency. Prefer eliminating duplicated work
with immutable ownership sharing. Do not claim that changing one measurement
window releases every writer gate.

Prepare one empty `Arc<Vec<Datum>>` holder for an eligible ON call before its
SQLite reservation starts. This is memory preparation, not authority or
identity proof. It must be absent on the ordinary/unarmed path. Preserve native
nesting/refusal checks and error precedence; do not prepare it inside somebody
else's active transaction. Any supported fallible preparation failure disables
that observation with explicit loss and leaves native validation/results alone.
Unrecoverable allocation must precede the native transaction rather than become
a new post-commit allocation hazard. Do not assume an unstable allocator API or
introduce unsafe ownership code to achieve this.

Once native admission has materialized the real Vec and accepted the existing
scope/size checks, install that Vec into the uniquely owned holder by move.
`Arc::get_mut` is available only to the private prepared state, before any clone
or publication. Freeze it into an opaque batch owner coupled to its bounded
native draft header. No element or String is cloned, and no Arc allocation is
performed inside the SQLite reservation. Missing uniqueness must fail the
shadow path without consuming the original Vec or refusing the native write.
An unused prepared holder remains outside the native closure so its destruction
also occurs after settlement.

The pipeline sees only an immutable slice from the frozen owner. Keep the batch
in an outer stack slot immediately after the body returns, before any later
fallible gate or test hook. The ordinary/unarmed path keeps its original owned
Vec and drop behavior. Never expose a mutable getter, weak handle or client
constructor for the frozen batch; never populate it from a caller buffer later.

After RELEASE or rollback finishes and the native write flag is cleared, seal
the final Capture with an Arc reference to that same immutable payload. Publish
before fallible hooks; those hooks borrow the original owner. No payload
allocation, data copy, store reread or timestamp restamping is needed at sealing.
The retained owner also preserves rollback and indeterminate-release diagnostics.

| Phase | Required ownership and action |
| --- | --- |
| Before reservation | Eligible ON prepares one empty holder; no authority check is moved |
| Body returns | Materialized Vec moves into the unique holder; freeze header and input together |
| Remaining native gates | Immutable borrows; original SQL, bindings, authority and settlement order |
| Successful RELEASE | Seal/share/publish outside SQLite hold, then execute hooks |
| Rollback | Keep the same immutable input until rollback finishes; emit existing RolledBack diagnostic, never a committed identity |
| Indeterminate RELEASE | Finish cleanup first; preserve Unknown completion and reject committed verification |
| Error before a native batch exists | Preserve existing before-handoff/refusal accounting; release unused holder after settlement |
| Missing input, unavailable frame or ownership violation | Drop shadow evidence with loss; never synthesize an empty native envelope |

The retained input must be established before every fallible post-body operation.
Otherwise a refusal can destroy the only original input before the error arm
seals its diagnostic. Do not carry a Store, Connection, callback, gateway grant
or nonce-settlement capability in the shadow owner. Principal provenance stays
a snapshot of the actual synchronous native identity, with attestation capability
removed. Authentication, grant rechecks and nonce spending stay in the reservation.

Capture remains non-Clone and non-deserializable with a read-only slice getter.
The internal payload representation changes, but canonical digests must remain
byte-identical: iterate the same immutable datums in the same order. This is
still capture-observed incoming input, not newly authenticated preimages, a base,
a loaded profile, durable enrollment or complete attempt coverage.

## Expected saving by component

| Component | Expected change | Expected latency saving supported by records |
| --- | --- | --- |
| Value copy | Eliminate 59,366 duplicate String bytes and 13 value-buffer clone requests per observation | UNKNOWN in ns; component timer not reached |
| Timestamp copy | Eliminate 1,280 duplicate String bytes and 64 clone requests | UNKNOWN in ns |
| Vector clone | Eliminate one 64-element buffer clone and 64 element clones; replace with one small holder allocation before SQLite reservation | UNKNOWN in ns |
| Scope/provenance header | Keep 5 bounded String clones and the current provenance snapshot in the first patch | 0 credited |
| Budget walk | Keep the 64-element bound walk and original rejection semantics | 0 credited |
| Process completion stamp/queue publication | Already after settlement | 0 hold-time saving |
| Client verification/receipt hashing/authority | Common authoritative work, unchanged | 0 |
| Reader, digest and sink work | Already outside the writer | 0 hold-time saving |

The expected observer-specific request count falls from 83 to about **6**:
one prepared holder and five header Strings, excluding unchanged queue/consumer
work outside the reservation. That removes approximately **77 requests over the
whole call**, and removes/moves **78 requests out of the SQLite hold**. Within
the outer Store guard, the holder allocation may remain, but the 77 payload
String allocations and the duplicate vector are eliminated. The preparatory
holder is not credited as being outside that outer guard unless its caller
placement proves it.

The expanded allocation control prepares its owned input and holder before the
profiler start marker. Its isolated window measures the capture handoff and
checks that both the pipeline input and pending capture retain the original
buffer. The historical `allocation_copy` and `copy_ns` output keys remain for
report compatibility; they now describe this handoff rather than a deep copy.

At 1000 maximum captured observations this eliminates about 60.646 MB of
String-content duplication and 77,000 net allocation requests. These are
source-derived work estimates, not measured allocator counts or a throughput
promise. The remaining header/budget cost and component savings in milliseconds
are not identified. Reclaiming the observed 266,821 ns p99 margin is a testable
hypothesis, not an admission forecast. The next benchmark must retain end-to-end
and outer-guard observations so a reservation improvement cannot hide work.

A fallback can retain the original Vec and make a bounded fallible deep clone
after settlement, before hooks. It shifts the estimated 78 payload allocation
requests and 60,646 String bytes out of the SQLite hold but leaves total serial
work approximately unchanged and leaves the copy inside the HTTP Store guard.
It preserves the current Capture Vec representation but is not the preferred
reduction where the broader writer hold matters.

The current adapter also shares one immutable store, epoch and generation
scope prepared before the reservation. After the audience equality check,
each accepted capture retains that scope by Arc reference. This removes two
more String clones per handoff, leaving nonce, content hash and graph.
For armed calls the prepared holder now reserves the 64-byte nonce and
71-byte prefixed hash buffers plus 64 bytes for the graph IRI before the savepoint. Capture fills them only
after admission and the existing budget checks. For the fixture this moves three allocations
outside the reservation and the isolated allocation window. Capture still
copies the bytes. Longer graph IRIs can grow the buffer inside the reservation
under the unchanged 4 KiB metadata limit. Unarmed calls reserve no buffers. The digest still serializes the same lineage values in the same order.
No timing is attributed to this change. This fixture's
principal is absent, so it provides no evidence of principal-copy savings.

## Source proof before any new admitted measurement

Preserve exact SQL/binding and native receipt/return parity, including the
added-SELECT mutant control. Check committed success, authority rollback,
pre-handoff refusal, no-data settlement, hook error after commit, indeterminate
release, missing retained input and abandoned stages. A failed holder reservation or a lost retained owner must preserve native
validation/results and produce loss, not an empty envelope.
Busy/full/poison/oversize handling must retain whole-record drops and bounded
memory. Detached input must survive caller mutation. Keep client/native domain
compile-fail controls and unchanged capture-observed/unclassified reporting.

Any component timers must be test-only, fixed-size in-memory counters with
matched instrumentation. No marker-file writes, sink I/O, formatting or extra
SQL enters the hold. Allocation profiling belongs in separate isolated callback
windows or outside the reservation; never hide instrumentation I/O in it. Keep
the original reservation proxy and end-to-end timing so moving work cannot be
misreported as removing total serial work.

## Resource-fitting proposal for the later single bench

The failed fixture retained OFF, ON and a third completed snapshot at about
650 MB each. The revised test fixture checks parity including warm-ups,
reopens ON and verifies all 1,064 captures before syncing raw rows and
releasing OFF. Allocation and read/sink phases use ON before index changes.
ON then receives the index case challenges. Closing it and copying it once
creates the index pair with 1,064 starting receipts on each side. Each
later case releases its own directory after syncing its rows. A failed
verification leaves the private case directory intact.

Before each copy the fixture counts the logical lengths of files under
the private run root plus the proposed copy. It refuses a projection at or
above 2 GiB. This includes existing sidecars and raw output. The supervisor
must still account for filesystem allocation, subsequent growth and drift.

At 650 MB per database the two arms leave 847,483,648 bytes under 2 GiB
for growth, journals, sink, raw output and shared disk drift. This estimate
does not establish peak disk or time fit. Keep failed artifacts under existing custody; do not delete them
to create a new run credit.

The completed maximum case alone contains about 107 seconds of timed writes.
The ordinary-input receipt suggests roughly 80 more seconds for three success
pairs, before warm-up/setup or the remaining cost phases. These are workload
planning estimates, not a time-fit proof. Present a concrete storage/time plan
for the reduced path to Dearing before the next single admitted bench. Do not
silently shorten the 1000-sample accepted cases, pool repetitions, relax the
2 ms worst-repetition rule, remove the 10% throughput floor, or widen any resource
ceiling. If the full remaining matrix cannot fit, separate bounded slices need
explicit admission. No new measurement is authorized by this design.
