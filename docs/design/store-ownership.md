# Disk-store ownership and explicit adoption

A copied SQLite database preserves `store_id` and `log_epoch`. Serving two
independent copies under that identity can splice unrelated histories into a
replica. Normal open must not silently grant a copy ownership.

## Stage A: explicit inactive compatibility

Ordinary new and legacy stores retain their prior startup, writes and ordinary
source/relay behavior. `quipu store status --db <path>` reports `INACTIVE`.
No ownership record, enforcement marker or adoption epoch is automatically
created. Ordinary initial database creation still establishes its usual store
identity and log epoch; reopening does not mint an adoption epoch.
`Store::require_ownership()` refuses INACTIVE stores, including memory stores.
Legacy admission is not an ownership-authorized capability. A stream's
`Session::ownership_state()` exposes its captured admission state without
changing the existing signed wire contract.

Only explicit native adoption establishes `ENFORCED` placement. It persists a
sticky database marker and `<canonical-database-path>.ownership.json`, recording
version, stable host identity, canonical path, store ID and adoption epoch.
Linux uses `/etc/machine-id`; macOS uses `IOPlatformUUID` (not locally executed).
Missing or invalid native host identity refuses adoption, never falls back to
an invented identity. OCI host-side mount identity and browser physical-host
identity remain unavailable; their default operation is explicitly INACTIVE,
not a claim that those backends meet the ownership metric.

An enforced copy carries its sticky marker. Missing, malformed, partial or
mismatched marker/binding state opens only for read-only inspection without
migrations; configured attachments refuse. Source/relay admission refuses it.
Default constructors cannot downgrade it to INACTIVE. Deserializing enforced
bytes into memory also refuses before migration rather than discarding authority.
A stray ownership file without its marker is partial state, not legacy state.
Copying the sidecar does not help: its canonical path and host must still match.
The local marker is excluded from reconstruction shares; explicit restoration
establishes the destination's own enforcement and epoch after verification.

### Handles that are already open

Opening checks ownership once, but a writable handle opened earlier keeps its
connection. A later failed adoption (a sticky `pending` marker) or a lost or
invalid enforced binding must refuse that handle's writes just as a fresh open
does. Two layers do this:

- **Entrypoint checks.** `Store::ensure_ownership_writable()` re-runs the
  ownership check. Every fact and schema write entrypoint calls it before it
  writes anything, so the refusal carries the ownership error and no refusal
  audit row is written. This covers the transact pipeline and its callers,
  multi-graph batches, attested writes, the decision deck and nonces, labels,
  datasets, demotions, recorded graph creation, overlays (create, and every
  write arm including tombstones), forks, stored queries, freeze/thaw, the
  shape and ontology registry (load and remove), proposals (insert, accept,
  reject), replica apply and bootstrap, and share compose, review, promotion
  and pointer loads.
- **Commit fence.** Every writable file store also installs a SQLite commit
  hook. At each outer commit (autocommit statements and outermost `RELEASE`
  included), while the handle already holds the write lock, it repeats the
  check through a separate read-only connection and turns a refused commit
  into a rollback. The reader opens and reads the schema when the fence is
  installed, initializing its WAL access before any unlink. Each check starts
  a fresh read transaction: later adoption is visible even if the database
  path subsequently disappears, while genuinely legacy unlinked handles stay
  writable. A missing or failed reader refuses; no cached INACTIVE state can
  authorize a commit. This covers direct writers with no entrypoint check of
  their own, such as push subscriptions, attestation bindings, share-current
  pointers, pending share-query holds, quarantine purge, event consumers and
  event pruning. It also closes the window between an entrypoint check and the
  commit, so an adoption that fails concurrently cannot slip one write through.
  Its refusal surfaces as SQLite's commit-hook constraint error. SQLite leaves
  a refused outermost `RELEASE` marked as an open transaction, in which later
  writes would report success and then vanish. Every write scope therefore
  ends through one shared helper (`store::release`) that issues `ROLLBACK`
  immediately when its commit is refused and returns the error.

