# Live shadow merge classification: admission design

Status: design proposal for aegis-karb.7.1. No source implementation or live
capture permission. Source inspected at 532324fa; predecessor requirements are
karb.7 c78 option C, c82 and c97. Grant and Ian must comment before this design
item closes. Root c57/c64 live GO remains separate.

## Objective and denominator

Classify what the existing merge core would have done for an enrolled write,
without executing its plan or changing admission, nonce settlement, native SQL,
return value or commit behavior. A classified slot is not an accepted atomic
batch and is not evidence of a lost update. Report native classes unchanged:
`unchanged`, `ours`, `theirs`, `convergent`, `divergent`, `maxcount-exceeded`,
`delete-replace`. Any friendly label must retain that native enum.

The approximate retained corpus is already accepted (karb.7 c97): 299k sampled
transactions, 1,344 different-declared-actor overwrite candidates within 300s.
Hot slots: Seeds dateModified 431, version 422, status 211, actionStatus 171,
notes 58; Camayoc contentHash 14. These guide a bounded fixture mix, not a
production cardinality assumption. 93% of candidates shared one recorded
principal across different actors. Never count declared actors as independent
writers. Graph is not ontology; missing ontology evidence stays unmapped.

Denominators are separate: observed attempts (a lower bound or UNKNOWN),
verified committed-data receipts,
receipt-only settlements, classified slots, unclassified slots and gaps. A
volatile queue or one wake per transaction cannot establish complete coverage.
No inference about unenrolled routes, authority refusals or missing history.

## Existing primitives and new ownership

| Requirement | Reuse | Missing piece and proposed owner |
| --- | --- | --- |
| Native decision | `merge_core::plan_slot`, `census::observe_batch` | Quipu/Malcolm: authenticated input adapter, no alternate merge rule |
| Writer boundary | `attested_write::census_observer::Stage` after reservation; completion after outer RELEASE before hooks | Quipu/Malcolm: bounded owned envelope; current four unknown flags remain honest until supplied |
| Base | Conditional explicit expectations and retained-history primitives | Quipu/Malcolm with Ian consumer contract: authenticated base receipt and exact admitted lookup |
| Immutable preimages | Existing native mutation inputs only where already materialized | Quipu/Malcolm: route-specific handoff; unsupported routes remain unenrolled |
| Shape/profile | Loaded shape machinery and merge `Card` input | Quipu/Grant consult: immutable content-bound loaded profile witness and lookup mapping |
| Identity | Existing native authority and attested receipt verification | Quipu/Malcolm: store/epoch/principal/enrollment binding, without trusting actor strings |
| Durable export | Grant c82 separate-sink consumer design; retained receipt lookup | Quipu/Malcolm, Ian consumer consult: reviewed fixture consumer and gap ledger |
| Route enrollment | Existing authenticated route and grant checks | Quipu/Malcolm: explicit finite route allowlist, no default wildcard |
| Runtime custody | Existing reviewed CD and owner-scoped activation | Dearing/Root: exact activation decision; Grant/Ian review evidence |

Owners name proposed implementation responsibility, not permission or assignment
of extra work to a busy crew member. Source child items carry staffing separately.

## Evidence captured at the native boundary

### Process-only capture provenance

The native writer now has a separate sealed in-process capture domain. Its
records and value-free reports carry the exact tier `capture-observed`; they
never assert store-verified preimages. Client-signed declaration evidence remains
separate and cannot construct a native capture. There is no deserialization or
cross-process import of this provenance and no new signing key.

An unattached observer can prepare one explicit attested-write generation and
store/epoch scope outside a transaction. Only disposable tests attach it to a
writer; production remains unarmed. The producer copies only already materialized
incoming datums and receipt identity under the existing reservation, subject to
64 datums, 4MiB of owned values/times and 4KiB of metadata. Busy/full queues drop
without waiting and increment the loss counter. Successful native RELEASE
finishes the capture before fallible post-commit hooks.

