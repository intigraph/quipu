# Offline graph-set preparation

`quipu pilot set-prepare` implements the offline, pre-enrollment phase of a
graph-set migration. It copies **current state**, including exact literal
identity, valid times and producer source tags. Legacy remains authoritative
and writable. History stays on legacy; this is not a history migration.

Preparation is the first of four separate operator phases:

1. Prepare a fresh candidate from a consistent legacy snapshot, offline.
2. Enroll and admit the candidate through the configured ownership witness.
3. Fence every legacy member, catch up the delta, verify every member and
   publish one catalog generation.
4. Retire the old writer through the witness, retaining its readable data.

Preparation and witnessed admission are implemented here. Set-wide cutover,
witnessed retirement and the reverse sequence require further operator tooling. Do not
publish the planning catalog or use the single-graph reverse/retire verbs to
complete this set workflow. A route generation is never an ownership epoch.

The routed lab in `docs/probes/seeds-routed-lab/probe.py` creates three fresh,
independent stores, then adopts and enrolls them. It demonstrates routing; it
does **not** demonstrate migrating existing legacy data or reversing a cutover.

## Prepare an operator packet

Use a build with `ownership-witness-s3`. Allocate a new, empty candidate file
and explicitly adopt it with the existing `quipu store adopt --db OWNER`
command. Allocation may register empty graphs, but the file must contain no
facts, including historical facts. Do not reuse a serving or enrolled store.
Keep the candidate outside any active startup configuration.

Write an unpublished graph-set planning catalog using the actual source and
candidate store IDs and log epochs. Its `sets` entry must list the complete,
exact membership; its `legacy` participant must pin the actual legacy file.
Use the normal graph-set catalog format, with no wildcard expansion. Keep
the catalog a regular file that is not group/other writable. Retain its exact
bytes: recovery binds their digest, even if a JSON rewrite is equivalent.

```sh
quipu pilot set-prepare --db legacy.db --owner-file candidate.db \
  --graph-set plan.json --graph urn:example:project
```

The default is read-only dry run. Selecting any member selects **all** members
of that physical owner. There is no subset flag. A successful dry run prints
the source cut, source/destination identities, both actual log epochs, catalog
digest/revision, route generation, and each member's count and digest. It grants
no writable admission. Add `--execute` to prepare:

```sh
quipu pilot set-prepare --db legacy.db --owner-file candidate.db \
  --graph-set plan.json --graph urn:example:project --execute
```

Execution requires an exclusively held native writer lease on the adopted,
unenrolled candidate. A durable intent commits **before** any import. The
intent contains the complete catalog and a sealed current-state payload
captured from one legacy snapshot. Then all member imports, the equality
proofs and the `awaiting-admission` marker commit in one SQLite transaction.
The journal is the `graph_set_prepare` table **inside the candidate**, covered
by the same SQLite/WAL recovery as its data; there is no independently renamed
external journal. Receipts include file and WAL identities before and after.

Reconstruction shares exclude this file- and epoch-bound preparation journal.
Retain the original candidate database, its SQLite recovery sidecars and the
exact planning catalog for recovery; a reconstructed share cannot resume it
or supply preparation evidence for admission.

The source is opened read-only. Its graphs, fences, ownership, transaction
history and accepted writes remain unchanged. Writes accepted after the sealed
cut are deliberately absent from the candidate until phase 3 catches them up.
The preparation receipt must never be used as a final cutover receipt.

## Inspect and recover

```sh
quipu pilot set-status --owner-file candidate.db --graph-set plan.json
quipu pilot set-recover --owner-file candidate.db --graph-set plan.json
quipu pilot set-recover --owner-file candidate.db --graph-set plan.json --execute
```

Status is read-only. It validates the sealed catalog, complete membership,
payload digests and actual destination file/epoch. In `awaiting-admission`,
it also re-proves the candidate's current facts against every member digest.

An `intent` status returns the exact recovery command as an argv array when
`--graph-set` is supplied. Resume imports the original sealed cut, even if
legacy has advanced or is temporarily unavailable. An interrupted member
import rolls back the whole set, leaving the durable intent recoverable.
Repeated recovery after successful preparation proves the same cut and adds
no facts or transactions. A changed catalog, replaced file, stale epoch,
partial journal or unexpected candidate writes refuses.