Derived index maintenance (lexical and substring indexes) and term interning
run inside the fenced write paths when a write drives them. Run on their own,
they add only dictionary or index rows that no fact references; on a fenced
handle their commits are refused by the commit fence as well. In-memory and
browser stores have no native placement and are INACTIVE, so they install no
fence.

This is a local placement guard. Host identifiers must be unique. A privileged
operator who deletes or forges both authority records can defeat it; this is
not hardware fencing. Stage A deliberately does not enforce ownership on all
legacy copies and does not complete the full ownership acceptance metric.

An untouched original host can still commit after another host adopts its copy.
The proposed [source retirement and handoff](ownership-handoff.md) and
[phased plan](ownership-handoff-plan.md) address that separate authority boundary.
They preserve non-destructive restore and require explicit source retirement
before destination ownership; an offline source leaves a non-owner fork.
These documents do not implement or activate that protocol.

## Native qualification beyond Stage A

The native ownership fixture composes explicit adoption and restore with the
actual as-of cut producer, a fresh follower bootstrap and the signed tail. It
checks that the old follower's facts and cursor do not change across the new
epoch, that it cannot bootstrap over its existing state, and that a fresh
follower reaches the destination's scoped facts after a subsequent write.
In-place adoption ends the old source session with a signed `epoch_end`;
restoring to a different destination leaves the original source session valid.

These are disposable native-store controls, not production activation. The
path-copy and wrong-provider negatives do not establish an actual transfer
between two physical hosts. Native activation still needs its own placement,
session and follower disposition. Universal enforcement of unowned legacy
copies is not enabled by these tests. OCI mount/host authority and browser
physical-host ownership remain unavailable, rather than substitutes for the
original host-and-path contract.

## Not the same as owner enrollment or retirement

Stage A adoption (`quipu store adopt` / `store restore`) is a local
lineage marker. It is **not** the witness-backed owner enrollment and
retirement path, which is a separate, newer scope:

On Unix builds with `ownership-witness-s3`, the [pilot CLI](../../src/cli_pilot.rs)
exposes two operations. Both default to dry runs. Only `--execute` requests
a change through the [pilot wrapper](../../src/store/ownership_enroll_pilot.rs).

- [`quipu pilot enroll`](../../src/cli_pilot_enroll.rs) takes `--db`, `--journal`,
  `--unit full-store`, `--principal` and `--witness-config`. Execution binds an
  existing database to a create-only external witness, journal and owner-only
  inventory and proves enrollment through enrolled startup.
- [`quipu pilot retire`](../../src/cli_pilot_retire.rs) takes `--journal`,
  `--legacy-db`, `--root-principal`, `--operator`, `--owner-file`, `--catalog`,
  `--next-catalog` and `--witness-config`. It retires a reversed pilot owner's
  witness authority back to legacy ROOT. The retirement is unsigned and
  does not activate a destination.

Both commands [check principal names](../../src/cli_pilot_principal.rs) against
`--identity-registry` or the witness configuration's
`[quipu.server] scoped_writer_credentials_file`. If both paths are supplied
they must agree. With a registry, an unknown principal refuses before witness
access. Without one, the receipt reports `unverified`. A supplied name alone
does not authenticate the operator.

[Startup](../../src/store/ownership_startup.rs) distinguishes an enrolled
store from an ordinary one. Stage A adoption cannot satisfy enrolled startup.
Installing the binary leaves both adoption and enrollment inactive on a new store.

## Explicit operations

```text
quipu store status --db /data/graph.db
quipu store adopt --db /data/graph.db
quipu store restore /backups/graph.db --db /data/restored.db
```

`adopt` requires an existing inactive database or the current verified
placement. A missing or mismatched binding on an enforced database refuses
before any epoch change. An operator cannot promote a copied file with this
command. It mints a fresh epoch even at the same
host and path, commits it, then atomically replaces and syncs the ownership
file. The success output reports the new epoch. A pre-existing stream ends
with the existing signed `epoch_end`; its follower must bootstrap again and
cannot splice the new epoch into its old cursor.

