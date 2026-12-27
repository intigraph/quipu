# Offline graph-set preparation

`quipu pilot set-prepare` implements the offline, pre-enrollment phase of a
graph-set migration. It copies **current state**, including exact literal
identity, valid times and producer source tags. Legacy remains authoritative
and writable. History stays on legacy; this is not a history migration.

Keep one packet per migration and record the offline window for each phase.

1. Prepare a fresh candidate from a consistent legacy snapshot, offline.
2. Enroll and admit the candidate through the configured ownership witness.
3. Fence every legacy member, catch up the delta, verify every member and
   publish one catalog generation.
4. For rollback, reconcile back to legacy and publish the successor.
5. Retire the reversed dedicated owner through its witness.

Forward leaves legacy enrolled to serve ROOT and unrelated graphs. Never
retire legacy after forward. Keep both writers stopped throughout reverse and
retirement. Budget for member reconciliation, publication, a second full
proof, witness reserve and retirement, and durable journal writes.
A route generation is never an ownership epoch.

The routed lab in `docs/probes/seeds-routed-lab/probe.py` creates three fresh,
independent stores, then adopts and enrolls them. It demonstrates routing; it
does **not** demonstrate migrating existing legacy data or reversing a cutover.

## Prepare an operator packet

### Open-ended graph families

Graph-set membership uses a **predeclared finite horizon of exact IRIs**.
For a weekly family such as `https://example.org/project/messages/YYYY-Www`,
list each intended ISO week explicitly in `sets[].graphs`, alongside the
physical owner's graph. A horizon crossing the ISO year boundary may contain
`https://example.org/project/messages/2026-W53` and
`https://example.org/project/messages/2027-W01`. Use the producer's exact ISO
week-year spelling, including valid week 53; calendar-year arithmetic can name
the wrong graph. Empty future windows are valid declared members.

Choose a finite end week covering the planned operating interval and time
needed to prepare the next catalog. Count retained and future members, the
owner graph, and explicit legacy members against `max_graphs`. Record the
end week and renewal deadline in the operator packet. The catalog does not
interpret dates, expire members or automatically extend the horizon.

This retains bounded admission, complete migration manifests and one
unambiguous owner per graph. Prefixes or templates would admit new members
without the complete preparation, fencing and equality evidence required by
the lifecycle below, so they are not membership rules in format version 1.
Wildcard-looking strings, if declared as IRIs, are literal members only.

A graph outside the exact manifest has no graph-set owner. `plan_batch`
refuses with `unregistered graph-set target`; `plan_read` refuses with
`unregistered graph-set read`. A batch or read mixing declared and undeclared
windows refuses as a whole before execution. There is no prefix match,
partial result or automatic fallback to ROOT or another owner. Ordinary
legacy routing remains a separate contract, not a graph-set retry strategy.

Before the first write to a new window, prepare and validate a successor
catalog with every intended member and a new revision. Retain previous windows
while they must remain accessible. Membership alone does not grant read access,
transfer ownership or fence a legacy writer: qualify and complete the applicable
preparation, admission and cutover steps for the full manifest before selecting
that catalog in the service. Never edit a sealed planning packet to add a
window; its journals bind the original bytes. Until that transition is complete,
keep the family on its existing legacy writer. If a routed family reaches its
horizon first, stop/retry new-window operations after renewal rather than
silently splitting the family between writers.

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
no writable admission. A declared member with zero current facts, including an
unregistered member, is sealed with `state: "empty"`, count zero and its empty
multiset digest. The set-level `source_transaction` is the snapshot that proved
emptiness. An omitted state means `copied`, preserving existing preparation
journals. Failed or unreadable source
reads, non-committed graphs and undeclared selections refuse; they never become
empty members. Import registers empty members in the candidate without adding
placeholder facts. Admission, fencing, verification and catalog publication
retain every declared member. Facts arriving after an empty preparation are
caught up normally at cutover.

Add `--execute` to prepare:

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