At `awaiting-admission`, `next_command` is null and `next_barrier` explicitly
names separate witnessed admission. Preparation never reports migration done,
and offline preparation recovery refuses after an enrollment marker appears.

Before enrollment, abandon with:

```sh
quipu pilot set-recover --owner-file candidate.db --graph-set plan.json \
  --abort --execute
```

This marks `abandoned` terminally and retains both files and all receipts.
Without `--execute` it changes nothing. A separate, approved cleanup may remove
only the new, unadmitted candidate and its sidecars; retain legacy and its
history. An enrolled candidate requires the witnessed lifecycle rather than
this offline abort. Never restore an old pathname to roll back accepted writes.

All three verbs use exact flag allow-lists and ignore environment/server
configuration. They make no witness or server contact. Configured witness
contact belongs only to the separate admission and retirement phases.

## Offline witnessed set admission

Builds with `ownership-witness-s3` provide `pilot set-admit`. First prepare the
candidate as above and enroll both existing files through the normal witnessed
enrollment procedure. Keep both writers stopped throughout admission. The
command takes exclusive native writer leases without waiting; an active writer
refuses, while ordinary snapshot readers remain usable. Budget an offline window for two witness
startup checks plus one fence transaction and one durable journal append per
member; measure this window on disposable copies before scheduling a migration.

Write `members.json` as a JSON array containing **every** exact member IRI from
the selected set in `plan.json`. Missing, extra, foreign or duplicate members
produce a typed `MembershipMismatch` refusal before credentials or writable
startup. The selected member chooses one physical set; it never expands a
prefix. Put the coordinator journal beside the planning catalog, distinct from
the enrollment journals and inventories. Database sidecars are refused even
when database paths use relative components or directory aliases:

```sh
quipu pilot set-admit --db legacy.db --owner-file candidate.db \
  --graph-set plan.json --graph urn:example:member --members members.json \
  --journal coordinator.jsonl \
  --legacy-inventory legacy.inventory --owner-inventory candidate.inventory \
  --legacy-witness-config legacy-witness.toml \
  --owner-witness-config candidate-witness.toml
```

The default is a read-only plan. It validates preparation, complete membership
and file identities but does **not** claim authenticated admission or contact a
witness. Add `--execute` to authenticate both enrolled files through S1, verify
their installed policies, and fence legacy members. Witness credentials come
from the protected files named by each configuration, never argv or environment.
The command contacts the configured witness, never a Quipu server.

The owner-only, append-only JSON Lines journal begins with a binding to the
exact catalog and sealed preparation. Each member then has `Admitted` followed
by `Fenced`. The latter seals its current legacy digest, owner file epoch and
transaction boundary. Each complete record is fsync'd; initial creation also
syncs the parent directory. The digest sorts canonical N-Quads with explicit
valid-time, exact native literal identity and source annotations. It excludes
local term IDs and transaction IDs and preserves fact multiplicity. Blank-node
identities are retained; this is not graph-isomorphism canonicalization.

Resume by repeating the identical command. It reauthenticates and rechecks file
identities, catalog, preparation and every recorded fence and digest. An
interruption between a fence commit and its journal append safely repeats the
same fence before sealing. Completed records are not duplicated. A changed
sealed legacy state or removed fence produces typed `FenceBreach`; a torn or
malformed journal refuses and requires operator investigation. Never edit or
truncate the journal to force recovery.

Admission preserves legacy facts, history, ROOT and unrelated graphs. It leaves
the planning catalog unpublished and the prepared candidate unchanged. A
successful receipt means **admitted and fenced**, not migrated or cut over.
Member catch-up, one-generation catalog publication and witnessed reverse are
separate lifecycle barriers. Keep writers stopped until those barriers are
completed by qualified tooling; do not publish the planning catalog manually.

## Set-aware retirement library preflight