Outside the writer, a separate point-read snapshot checks the exact committed
transaction, receipt content hash, store/epoch, graph, principal provenance and
expected generation. This authenticates receipt identity only. Staging does not
enumerate complete slot preimages, including bulk functional supersession, and
does not supply an exact historical base or loaded mapping-generation witness.
These captures therefore report `preimage-not-materialized`, with base and
profile explicitly unknown. They do not call the merge planner with invented
empty inputs or guessed bounds. The later consumer owns durable gap accounting;
this bounded volatile handoff cannot establish completeness or durable enrollment.

### Complete classification envelope

The future versioned envelope binds store identity, log epoch, exact source
revision, route, enrollment generation, receipt locator, authenticated principal
provenance, base witness, profile digest, immutable touched-slot inputs and native
completion. It is private join evidence, never metric labels. A numeric tx or
nonce alone authenticates none of those fields. Do not derive a nonce from tx.

Current `Observation` carries only completion and four unknown flags. No code
may reinterpret it as the new envelope. Missing required evidence produces an
unclassified reason or refuses observation, never a fabricated clean class.
No queries, callbacks, sink writes, extra savepoints or blocking locks are added
to the authoritative transaction. Copy only already materialized bounded inputs;
if a route needs extra writer SQL, leave that route unenrolled and redesign its
source contract. Current generic body return is not proof of a complete bundle.

A historical base is accepted only with authenticated store/epoch/graph/scope,
read cut, principal and payload binding. A caller's expected value remains
`Declared` evidence until that proof is established. Disconnected history,
ambiguous version or unavailable exact index is UNKNOWN; no latest-state or
full-scan fallback. Resolve base on a separately admitted bounded read before
the writer reservation; bind its immutable result and freshness policy to the
actual authoritative reservation. A changed head does not mutate the base.

Preimages describe the authoritative slot immediately before this mutation,
not a post-commit reread. Bind preimage and request delta to the same reservation
and profile revision. If required preimages are not already available without
additional SQL, capture no classification on that route. A digest without the
bounded immutable values cannot reconstruct merge input; value-bearing evidence
requires private custody and explicit retention, never public export.

The loaded profile witness includes source shape digest, loading generation,
store/epoch applicability, predicate/class/ontology mapping and known bound.
Unknown cardinality differs from explicitly unbounded. Never substitute a
hard-coded `Card::ONE`, current disk shape file or graph membership. A reload
ends a generation; do not mix one generation's facts with another's bounds.

## Post-transaction classification and durable export

Reuse c82 without promoting the disposable nested source outbox to production:

1. Capture only the bounded owned input under native reservation; preserve
   authority/refusal and SQL/bindings exactly. On successful outer RELEASE,
   record native completion before fallible hooks. Client success is not proof.
2. One separately admitted consumer verifies exact retained receipts against a
   bounded source read transaction. Bind expected store/epoch/generation,
   locator, actual positive tx and retained signing-key snapshot. Verification
   of a historical receipt does not prove current credential validity or an
   individual agent. A live WAL source must not use `immutable=1`.
3. Close that read transaction before private sink work. Call existing
   `observe_batch`/`plan_slot` on immutable evidence outside the writer lock.
   Missing base/profile/preimages stays unclassified. Planning refusal is a
   distinct outcome, never writer refusal or a partial accepted batch.
4. In one separate sink transaction, atomically insert canonical record,
   contiguous cursor/gap state and aggregate delta. Logical private key is
   `(store_id, log_epoch, receipt_nonce, enrollment_generation)`; identical
   canonical bytes replay once, changed bytes quarantine instead of overwriting.
5. Commit sink before acknowledgement. Lost ack and reopen reconcile against
   durable records. Do not increment the existing in-memory AggregateSink before
   a fallible insert. Queue availability is not a durable ledger.

Persist source revision, profile/evidence digests, fixed outcome enums and
coverage state. Private values needed for classification have a separately
admitted lifetime; export only value-free reports. No entity/value/raw actor,
principal, nonce, tx, path or free-text field in public labels. Aggregate by
bounded ontology/profile mapping only where proven; otherwise unmapped.

Process death before queue delivery can lose evidence. Reconcile only a bounded
retained-receipt interval and mark missing capture as a durable gap; receipts
cannot reconstruct lost preimages or bases. Store/epoch change stops enrollment.
A new generation cannot retroactively repair an old incomplete interval.

## Durable enrollment and exact source order

