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

This recipe covers phase 1 and the phase 3 cutover consumer. Admission and
fencing must supply the shared coordinator evidence described below; reverse
and witnessed retirement require separate operator tooling. Do not use the
single-graph reverse/retire verbs to complete this set workflow. A route
generation is never an ownership epoch.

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
names separate witnessed admission. This preparatory release cannot safely
construct the later set-aware admission command. It never reports migration
done, and offline recovery refuses after an enrollment marker appears.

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

## Cut over an admitted and fenced set

`pilot set-cutover` consumes the completed preparation journal plus the
admission/fencing coordinator's protected journal. It does not enroll files,
create admission evidence, lift fences or retire an owner. Both database files
must already be enrolled and authenticated against their configured witness.
Stop their writers for the whole operation; execution takes exclusive native
writer leases and refuses a competing writer. Keep them stopped through catalog
configuration. The window includes both authenticated opens, member catch-up,
all equality proofs and catalog publication; rehearse that window on copies.

```sh
quipu pilot set-cutover --db legacy.db --owner-file candidate.db \
  --graph-set plan.json --journal coordinator.json \
  --publish-catalog generation.json \
  --legacy-inventory legacy.inventory --owner-inventory candidate.inventory \
  --legacy-witness-config legacy.toml --owner-witness-config candidate.toml
```

The default is authenticated, read-only inspection. Add `--execute` to forward
and publish. `pilot set-cutover-status` takes the same file/config flags and
always inspects without writes. It refuses `--execute`. These verbs read no
environment or server configuration. They contact only the explicitly
configured ownership witnesses for admission; credentials retain the existing
protected-file contract and never appear in receipts.

The complete membership and exact planning catalog bytes come from preparation,
never from a subset flag. Every member must have durable `Admitted` then
`Fenced` records, the correct owner epoch, a matching legacy fence at the
catalog revision/generation and the sealed current-state digest. All members
are checked before the first crossing. An incomplete or changed packet refuses.

Catch-up preserves source claims, exact literal identity and valid times.
Current prepared claims are closed with normal retractions when replacement
is needed; assertion history is retained. Each owner's member crossing and its
member-only change-feed boundary commit together. Legacy retains its current
facts and a member-only boundary. Neither file's log epoch changes. A cursor
crossing a member boundary must rebootstrap that member and resume after the
receipt's restart transaction; ROOT and unrelated graph cursors remain valid.

Each member receives a durable `Forwarded` record only after both boundary
commits. Only after every member is forwarded and proven equal does one atomic,
non-replacing rename publish the exact planning catalog as a new immutable
generation file. `Published` records follow publication. This creates the
catalog artifact; configuring it and restarting the stopped services is a
separate operator action. An existing target must contain exactly the same
catalog bytes. An unrelated target is never overwritten.

Repeat the same command after interruption. A committed boundary proves a
crossing that outran its coordinator record, so recovery does not duplicate
imports or boundaries. A catalog published just before interruption is checked
against whole-set forwarding evidence before completing `Published` records.
Retain both databases, their SQLite sidecars, preparation evidence, witness
inventories, coordinator journal and exact catalog bytes.

### Shared coordinator format

The crate-internal lifecycle journal lives beside the publication target. Its
JSON array is a logical append-only list of records with fields `set_id`,
`member_graph_iri`, `step`, `legacy_current_digest`, `owner_file_epoch`, `tx_id`
and `ts`. Admission/fencing tooling supplies the first two steps; do not
manufacture them by hand. `set_id` is the preparation catalog digest followed
by `:` and the destination store ID. Steps retain the sealed digest from
`Fenced` onward. Forwarded transaction IDs name owner restart coordinates.

One shared digest function hashes sorted N-Quads for the member's current
claims, annotated with exact valid-from time, source tag and native literal
bytes. Dictionary IDs do not cross files. Journal updates retain every record,
stage a complete new array, fsync, rename, then fsync the directory while
holding a sibling coordinator latch. Malformed journals, symlinks, linked or
non-owner-only authority files refuse. Keep the directory protected; this
protocol provides crash durability, not protection against whole-host rollback.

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