The same transaction installs the
[compact current-vector mirror](../architecture/vector-search.md#compact-current-vector-mirror)
(`vectors_current` and its three triggers) in the candidate. An enrolled file
refuses every schema change, so the server cannot install it later. The mirror
is empty until the owner receives embeddings. It is unused while
`search.compact_vectors` is `false`, but each embedding is then still stored
twice.

A candidate that an earlier release prepared has no mirror. As long as it is
not enrolled, repeat `set-recover` with `--execute`, as shown below: that
installs the mirror and completes any partial substring index. It does not
create a missing substring index.

The source is opened read-only. Its graphs, fences, ownership, transaction
history and accepted writes remain unchanged. Writes accepted after the sealed
cut are deliberately absent from the candidate until phase 3 catches them up.
The preparation receipt must never be used as a final cutover receipt.

### Substring index

The same transaction also builds the complete
[substring index](../reference/substring-search.md) in the candidate, **if the
source file has a complete one** at the sealed cut. After the move, a composed
query that requires the index needs it in every file, the owner file included,
and an enrolled file cannot get it any more. The index is built in bulk after
the import. From then on its triggers keep it complete: during the catch-up of
the stop, for later writes to the enrolled owner, and in the legacy file during
a reverse. A new copy after a reverse gets its own index in the same way.

Every receipt has a `substring_index` object. `owner_complete` describes the
candidate. While the journal is in `intent`, `owner_complete` is `false` even
if the index covers the empty file. Finish the import with `set-recover`
before checking whether the candidate needs a backfill.
`set-prepare` also reports `source_complete`, in the dry run as well.
If the source has no index, or an incomplete one, the candidate gets none, and
`note` says so. A resumed preparation follows the source as it was at the sealed
cut.

Check `owner_complete` with `set-status` **before** you enroll the candidate. If
it is `false` and clients need the index, build it now. This is also the way for
a candidate that an earlier release prepared, because `set-recover` does not
open the source and cannot know what it had:

```sh
quipu search-index backfill --kind substring --batch-size 10000 --db candidate.db
quipu pilot set-status --owner-file candidate.db --graph-set plan.json
```

One call handles one batch; repeat it until `complete` is `true`. To remove the
index from a candidate that is not enrolled, use
`quipu search-index drop --kind substring --db candidate.db`.

The step belongs to `set-prepare`, which runs before the stop, while the server
still serves from the legacy file. On synthetic data with 200,000 facts and
13.5 MB of text it added 2.5 seconds of processor time and 64 MB to the owner
file: about 320 bytes for each fact, or 4.7 bytes for each byte of text. The
write-ahead log needs the same space again until its checkpoint. A slow disk
adds to the time. The stop itself does not build anything, but the receipts of
`enroll` and `set-move` read and hash the whole owner file before and after, so
these reads grow with the file. Run
`cargo test --release --no-default-features --lib substring_index_cost -- --ignored --nocapture`
to repeat the measurement.

Preparation skips the keyword index (`lexical_fts`). Keyword search runs on
the primary file. The SPARQL function `urn:quipu:textMatch` uses that index,
but attached reads refuse the function and `/graph-sets/query` runs against
a scratch copy. Neither path uses the owner's keyword index.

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

The two sections after this one describe the separate commands `set-admit` and
`set-cutover`. [`set-move`](#move-the-set-in-one-stop) runs both in one shorter
stop, with the same checks and the same journal.

## Offline witnessed set admission

Builds with `ownership-witness-s3` provide `pilot set-admit`. First prepare the
candidate as above and enroll both existing files through the normal witnessed
enrollment procedure. Keep both writers stopped throughout admission. The
command takes exclusive native writer leases without waiting; an active writer
refuses, while ordinary snapshot readers remain usable. Budget an offline window for two witness
startup checks plus one fence transaction and one durable journal append per
member; measure this window on disposable copies before scheduling a migration.

Open the legacy file with the release that will run the stop, and close it
again, before the stop starts. The first writable open of a file from an older
release installs any missing migrations, which can build indexes over every
stored fact. Otherwise that build happens during enrollment, inside the stop.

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

If the service runs with `[quipu.search] compact_vectors = true`, add
`--compact-vectors` to `set-admit` or `set-move`, to the plan as well as to
the execution. These commands read no server configuration, so the option is
how they learn about the setting. An owner file without the mirror then
refuses before any credential is read and before any fence is written. Run the
plan with this option **before** you enroll the candidate, because `set-recover`
can still add the mirror at that time. After enrollment there are two ways out:
prepare and enroll a new candidate, or omit the option and accept a service
that searches without the mirror. The receipt always reports
`owner_compact_vectors`, with and without the option.

A legacy file may already carry a routed-graph fence from an earlier pilot,
installed before a later migration added a graph-bearing table such as
`claim_owners`. That fence lacks the new table's triggers. The plan lists them
under `fence_triggers_to_install`. `--execute` installs exactly those triggers
in one transaction after the identity checks and before the per-member digests,
then verifies the complete fence. Its receipt lists them under
`fence_triggers_installed`. The installation never adds or changes a fence
row; a repeated run installs nothing. The read-only `quipu pilot fence
--verify --db legacy.db` refuses on the same gap, naming the first missing
trigger.

The owner-only, append-only JSON Lines journal begins with a binding to the
exact catalog and sealed preparation. Each member then has `Admitted` followed
by `Fenced`. The latter seals its current legacy digest, owner file epoch and
transaction boundary. Each complete record is fsync'd; initial creation also
syncs the parent directory. The digest sorts canonical N-Quads with explicit
valid-time, exact native literal identity and source annotations. It excludes
local term IDs and transaction IDs and preserves fact multiplicity. Blank-node
identities are retained; this is not graph-isomorphism canonicalization.

Each legacy member is exported and digested once per run, before its fence is
installed, and that digest becomes the seal. The exclusive writer lease keeps
other Quipu writers out between the two, and SQLite's change counter proves
that no other connection committed anything to the file. Any such commit is a
`FenceBreach`, not a stale seal; repeat the command to digest the member again.

Resume by repeating the identical command. It reauthenticates and rechecks file
identities, catalog, preparation and every recorded fence and digest. An
interruption between a fence commit and its journal append safely repeats the
same fence, after digesting the member again. Completed records are not
duplicated. A changed sealed legacy state or removed fence produces typed
`FenceBreach`; a torn or malformed journal refuses and requires operator
investigation. Never edit or truncate the journal to force recovery.

Admission preserves legacy facts, history, ROOT and unrelated graphs. It leaves
the planning catalog unpublished and the prepared candidate unchanged. A
successful receipt means **admitted and fenced**, not migrated or cut over.
Member catch-up, one-generation catalog publication and witnessed reverse are
separate lifecycle barriers. Keep writers stopped until those barriers are
completed by qualified tooling; do not publish the planning catalog manually.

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
  --graph-set plan.json --journal coordinator.jsonl \
  --publish-catalog generation.json \
  --legacy-inventory legacy.inventory --owner-inventory candidate.inventory \
  --legacy-witness-config legacy-witness.toml \
  --owner-witness-config candidate-witness.toml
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

Catch-up copies only the claims that legacy asserted or closed after the
preparation's source transaction. A claim that still has the same facts, source
and valid times is left alone, so its row and history do not change. The
crossing then commits only if the owner's **complete** member equals the sealed
legacy digest. If a legacy change carried no transaction, such as rows deleted
outright, that comparison fails and both complete members are compared before
the crossing is accepted or refused.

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

Cutover consumes the same protected, append-only JSON Lines journal as
admission. Its Binding header pins the exact catalog and serialized sealed
preparation. The set ID is the owner store ID. Each member retains its sealed
`Fenced` digest through `Forwarded` and `Published`; forwarded transaction IDs
name owner restart coordinates. Every appended record is fsync'd while the
journal's exclusive file lock is held. Torn or malformed journals refuse.

The shared versioned digest uses sorted, length-prefixed canonical N-Quads with
exact native literal identity, valid-from and source annotations. Dictionary
and transaction IDs do not cross files. Keep the journal directory protected;
this protocol provides crash durability, not protection against whole-host rollback.

## Move the set in one stop

`pilot set-move` does the work of `set-admit` and `set-cutover` in one process.
Use it when the time that the writers are stopped matters. The two separate
commands read every legacy member twice, because the second one cannot know
what happened after the first one ended, and they read every owner member twice
after the catch-up. `set-move` keeps both exclusive writer leases from its
first read to the last journal record, so it reads each state once:

```sh
quipu pilot set-move --db legacy.db --owner-file candidate.db \
  --graph-set plan.json --graph urn:example:member --members members.json \
  --journal coordinator.jsonl --publish-catalog generation.json \
  --legacy-inventory legacy.inventory --owner-inventory candidate.inventory \
  --legacy-witness-config legacy-witness.toml \
  --owner-witness-config candidate-witness.toml
```

The default is a read-only plan. `resumes` names the phase that the journal
has reached. Add `--execute` to move the set. Enroll both files first, as for
`set-admit`, and keep both writers stopped until the published catalog is
configured.

The operation takes these steps, in this order:

1. Authenticate both files against their witness and the installed policies,
   take both exclusive leases, and compare both file identities with the catalog.
2. Read the two files at the same time, one thread for each file and one
   member at a time. The legacy thread digests every member. The owner thread
   decodes and verifies the sealed preparation once, then proves that the owner
   still equals it. Nothing is written before both threads agree.
3. Complete the legacy fence, then fence and journal every member with the
   digest of step 2 as its seal.
4. In one owner transaction: copy the later claims of every member, read every
   owner member in full, compare it with its seal, and record the member
   boundaries. A difference is compared and repaired in full once; a second
   difference rolls everything back.
5. Record the legacy boundary and the `Forwarded` record of each member.
6. Prove both files unchanged, compare every member of both files with its
   seal, and publish the catalog. The `Published` records follow.

### What replaces the second read

SQLite counts the commits of all other connections (`data_version`) and every
row that this connection changed (`total_changes`). Both counters are noted
before a file is read. The read stays valid only while the first counter is
equal and the second one moved by exactly the fence and boundary rows that the
operation itself inserted. The database path must also still name the same
file.

If that proof fails, the operation reads every member of that file again in
full and compares it with the seals. It never skips the check. A changed member
refuses, and nothing is published. A change outside the set costs only the
second read. The counters see every change that goes through SQLite. They do
not see bytes that something writes into a stopped database file directly; the
two separate commands could notice that by chance, so protect the directory as
the preparation requires.

The receipt reports `legacy_full_reads` and `owner_full_reads`, normally one
each, and the seconds from the start of the first read to each milestone.

### Interruption

Repeat the same command. The journal has the same records in the same order as
the one of the two separate commands, so `set-admit` and `set-cutover` can also
finish an interrupted `set-move`, and `set-move` can finish an interrupted run
of theirs. `set-status` advises on the next separate command. A crash rolls the
owner transaction of step 4 back completely, or leaves it committed for every
member. An interrupted run that already has all `Fenced` records does not check
the owner against the preparation again; step 4 proves it against the seals.

### Budget the stop

Measure on copies of the real files before you schedule the stop. Every fact is
read from disk by an index, so the disk usually sets the time, and other load
on the same disk can multiply it. `set-move` maps the first two gigabytes of
each file, which lets the system read the surroundings of each page at once.

On one busy shared disk, a synthetic pair with 2,000,000 set facts, 400,000 other
facts and 5,000 later writes took 646 seconds with the two separate commands and
69 to 85 seconds with `set-move`, enrollment included. Without mapping, as for
the part of a file beyond two gigabytes, it took 158 seconds. These are fixture
timings, not a promise for another disk.

The memory of the stop does not grow with the store. The sealed copy is checked
one fact at a time. The rows of a member are sorted in runs of at most 512 MiB
for each of the two files; a larger member continues in unnamed temporary files
in the directory of its database, which therefore needs free space for about
the size of that member. Each connection adds a page cache of 256 MiB. Mapped
file pages also appear in the resident size, but the system can drop them.
Two cases still load complete members: the comparison after a catch-up that
does not reach its seal, and the earlier `set-prepare`, which holds the whole
set and runs before the stop.

## Restart with an enrolled legacy writer

On Unix with `ownership-witness-s3`, set `catalog_file` to the published
generation and add this key to the enabled `[quipu.graph_sets]` table,
before its `prefixes` subtable.

```toml
legacy_witness_config = "/srv/quipu/legacy.toml"
```

Use the protected legacy witness TOML from cutover (a standalone pilot table
or a file containing `[quipu.ingest_pilot]`). Its `inventory` must point to
the legacy enrollment inventory. Its profile, HTTPS endpoint, prefix, CA and
owner-only credentials describe the legacy lineage independently of the
routed owners. The server uses this file only for admission. It does not
enable a separate ingest pilot.

The primary database must match the catalog legacy participant under
`root` as `<file_id>.db`, with the installed policy, store ID, epoch and
complete member fence. This mode requires a primary without attachments
or graph stores. Every restart checks the marker, inventory, protected
journal and live witness before serving writes. Missing configuration
leaves the ordinary open in place, which refuses enrolled files. Keep the
service stopped on refusal and restore the matching evidence. Fences and
old receipts cannot authorize startup.

### Search settings that need an index in the file

Two search settings create an index in the database file when the server
starts. An enrolled file refuses that. The server then starts anyway, prints one
warning for each file and index, and counts the files in the metric
`quipu_search_index_missing_files{index="..."}`, which is `0` when nothing is
missing. A file that is not enrolled gets the index at startup as before, and
a failure there still ends the process.

| Setting | Index in the file | An enrolled file without it |
| --- | --- | --- |
| `search.compact_vectors = true` | `vectors_current` | Semantic search reads `vectors`, with the same scores but a slower scan. |
| `search.keyword = true`, set explicitly | `lexical_fts` | A keyword search of this file refuses; automatic search answers without keywords. |
| `search.keyword` not set | none is created | No warning; keyword search is off for this file. |

`set-prepare` installs only the first of these indexes in the owner file. The
[substring index](#substring-index) has no server setting: the server neither
creates it nor warns, and a query that requires it refuses with HTTP 400. For
the legacy file, start the service once with the settings, and finish
`quipu search-index backfill`, before you enroll it.

`[[quipu.current_projections]]` also writes at startup. An enrolled file that
does not have the declared projections keeps the behavior it already had: the
server warns, starts, and refuses `/projections` aggregates.

### Replication readers of the enrolled legacy store

A server that holds this admission also serves `POST /replicate/stream` from
the legacy store. Its pooled readers share the writer's admission. ROOT and
the unrelated graphs keep their cursors through cutover and reverse. If the
admission is revoked, open streams end and new requests get 403. A restart
with a fresh admission is then required.

The moved members are refused on this stream with 400 while the owner holds
them. Without `owner_cut`, `/share/asof` refuses a moved member with 400
`graph_moved` unless you pin the request with `tx`. Pinning it to the legacy
store's current transaction copies the retained member as sealed at cutover,
without the owner's later writes. Take the first copy of a moved member from
its owner, with `owner_cut`.

## Retained-state set reverse

`pilot set-reverse` reconciles every member of a prepared set back into the
retained legacy file. Stop both writers first. Keep the original planning
catalog and the successor document separate from the live catalog, so a retry
can supply the same bytes after publication:

```sh
quipu pilot set-reverse --db legacy.db --owner-file candidate.db \
  --graph urn:example:member --graph-set plan.json \
  --catalog generation.json --next-catalog legacy-next.json \
  --set-journal coordinator.jsonl --witness-config candidate-witness.toml \
  --legacy-witness-config legacy-witness.toml
```

The default is a preview; add `--execute` to reconcile and publish. The JSON
receipt includes before/after identities, every member's state and current-state
digest, and whether the successor catalog has been published.
Before authenticated startup, a read-only pass checks the pinned catalogs,
preparation, journal seals and retained state. Stale evidence refuses before
either startup receipt changes. Keep both writers stopped. The owner is held
under an exclusive native lease and an exclusive SQLite transaction on a
query-only connection. The full checks repeat under the locks for execution.
Witness contact is limited to that startup admission; no running server is
contacted. S1 may record its normal admission evidence even during a preview.
An enrolled legacy file additionally requires `--legacy-witness-config`; there
is no fallback around failed admission. An unenrolled legacy file uses its
ordinary native writer checks.

Pass the same `--journal` file used for admission and cutover as
`--set-journal`. It must exist beside the live catalog.
Its first line binds the format version, owner store ID, exact planning catalog
bytes and sealed preparation. Reverse verifies that binding during preview and
execution; it never creates or initializes missing admission evidence. Forward
tooling records `Fenced` with `Store::member_current_digest`, then `Forwarded`
and `Published` for every member. Records contain `set_id` (the owner store ID),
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

Every member is read in full from both files before the first one changes. The
two files are read at the same time, and one read gives the digests of both
sides and their exact difference. A later check of the same member does not
repeat the read if SQLite's change counters prove that nothing was written to
the file since, apart from the counted bookkeeping rows of the reverse itself.
If that proof fails, the member is read again; the check is never skipped. The
import of one member moves the counters, so a member is read again after its own
import and each later member is read again before its import.

Each member progresses through the existing durable reconciliation, proof and
fence-lift steps. A failed import rolls back its changes and remains fenced.
Rerun the identical command after interruption: SQLite's member journal prevents
double application, while the external journal catches up after a committed
member step. A torn external record refuses rather than guessing its contents.
Only after all members equal the owner does reverse atomically replace and fsync
the live catalog with revision R+1. ROOT, unrelated routes, facts and graph-local
cursors remain unchanged. Member cursors crossing the reverse boundary require
member rebootstrap; witness retirement remains a separate subsequent step.

### Budget the reverse

Measure on copies of the real files before you schedule the reverse. The time is
mostly the first full read, so the disk and other load on it decide. Right
before it reads a member, the reverse lets eight read-only connections for each
file fetch the pages of that member at the same time, because the read itself
waits for one page after the other. They only fill the page cache of the
system; every check still reads the files itself.

On one busy shared disk, a synthetic pair with 1,000,000 set facts in three
members and 5,000 later writes at the owner took 62 seconds with memory mapping,
and 134 seconds with cold files and without mapping, as for the part of a file
beyond two gigabytes. These are fixture timings, not a promise for another disk.

The memory of the reverse does not grow with the store, except for the facts
that differ between the two files: the differences of one member are in memory
while that member is imported. The rows of a member are sorted in runs of at
most 512 MiB for each file. A larger member continues in unnamed temporary files
in the directory of its database, which therefore needs free space for about the
size of that member. Each connection adds a page cache of 256 MiB.

### Return replication readers to the legacy store

Restart the legacy server with its `legacy_witness_config`, the live successor
catalog, and no prefix for the reversed owner. Then, for each reader:

| Reader's cursor | What the legacy stream does | Next step |
| --- | --- | --- |
| ROOT or an unrelated graph | Resumes. Changes made during the cutover arrive once. | None. |
| A member, from before the reverse | Refuses with 409 `member_migration_boundary`. | Take a new first copy from `/share/asof` and follow from its `watermark_tx`. |
| A member, from the owner's stream | Refuses it. The owner has its own store ID and transaction numbers. | Take a new first copy from `/share/asof`, as above. |

The new first copy contains the writes made on the owner, once each. The
stream then continues from that copy. The server never skips the crossing
silently: a member cursor from before the reverse gets no session at all, even
if it comes from a copy of the retained member taken during the cutover.

## Retire the reversed owner

Keep the exact plan, the separately retained successor and the live publication
in the protected packet directory. Use the candidate's original enrollment
journal for `--journal`. The distinct `--set-journal` is the same coordinator
used by admission, cutover and reverse. Supply the existing legacy ROOT writer
principal and the operator identity from the approved packet.

```sh
quipu pilot set-retire --db legacy.db --owner-file candidate.db \
  --graph-set plan.json --catalog generation.json \
  --next-catalog legacy-next.json --set-journal coordinator.jsonl \
  --journal candidate.journal --witness-config candidate-witness.toml \
  --root-principal "$ROOT_PRINCIPAL" --operator "$OPERATOR"
```

Preview checks the live successor bytes and every member's transition history,
then runs the set-aware retirement preflight below. It makes no witness request.
Review the unsigned plan and principal verification. Add `--execute` only after
confirming the complete member list and destination. The witness must confirm
retirement before the coordinator appends any `Retired` record. Preserve the
unsigned retirement receipt including the terminal authority journal state.
Never use a coordinator record alone as authority to start a writer.

## Inspect and resume the coordinator

```sh
quipu pilot set-status --owner-file candidate.db --graph-set plan.json \
  --set-journal coordinator.jsonl
```

This read-only receipt lists the last record for every prepared member.
A null record means admission has yet to record that member. The journal-only
hint cannot verify live publication or witness authority. When every member
is Reversed, `next_command` is null. Compare the live catalog with the
saved documents and follow `resume_if_live.plan` for the original plan or
`resume_if_live.successor` for the successor. Stop if neither matches. Without
`--set-journal`, status inspects preparation only.

For a retry, insert `set-recover --resume` immediately before the original
phase name after `quipu pilot`. Retain every original argument and file,
including the same principals. Start with a preview and use `--execute` to
resume. The phase repeats its own checks and returns its usual receipt.

| Last durable progress | Recovery action |
| --- | --- |
| Binding only, missing member or Admitted | Resume `set-admit` to complete all fences. |
| All Fenced, partial Forwarded or partial Published | Resume `set-cutover` to finish publication. |
| Any state above, moving in one stop | Resume `set-move` to finish both phases. |
| All Published | Check the live generation with `set-cutover-status`. Start reverse only on an explicit rollback decision. |
| Reconciling or partial Reversed | Resume `set-reverse` with the retained plan and successor. |
| All Reversed | If the plan is still live, resume reverse. If the successor is live, preview or resume `set-retire`. |
| Authority Retiring or Retired, coordinator incomplete | Resume `set-retire` against the identical successor to verify the witness and finish missing records. |
| All Retired | Retain the final receipt. The dedicated owner stays retired. |

Archive each JSON receipt with the file identities, member seals and restart
coordinates, catalog revisions, and the exact protected packet. Stop on a torn
record, changed file, missing proof or uncertain witness response. Never edit
the journal to advance a step. Rehearse a second forward on a fresh store copy
with its own preparation and enrollment packet. A terminal authority cannot be
reused for a new forward.

## Retire without a coordinator journal

Use this form only for a packet without coordinator recovery. It does not
verify or append coordinator records. For a coordinated operation, use the
`--db` and `--set-journal` form above throughout recovery.

Keep both writers stopped after reverse. Use the original routed plan as
`--catalog` and the published successor as `--next-catalog`. Here `--journal`
is the owner's protected enrollment journal, separate from the coordinator
journal. Use the enrolled legacy principal and the authorized operator.

```sh
quipu pilot set-retire --journal candidate.journal --legacy-db legacy.db \
  --root-principal urn:example:legacy --operator urn:example:operator \
  --owner-file candidate.db --catalog plan.json --next-catalog catalog.json \
  --witness-config owner.toml
```

Review the JSON dry run, including the reversed graphs and destination. Add
`--execute` to reserve and retire through `retire_pilot_set_owner`. Supply
`--identity-registry` as for `pilot retire` when required. Retain the JSON
receipt and verify both journal and witness report `RETIRED`. Check the
witness request's `successor_generation` against the source ownership
generation plus one. This transition fences the former authority. It does
not activate a new writer for the retired lineage. The separately enrolled
legacy writer retains its own authority. Neither the routing generation nor
a file log epoch proves retirement.

The current catalog must match the preparation journal's digest, revision,
physical owner pins, generation and complete sorted membership. Its successor
must move exactly those members to the pinned legacy participant at revision
R+1, preserving ROOT, unrelated memberships and unrelated routes. No repeated
physical routes are added to the single-graph `Catalog` contract.

In both forms, while holding the owner exclusively, preflight validates the sealed preparation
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

## Activate the reserved writer

Keep both services stopped. Use the exact protected catalog files, principal,
operator and owner witness configuration from retirement. Supply the legacy
witness configuration as well. Both enrollments must still be verifiable.
Keep the original owner database and journal available and unchanged.

```sh
quipu pilot set-activate --journal candidate.journal --legacy-db legacy.db \
  --root-principal urn:example:legacy --operator urn:example:operator \
  --owner-file candidate.db --catalog plan.json --next-catalog catalog.json \
  --witness-config owner.toml --legacy-witness-config legacy.toml
```

Check every member, the destination, store ID and predecessor in the preview.
For a new handoff the preview epoch is provisional. Execute once and keep
the returned authority in a protected file.

```sh
umask 077
quipu pilot set-activate --journal candidate.journal --legacy-db legacy.db \
  --root-principal urn:example:legacy --operator urn:example:operator \
  --owner-file candidate.db --catalog plan.json --next-catalog catalog.json \
  --witness-config owner.toml --legacy-witness-config legacy.toml \
  --execute > activation.json
jq -e '.successor | select(.journal_state == "ACTIVE" and
  .witness_state == "ACTIVE") | .authority' activation.json > authority.json
```

The source remains RETIRED. Its protected sibling
`candidate.journal.successor` records PENDING before the conditional witness
write and ACTIVE after readback. On interruption, stop writers and repeat
the same activation with all evidence intact. An exact retry returns the
existing authority. If evidence conflicts, is missing or remains unknown,
stop and reconcile the original records. Never delete a journal to retry.
Generation 1 succeeds ownership generation 0 with a fresh ownership epoch.
The catalog route generation and both file log epochs stay unchanged.

To submit one string assertion, choose an existing subject and predicate
and a member of the retired set. Review the preview before adding
`--execute`. Check the returned transaction and read back the named graph
before retrying a write whose outcome is uncertain.

```sh
quipu pilot set-write --journal candidate.journal --legacy-db legacy.db \
  --root-principal urn:example:legacy --operator urn:example:operator \
  --owner-file candidate.db --catalog plan.json --next-catalog catalog.json \
  --witness-config owner.toml --legacy-witness-config legacy.toml \
  --authority authority.json --graph urn:member:b \
  --subject urn:member:b --predicate urn:p --value example
```

This offline writer checks the transferred authority alongside the legacy
file's own enrollment. It does not change server routing or authorize
writes to unrelated graphs.

## Preparation journal sizing

New intents use a version 2 checksum manifest in `graph_set_prepare` and sealed
BLOB pages in `graph_set_prepare_chunks`. Each page is at most 64 MiB, below the
existing 256 MiB single-document ceiling. The aggregate JSON payload is limited
to 4 GiB. A streaming source preflight counts the exact facts JSON bytes, including
literal expansion and escaping, before ordered export and hashing. It retains
one row and a reference cache bounded to 16,384 entries and 4 MiB of term bytes.
The source check reserves conservative headroom for catalog/status JSON, so a
plan close to the aggregate ceiling may refuse before its exact full size is
known. Its error reports the measured facts prefix and available preflight
budget. This prevents an oversize metadata envelope from deferring refusal
until after capture. A full-plan size
preflight then refuses oversized plans before digest
verification and journal writes. Serialization also checks its running byte
count before accepting each write; exceeding the limit reports the measured lower bound and rolls back the
entire intent transaction. It does not allocate an aggregate JSON string or
attempt a multi-gigabyte SQLite value. Neither limit is silently configurable.

The manifest records ordered page sizes and SHA-256 checksums plus the exact
aggregate size and checksum. Missing, extra, reordered, oversized or changed
pages refuse recovery. Pages and manifest commit together before import; all
imports and completion still commit together afterward. Old single-row journals
remain readable and upgrade to pages on their next successful recovery.

This bounds serialization buffers, not total process memory: capture and recovery
still retain the decoded plan, member export and equality-proof working data.
Provision memory for those structures in addition to one 64 MiB page and SQLite
transaction/WAL resources. A production reference of 4,878,388 current claims
measured 2,370,772,510 bytes for the facts field alone; that exceeds both the old
256 MiB document bound and SQLite's single-value limit. The aggregate cap is a
separate safety limit, not a guarantee that every dataset of that claim count
fits. Longer terms and metadata change the actual serialized size.

Rollback of the source change is a revert. Preserve candidate databases and
sidecars; an older binary cannot resume the new manifest format. Finish or
abandon preparation with a compatible binary before downgrading.

The synthetic `scaled_journal_size_and_time` test uses 48,790 claims (about 1%
of that reference count) with fixed-length IRI objects. Its measured journal is
approximately 20.28 MB (file pins and timestamps affect the exact size), about 0.86% of the reference facts bytes. With 1 MiB test pages
it exercised 20 pages; an unoptimized test run wrote them in 1.26 seconds and
read, verified and compared the plan in 3.36 seconds. These are fixture timings,
not a production throughput claim. Run the focused preparation tests with
`just test --no-default-features --lib set_prepare -- --nocapture` to reproduce
the sizing, bounds, crash rollback and resume checks.