Addressing Ian's design consult: a NEW private `EnrollmentBoundaryV1` record in
the separate sink persists the operator-approved manifest, its authenticated
provenance/digest, store/epoch, route/principal predicates, profile and source
revisions, generation, open/close state and verified source cut. Read it back
before producer enrollment. Persist closing disposition and any transition gap;
crash during enable/disable leaves an indeterminate transition, not an inferred
atomic boundary. The source handoff slice owns the binding contract; the consumer
slice owns durable records and verification. This is not an existing capability.

Observed attempts are incomplete/lower-bound unless an independently justified
durable attempt source exists. No such source is supplied here, especially for
pre-handoff refusals or process death. Never add writer SQL to manufacture one.
For committed-data coverage, use the verified positive-data-tx retained receipt
population in a fixed store/epoch interval. Authenticate enrollment membership
from retained native binding evidence plus the boundary manifest, not from a
missing envelope or timestamp guess. If the retained receipt lacks route or
generation proof, persist an ambiguous/incomplete interval; do not count a
precise missing-enrolled receipt. Receipt-only rows remain a separate population.

The proposed committed-data source order is the immutable lexicographic pair
`(tx, nonce)`, not every integer transaction, arrival time or nonce alone. Existing
schema at 532324fa (`attested_write/operator.rs`) has only a nonce primary key;
it does NOT supply the required enumeration index. Slice 2 must propose/review
an `attest_receipts(tx, nonce)` index and a bounded authenticated range adapter,
including migration/read-cost qualification. No observer SQL enters the native
transaction; an index adds normal storage cost, included in paired measurement.
Do not activate or silently fall back to a full scan before that adapter exists.

Within one bounded source read snapshot, pin upper pair H and enumerate only
`tx > 0` pairs after the last accepted pair through H, using that exact index
and a hard row/byte/deadline bound. Prove append/immutable ordering: finalized
receipt tx/nonce cannot change, and later commits cannot introduce a pair below
the settled cut. Missing schema/index, mutation, pruning, store/epoch drift or
unproved ordering stops complete-prefix claims. Null-tx/private receipt-only
settlements do not enter this cursor and need their own admitted source if
completeness is requested; no total receipt coverage is implied.

A prefix is fully accounted-for source pairs, including verified out-of-scope
and explicit ambiguous/gap dispositions, not accepted classifications. Persist
those dispositions and cursor movement atomically in the sink. Deduplicate a
logical receipt once; graph/slot rows use an explicit `(receipt identity,
graph, entity, predicate)` private key with a verified payload mapping, not tx-1
or a transaction-level graph guess. Public output remains value-free. Qualify
interleaved enrolled/unenrolled and multi-graph receipts, skipped tx numbers,
coalesced wakes, missing-envelope/unprovable membership and late/changed pairs.

## Bounds and failing-first qualification

Proposed limits are admission ceilings, not measured guarantees. Retain the
native queue's 64 rows/64 normalized datums and c82's 4KiB value-free row cap;
value-bearing payloads need an independently checked total 4MiB owned-byte cap.
The consumer takes <=64 rows, one flight, <=5s source read, no retry/scan fallback.
Respect the adapter's 256-slot, 4096-value and 4MiB term/time bounds as well; the
stricter applicable bound wins. Oversize drops a whole observation. Private sink
ceiling 64MiB; capacity stops consumption, preserves records and exposes gaps.
No automatic pruning, retention extension or borrowed snapshot/copy grant.

Before production, disposable default/SHACL/Wasm qualification must cover:

- Exact ordered native SQL/bindings parity, including rejection of an added
  SELECT mutant; unarmed source remains behaviorally identical.
- Immutable base/preimage after caller buffers mutate; wrong store, epoch,
  profile, principal or enrollment; unknown bounds versus known unbounded.
- All native merge classes and an over-bound whole-batch refusal; no class
  labels substituted by a second merge algorithm.
- Native success with lost response, hook error after commit, rollback,
  indeterminate RELEASE, authority refusal and private no-data settlement.
- Queue busy/full/poison/oversize, sink failure/capacity, process loss before
  capture, missing retained history, three commits coalesced into one wake.
