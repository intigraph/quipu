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

Preparation and retained-state reverse are implemented here. Admission and
set-wide cutover require their separate coordinator tooling. Do not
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
contact belongs to authenticated lifecycle operations, including reverse.

## Reverse a retained graph set

Stop both affected writers for the entire operation. Retain the original
owner, legacy file, preparation journal, and forward coordinator journal.
Reverse never restores an old pathname or rewrites history. It requires the
complete set's forward `Fenced` and `Published` evidence; preparation alone
cannot authorize a reverse. Do not manufacture forward records by hand.

Prepare a protected successor graph-set catalog at revision R+1. Move exactly
the selected owner's members into the explicit legacy membership, retaining
ROOT, unrelated memberships, physical pins and routes. Select any member to
reverse the entire physical set:

```sh
quipu pilot set-reverse --db legacy.db --owner-file owner.db \
  --graph-set catalog.json --next-catalog legacy-catalog.json \
  --journal coordinator.jsonl --graph urn:example:project \
  --witness-config legacy-witness.toml
```

This is a read-only dry run. Add `--execute` to reconcile. The legacy witness
configuration uses the same protected format as `pilot enroll`, including
the legacy enrollment inventory. Execution opens legacy through authenticated
enrolled startup; it never falls back to ordinary writable startup. The owner
is held exclusively and read-only, and the legacy writer lease is upgraded
exclusively. No server is contacted; authenticated startup reads the configured
ownership witness. Reserve an offline window for the complete set's current
state comparison and journaled difference, proportional to member size.

The coordinator journal is a protected append-only JSONL file beside the live
catalog. Records carry `set_id`, `member_graph_iri`, `step`,
`legacy_current_digest`, `owner_file_epoch`, `tx_id`, and `ts`. The set identity
is the sealed planning catalog's SHA-256. Forward seals exactly one `Fenced`
record per member, using `graph_multiset_sha256` over resolved current facts
(exact literals, valid times and producer tags), then records `Published` for
every member. Every later record retains that fence digest and owner epoch.
The coordinator locks this journal for the complete operation and fsyncs each
append. Missing, inconsistent or incomplete records refuse safely.

Before changing any member, reverse validates all forward seals, file identities,
epochs, exact membership and successor routes. A retained member must still
equal its sealed forward cut. A mismatch returns typed `GraphSetFenceBreach`
evidence and never merges divergent legacy writes. Each member then advances
through the existing SQLite reverse journal: reconciling, proven, lifted.
Changed triple groups are retracted and their desired claims asserted through
normal transactions, preserving source tags, exact literal identity and valid
times. Unchanged groups receive no transaction. Deleted or modified facts stay
in legacy history; neither file epoch rotates.

Only after all member digests equal the locked owner does one atomic catalog
replacement publish legacy routing. Re-run the identical command after an
interruption, including after catalog replacement. The SQLite journal is the
authority for whether reconciliation committed; replay repairs missing external
`Reversed` records without applying the transactions twice. Retain the original
owner file until separate set-aware witnessed retirement completes. A missing
or torn coordinator journal refuses and requires operator recovery of the
protected evidence, never a guessed successful step.

Member change feeds must rebootstrap across the recorded reverse migration
boundary and resume at its restart transaction. ROOT and unrelated member
cursors keep their epoch and remain valid. The JSON receipt reports every
member state, equality evidence, file identities and catalog publication; it
does not claim witness retirement.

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