`store restore` accepts a SQLite database, including its committed WAL state.
It uses SQLite `VACUUM INTO` for a consistent snapshot in a staging directory
beside the destination, checks that copy, publishes it without replacing
anything, then adopts it. The staging directory is created owner-only (0700) on
Unix; on other platforms it has the default access of its parent. A destination that appears meanwhile is left
untouched. This command is
separate from `quipu restore`, which reads a reconstruction pendant/text pack.
The source store ID is preserved; the destination epoch is new.

A snapshot of an enforced store refuses by default and leaves no output, even if
the source is adopted while the restore runs. This covers a still-active owner and a snapshot taken before that
owner was retired by a local transfer. Either could otherwise yield a second
enforced writer for one `store_id`. `--independent-recovery` (library:
`Store::restore_independent`) accepts that risk for disaster recovery. The
receipt then reports `exclusive: false` and the `store_id`. It neither stops nor
retires another writer. Enrolled, retired and incomplete sources refuse with or
without it. A snapshot carries no record of a later retirement, so the operator
must confirm that no successor is active. A never-enforced legacy source is
still restored without the flag, and its original stays writable.

Existing explicit
pendant/text-pack restore and offline term-space respace also adopt their new
placement after verification; ordinary file open never does. Explicit adopt
establishes lineage metadata only; a subsequent owned open performs ordinary
legacy migrations. It does not populate other excluded local authority rows in
a restored artifact.

The ownership file's adopted epoch must match the sticky marker's adoption
epoch. Freeze/thaw can mint later current log epochs without changing that
adoption record or the host/path owner. This guard cannot detect a
privileged raw replacement of the same lineage at its already owned path;
restoration must use the explicit restore/adopt operation.

## Failure and rollout boundary

An epoch commit and filesystem rename are separate durability boundaries.
An adoption error may follow a committed epoch change. Inspect the database
and record before deciding what to do next; do not report success or blindly
retry. The committed marker remains `pending` until the file is durable and
completion is recorded. A repeated adopt against a pending operation refuses
without minting another epoch; recovery needs an explicit operator disposition.
A failure after a restore is published, during its adoption, retains the
destination for inspection; it is not deleted across an uncertain completion.
A killed process can leave a `.quipu-restore-*` staging directory, which is
never an owner and holds only a copy.

Stage A deployment does not automatically enforce existing legacy stores.
Explicit adoption activates the sticky boundary and is an operator action;
source approval does not authorize adoption of any production store. Plan the placement,
active sessions, follower re-bootstrap and rollback before activation. Rolling
back code does not restore an old stream epoch or authorize cursor reuse.
Ownership files are local authority and must not be transported as a way to
authorize a reconstruction on another host/path.

## Local transfer

On supported Unix hosts, the library call
`Store::transfer_local(source, destination, expected_store_id, expected_epoch)`
moves an unenrolled, enforced placement into a **new** path in trusted local
storage. It has no CLI or startup caller. A stale predecessor, a replica with
progress metadata, an existing destination or a busy writer refuses. Use
`restore` only for independent recovery. It preserves the source and grants
no exclusivity.

The source takes SQLite's immediate writer lock, checks its current binding
and writes a create-only, synced `.ownership.retired` record beside the DB.
Even an incomplete record blocks future writes. The same lock covers a
durable pending marker in SQLite. Earlier commits are included. Later writes
on retained handles fail the existing commit fence. The source ownership
sidecar stays unchanged.

Only this call can install its fresh, sealed snapshot at the destination.
The pending marker travels with the snapshot. The destination verifies the
installed file, transfer record and seal, syncs its new binding and commits
a fresh epoch before returning success. A supplied copy or replayed record
cannot resume activation. See the [retained writer, race and interruption
tests](../../src/store/ownership_transfer_tests.rs).

After an error inspect both paths read-only. There may be zero writers or a
committed destination with a lost reply. Preserve the DBs, journals and
sidecars. There is no automatic resume or unretire operation. Reverting code
cannot safely restore authority. Keep retired paths closed to older binaries.

This assumes cooperating writers and stable local storage. The record
survives DB-only rollback, but privileged file replacement or whole-host
rollback is outside this guarantee. There is no signed receipt, remote
witness admission, cross-host activation or terminal replication control here.
The [physical-host qualification](ownership-handoff-plan.md) remains open.