- Sink death before commit versus after commit/before ack; record, cursor and
  aggregate advance together or not at all; changed-payload replay quarantines.

Writer overhead must be measured separately, paired unarmed versus enrolled on
identical disposable snapshots, inputs and warmed/cold conditions. Record native
reservation hold p50/p95/p99/max, throughput, observer copy time/bytes, allocated
memory, queue drops, SQLite statement counts and sink/read I/O separately. Use
fixed successful, refused, no-data, maximum-size and contention cases with at
least 1000 completed observations per accepted case. Preserve run order and
raw receipts; report sampling and incomplete cases. The earlier 2ms target is a
proposal, not permission to widen native behavior or a measured guarantee.
Before a run, Dearing admits exact CPU/memory/disk/time caps and numerical stop
criteria; UNKNOWN capacity or no paired control means no acceptance claim.

## Activation packet and rollback

Live capture remains OFF until a separate recorded GO includes every field:

- Reviewed source/installed revision and exact inverse or prior binary; normal
  CI/serving proof; completed parity/crash/cost receipts and accepted thresholds.
- Exact route allowlist, store/epoch, graph and principal/grant scope, profile
  digest/generation, base authority, receipt retention interval and generation.
- Source/sink owner, private path and permissions, free-space/retention budget,
  finite start/end transaction/time window, bounds and health/readiness probes.
- Named execution owner and reviewer; no concurrent conflicting apply/incident;
  explicit stop on identity/profile drift, writer regression, missing history,
  saturation/capacity, sink corruption or evidence mismatch.

First live scope is one explicitly admitted route and finite window, not every
writer. Ordinary writes without base remain unclassified. Export and compare
attempt/receipt/slot/gap denominators before increasing scope. No gate is met by
source merge, health200, a zero queue or a closed coordination item alone.

Rollback disables producer enrollment first, stops only the owned consumer after
bounded drain or records incomplete interval, then uses the admitted source
inverse/prior binary only if required. Preserve receipt history, sink records,
dedupe keys, cursor, gaps and collisions. No database rewind, deletion to reset
counts, hand enrollment, live reconstruction scan or automatic re-enable.

## Source slices and dependencies

These are proposed, separately staffed source children; none includes live GO:

1. `aegis-karb.7.1.1`: Quipu owned evidence handoff and route/base/profile binding: default unarmed,
   no extra writer SQL; fixture qualification of the new envelope contract.
2. `aegis-karb.7.1.2`: Quipu separate durable receipt consumer and sink: depends on slice 1's exact
   envelope; fixture-only durability, idempotency and gap reconciliation.
3. `aegis-karb.7.1.3`: Quipu paired overhead qualification and activation packet: depends on slices
   1 and 2; produces measurements and an exact proposal, never automatic rollout.

Grant reviews profile/preimage and c82 fidelity; Ian reviews consumer identity,
denominators and c97 interpretation. Comments and child IDs will be linked on
aegis-karb.7.1. Implementations close their own gates; this design cannot declare
the karb live census complete.

## First source tranche: owned handoff contract

`store::attested_write::census_observer::evidence` provides bounded ownership and
mechanical witness equality. `Prepared::bind` requires the supplied base and
reservation bindings to agree on scope, loaded profile/applicability and exact
head/reservation identity. It rejects missing mappings, duplicate slots, unknown
bounds and whole-batch budget overflow before cloning values. A known unbounded
slot remains distinct from an unknown bound. Completion consumes the prepared
object and preserves native no-data, rollback and unknown outcomes.

This API does **not** authenticate its inputs. They remain declarations until a
separately reviewed route adapter proves base authority, native reservation,
loaded class/profile applicability and already materialized preimages. There is
no production caller or enrollment setter, and the existing writer observer is
still unarmed. The metadata estimate is only a preparation ceiling: an exact
canonical row, evidence digests, retained-receipt verification and durable replay
identity remain required before export or consumer integration. This tranche
therefore does not complete source slice 1 or admit a live capture.

## Second source tranche: signed immutable evidence