With `ownership-witness-s3`, `retire_pilot_set_owner` accepts a `PilotRetire`
and a `SetRetirement` containing the exact current and successor graph-set
catalog bytes. This is a library primitive for lifecycle tooling; the single-graph
`pilot retire` CLI does not supply it and refuses a prepared set.

The current catalog must match the preparation journal's digest, revision,
physical owner pins, generation and complete sorted membership. Its successor
must move exactly those members to the pinned legacy participant at revision
R+1, preserving ROOT, unrelated memberships and unrelated routes. No repeated
physical routes are added to the single-graph `Catalog` contract.

While holding the owner exclusively, preflight validates the sealed preparation
journal and file identities, then checks every member's reverse journal at
exactly `(R, G) -> (R+1, G+1)`. Each reverse must be `Lifted`, unfenced, and
match the member's current owner multiset. `Error::GraphSetRetirement` retains
a typed `GraphSetRetireReason`; `UnprovenMember` names the first failing member
in sorted order. A successful representative alone cannot retire the owner.

Only a full proof hands the derived owner cut to the existing witness
reserve/retire sequence. Both catalog digests are bound into its deterministic
operation identifier. Recovery repeats the entire preflight under a fresh
owner lock, including when the local authority journal is already `Retiring`;
it never reuses a successful dry run as permission. Retirement does not rotate
either file epoch or alter legacy data. The existing per-member reverse
boundaries remain the change-feed restart points.

## Retained-state set reverse

`pilot set-reverse` reconciles every member of a prepared set back into the
retained legacy file. Stop both writers first. Keep the original planning
catalog and the successor document separate from the live catalog, so a retry
can supply the same bytes after publication:

```sh
quipu pilot set-reverse --db legacy.db --owner-file candidate.db \
  --graph urn:example:member --graph-set plan.json \
  --catalog catalog.json --next-catalog legacy-next.json \
  --set-journal catalog.journal --witness-config owner.toml
```

The default is a preview; add `--execute` to reconcile and publish. The JSON
receipt includes before/after identities, every member's state and current-state
digest, and whether the successor catalog has been published. The owner is
opened through authenticated enrolled startup and held exclusively throughout.
Witness contact is limited to that startup admission; no running server is
contacted. S1 may record its normal admission evidence even during a preview.
An enrolled legacy file additionally requires `--legacy-witness-config`; there
is no fallback around failed admission. An unenrolled legacy file uses its
ordinary native writer checks.

The protected append-only admission journal must exist beside the live catalog.
Its first line binds the format version, owner store ID, exact planning catalog
bytes and sealed preparation. Reverse verifies that binding during preview and
execution; it never creates or initializes missing admission evidence. Forward
tooling records `Fenced` with `Store::member_current_digest`, then `Published`,
for every member. Records contain `set_id` (the owner store ID),
`member_graph_iri`, `step`, `legacy_current_digest`, `owner_file_epoch`, `tx_id`
and `ts`. Reverse preserves the seal in appended `Reconciling` and `Reversed`
records. Missing, partial, changed-epoch or unfinished-forward evidence refuses.
Admission and reverse share the versioned, length-delimited current-state digest
described above, including exact native literal bytes, valid times and source
attribution; duplicate claims are retained.

Before changing any member, reverse checks every retained legacy digest against
its forward fence seal. A mismatch returns `Error::GraphSetFenceBreach` with the
member IRI; reverse never merges a fence breach. Each exact owner-versus-legacy
difference is applied as ordinary retraction and assertion transactions, including
both operations for modified literals. Unchanged claims retain their original
transactions. No history is physically deleted, and neither file epoch rotates.

Each member progresses through the existing durable reconciliation, proof and
fence-lift steps. A failed import rolls back its changes and remains fenced.
Rerun the identical command after interruption: SQLite's member journal prevents
double application, while the external journal catches up after a committed
member step. A torn external record refuses rather than guessing its contents.
Only after all members equal the owner does reverse atomically replace and fsync
the live catalog with revision R+1. ROOT, unrelated routes, facts and graph-local
cursors remain unchanged. Member cursors crossing the reverse boundary require
member rebootstrap; witness retirement remains a separate subsequent step.
