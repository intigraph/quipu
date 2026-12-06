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

Preparation and authenticated admission with legacy fences are implemented.
Set-wide cutover, witnessed retirement and the reverse sequence require further
operator tooling. Do not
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

The three preparation verbs use exact flag allow-lists and ignore environment/server
configuration. They make no witness or server contact. Configured witness
contact belongs only to the separate admission and retirement phases.

## Authenticate and fence the complete set

After preparation, enroll the candidate with the existing `pilot enroll`
procedure. The legacy file must also be enrolled. Stop both serving writers
for the operator packet's declared maintenance window before admission.
`set-admit` authenticates **both** files through enrolled startup and takes
exclusive native writer leases. Missing witness evidence, an active writer,
a stale epoch or an unprepared candidate refuses; there is no ordinary-open
fallback. Keep both files offline until the next separately supported phase.

```sh
quipu pilot set-admit --db legacy.db --owner-file candidate.db \
  --graph-set plan.json --graph urn:example:project \
  --members '["urn:example:project","urn:example:ephemeral","urn:example:provenance"]' \
  --journal set-admission.jsonl --witness-config legacy-witness.toml \
  --owner-witness-config candidate-witness.toml
```

Each witness configuration uses the existing `pilot enroll` TOML format and
pins that file's inventory, profile, policy and witness location. Credentials
come only from its protected credentials file. The declared JSON member list
must equal the catalog's complete membership exactly: missing, extra, duplicate
and foreign members produce a typed `GraphSetAdmission` membership refusal
before writable opens. The journal must be a separate owner-only regular file
beside the catalog; retain it with the exact catalog bytes and both databases.

Without `--execute`, admission validates the packet and existing journal,
authenticates both files and prints a JSON receipt with file/WAL identities.
It creates no coordinator journal or fence. Authenticated startup can refresh
its ordinary audit receipt. Add `--execute` to persist all `Admitted` member
records, fence each legacy member, and append its `Fenced` record with the
sealed current-state digest. Each appended record is fsync'd; file creation
also syncs the parent directory. ROOT, unrelated graphs, facts, history and
file epochs remain unchanged.

Repeat the identical command to recover. A crash after any complete record,
including between installing a fence and recording it, resumes without
duplicate records. Existing fences must match catalog revision/generation;
sealed digests must still match legacy. A missing fence or changed sealed
state produces a typed fence-breach refusal. An incomplete journal tail
refuses for operator investigation; recovery never truncates evidence.

The shared `current_state_digest` function hashes sorted canonical N-Quads
paired with exact valid-from strings using JSON tuple encoding. Current facts
have no valid-to. Literal lexical form, datatype, language, graph and blank-node
identity are preserved; duplicates count. Physical term IDs and transaction IDs
do not contribute. Raw non-RDF byte values refuse. The digest is versioned and
independent of the preparation multiset digest. The crate-internal append-only
journal reserves subsequent `Forwarded`, `Published`, `Reconciling`, `Reversed`
and `Retired` steps for the remaining lifecycle tooling.

Successful admission ends at the fenced barrier. It does not catch up member
deltas, publish the planning catalog, retire either writer or complete migration.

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