The native-only `evidence::authenticated::Authenticated::verify` authenticates
an evidence transport payload against the receiving Store's protected session
registry. It requires v2 audience binding, exact live store ID/log epoch, the
finite `attested-write` route and equality between the registered principal and
the declared scope principal. The dedicated signed path
`/__shadow__/owned-evidence/v1` is a domain separator, not an HTTP endpoint.
It reuses `check_binding_deferred`: verification does not spend a nonce, reserve
a writer, enroll a route or change authority. The trusted adapter supplies time.

`Prepared::signing_digest` supplies the hash to sign as lowercase hex in the
v2 `body_sha256` field, using POST, JSON content type and the receiving store
audience. The versioned fixed-order encoding binds the entire scope, reservation/head,
profile generation/digest/applicability, graph/entity/predicate/class/ontology,
known bound and immutable base/preimage/delta bytes. It streams into SHA-256 with
a 20 MiB encoding ceiling after the existing 4 MiB value/4 KiB metadata and
64-slot checks. Slot order is significant. No caller JSON map or digest-only
preimage substitutes for the owned values. Native log epochs are retained as
strings, matching `Store::log_epoch`, without lossy integer conversion.

A valid signature proves that registered key signed those exact declarations;
it does not establish their truth, current graph authority, native reservation,
loaded mapping provenance or historical completeness. The proof object has
private fields, no deserializer and no Clone. Consuming it returns owned prepared
evidence for the future reservation adapter. Reverification is permitted and
never called replay settlement: the later private sink must still implement the
composite logical key, byte collision quarantine and durable cursor contract.
No new production caller reaches this API; `current()` remains unarmed.

Source slice 1 remains open for the actual bounded authenticated historical
reader and loaded-profile/native preimage adapter, canonical receipt row and
writer parity. In particular, the existing `ValidatorObservation` and bounded
slot reader need explicit integration under their admission constraints; this
transport proof does not infer them from a matching declaration. Live capture,
route enrollment and Root GO remain separate.

`Authenticated::bind_native_receipt` adds a separate read-only route proof.
It opens its own deferred read snapshot, refuses an existing transaction,
and resolves one exact retained receipt with its actual positive data tx. It
checks native `attested-write` transaction source and recorded credential
principal/key against the evidence signer, and re-verifies the retained human
signature/key snapshot, content hash, domain, nonce, graph and store audience.
Each declared touched slot must occur in the signed proposal, and its delta must
exactly equal JSON encoding of that slot's typed datums in signed proposal order.
This binds native request content as well as names. The human actor
is deliberately distinct from the recorded request credential principal. A
receipt-only settlement, missing transaction provenance, wrong tx/key/graph or
forged receipt refuses. `RouteBound` preserves the evidence digest and exact
receipt locator; constructing it changes neither facts nor replay state. The
read snapshot closes before returning and on any refusal, before a later sink
can be opened.
This proves the retained route, not current signer validity, source population
completeness, native reservation equality, or the truth of declared slot values.

## Third source tranche: bounded retained values and executed profile

`Authenticated::bind_native_reads` consumes the signed handoff and compares its
base/preimage value bytes with the existing bounded native slot reader at an
explicit declared base and captured head, at one canonical valid time. It runs
only inside a caller-owned snapshot, does not acquire a writer or open/release a
transaction, and leaves the observer unarmed. Physical history rows and bytes at
both cuts share fixed budgets; invisible history still counts, and no partial
batch escapes a refusal. The adapter requires exact signed slot order and scope,
live store/epoch/head equality, and the reconstructed base hash. Canonical value
sets are sorted/deduplicated RDF terms encoded as a JSON array of strings, so
local interner IDs and SQL row order are not transport identities.

The versioned base hash is SHA-256 of `quipu-shadow-read-base/v1\0` followed by
JSON encoding of the ordered `(resolver Slot, canonical value bytes)` pairs.
The resulting opaque `NativeReads` identity separately binds the original
signed evidence digest, explicit base/head/valid-time cuts, base hash and current
physical-claim digests. The source's claimed retention watermark is **not**
certified by this point read: pruned history can still look like a complete set.

For this adapter, `profile.digest` is `observed_profile_digest` of an actual
successful, complete `ValidatorObservation` at the supplied graph/head and store,
including executable/selection/options/staged-input identity. Unknown, failed or
oversized observations refuse. This is an executed-manifest binding, not a
cardinality mapping profile or a proof of its generation. No class/ontology/bound
applicability, retained-history completeness, native reservation, durable receipt
row or population coverage is inferred. In particular a caller-owned read
snapshot is not writer ownership, and a captured execution is not a proof that
its profile remained current after registry changes. Those witnesses and the
native route receipt must still be joined under their exact identity before
classification or export; source slice 1 remains open. No production caller or
live permission is added by this tranche.

## Separate fixture receipt ledger

`native::durable::Ledger` is a separately opened private SQLite sink. No runtime
producer setter, enrollment endpoint or background consumer is installed. The
caller supplies an expected store/epoch, finite capture generation and exact
source revision. These are fixture scope declarations, not an authenticated
operator enrollment manifest. The native handoff still has no complete
preimages, historical base or loaded mapping witness, so every verified capture
remains `capture-observed`, unclassified for `preimage-not-materialized`.
There is no second merge algorithm and no call to the planner with invented
empty values. Complete classification still requires the admitted witnesses.

The source migration adds `attest_receipts_source_order(tx, nonce)`. The reader
requires that exact index and uses a positive-data `(tx, nonce)` range, never a
rowid/full-scan fallback. One read snapshot pins the upper pair, verifies at
most 64 receipts under a 4 MiB receipt-byte and five-second deadline, and closes
before any sink transaction. Supplied native captures are checked against that
same snapshot, including committed receipt, principal and generation. A missing
cursor receipt, scope drift, bad signature, missing index or overflow refuses the
whole page. Normal index-maintenance cost belongs in the separate paired
qualification slice; source migration is not live-capture permission.

One sink transaction commits canonical value-free records, explicit ambiguous
missing-capture dispositions, cursor and aggregate deltas. The private dedupe key
is the bound store/epoch/generation plus receipt nonce. Canonical records include
source revision, proposal hash, full canonical receipt digest, exact position,
evidence digest and tiered report;
raw incoming values are hashed, not persisted. Equal-byte replay after lost ack
or reopen does not increment totals. Changed bytes are quarantined by digest
without overwriting the original or advancing the cursor. Captures are borrowed,
so capacity or I/O failure does not consume the caller's only copy. The sink uses
full synchronous rollback-journal transactions and a 64 MiB database-page ceiling;
no pruning or automatic retention extension is provided. Private directory,
journal and backing-filesystem custody remain the fixture owner's responsibility.

The durable cursor is only an accounted-for scan position. Missing capture does
not authenticate enrollment membership: its disposition is ambiguous, not a
precise missing-enrolled receipt or a reconstructed preimage. NULL-tx settlements,
pre-handoff refusals and unenrolled attempts are outside this source population.
This API does not certify retained-history completeness or append ordering under
external mutation/pruning. It must not support a complete-prefix or complete
attempt denominator, retroactively enroll a generation, or widen a live scope.
A future authenticated enrollment adapter and source-retention/ordering admission
remain prerequisites for those claims.

### Post-commit plans with sealed evidence

`Ledger::consume_with_witnesses` accepts a capture and an optional owned
witness per receipt. Only disposable tests can currently issue a witness.
The fixture uses real signed receipts with synthetic historical sides and
shape mappings. It makes no claim about retained history or live coverage.
Neither signed declarations, point reads nor native captures alone qualify.

After the verification snapshot closes, the adapter checks the witness
against the canonical receipt and capture record. It requires the entire
signed proposal's slot set, excluding generated audit facts. A missing base,
preimage, principal, prior write, reservation or applicable bound leaves the
whole receipt unclassified. An explicitly unbounded shape is known. The
existing merge planner runs once per complete batch. A planning refusal
contributes to unclassified receipts and emits no partial plan.

The private record carries graph, predicate, class and ontology IDs, shape
bound, native change and hold decision. Separate equality flags compare
declared actors and recorded principals across writes. The time gap counts
seconds between the previous slot write and the committed transaction.
Raw identities, entity IDs, values and timestamps stay out of plan rows.
Classified totals count receipts once, even when several slots are present.
The sink applies the same byte ceiling, collision quarantine and atomic
cursor update as ordinary captures.
