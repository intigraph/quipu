# Mini transaction declarations

## Discover and recover registrations

### Merge-held standalone proposals

In the protected owner map, an entry with only `graph` and `mini_directory`
creates a standalone proposal mini without a home catalog. It makes exactly
one graph writable:

```json
{"version":1,"owners":{"proposal":{"graph":"urn:example:proposals","mini_directory":"/private/minis"}}}
```

The directory must already exist, be canonical and private (mode 0700 on Unix).
Protect the owner map with mode 0600 and set `QUIPU_MINI_OWNERS` to its path.
Then run:

```sh
quipu mini register --owner proposal --name working \
  --writable urn:example:proposals --timestamp 2026-01-01T00:00:00Z
quipu mini list --owner proposal
quipu mini status --owner proposal --name working
```

To make more graphs writable, name each one in `additional_writable`. Quipu
never derives a graph name, so a writer that records provenance in a second
graph needs that graph listed too. This owner map authorizes two graphs:

```json
{
  "version": 1,
  "owners": {
    "proposal": {
      "graph": "urn:example:proposals",
      "additional_writable": ["urn:example:proposals#seeds-provenance"],
      "mini_directory": "/private/minis"
    }
  }
}
```

Register both graphs under a new proposal name:

```sh
quipu mini register --owner proposal --name with-provenance \
  --writable urn:example:proposals \
  --writable urn:example:proposals#seeds-provenance \
  --timestamp 2026-01-01T00:00:00Z
quipu mini status --owner proposal --name with-provenance
```

For `register` and `materialize`, pass `--writable` for `graph` first, then for
each `additional_writable` name in the same order. A missing, extra or reordered
name exits with status **64**, `error.code: "invalid-unbound-members"` and
`error.writes: "NONE"`.

**Upgrading:** earlier versions accepted the provenance graph
(`#seeds-provenance` appended, or `-seeds-provenance` when the graph already has
a fragment) without listing it. Add that name to `additional_writable` before
the next `register` or `materialize`. Proposals that already exist need no
change: `status` and `retire --reason abandoned` still work, before and after
you edit `additional_writable`, while `graph` stays the same.

`register` and `materialize` mint a new identity and epoch with an empty base.
The descriptor and status explicitly say `base: "UNBOUND"`, state `unbound`;
there is no home cut, catalog pin, pinned home shape revision or home path.
Local writes use the ordinary store pipeline, restricted to the registered
graphs. Native callers use `local::unbound::UnboundMini::open` and `transact`.
References refuse because no home is bound. Listing returns a name-sorted array
of standalone identities in `listing`; it does not claim home registry coverage.

`plan`, `merge`, `refresh`, receipt and recovery operations, `retire --reason final-merge`
and `retire --reason promoted` all exit with status **47** and report
`error.code: "catalog-unbound"` and `error.writes: "NONE"`.
Abandonment works with `retire --reason abandoned --timestamp ...`; it fences
future writes and keeps the proposal file readable. Binding, release and
promotion are unavailable. A future explicit bind protocol must record a
verified home base cut; adding a full catalog configuration alone does not bind
an existing standalone mini. Partial catalog entries refuse without defaults.

### Catalog-bound registrations

`quipu mini list --owner local` discovers registrations without a local mini
filename or journal. The protected owner map still selects the home owner.
Owner entries are validated independently: a malformed entry refuses only when
its key is selected with `--owner`, and `error.owner` names that key. Other
owners continue to list and operate normally. Invalid JSON, an unsupported map
version, or an invalid file envelope still refuses the map as a whole.
The `listing` object uses `quipu-mini-list/v1` and binds `owner` (store lineage)
and `log_epoch`. It includes every registration, including retired ones, ordered
by name. Each row contains `entry` (name, mini file identity, base cut and graph
declaration), `state`, and the last verified merge `last_receipt`.

States are `registered`, `materialized`, `merge-held`, `merged`, and `retired`.
These are recorded lifecycle milestones, rather than a probe of the local file.
Older homes without materialization receipts report `unknown` for an unmerged
registration and `lifecycle_complete: false`; they never infer materialization
from a missing file. `complete`, `truncated`, and `total` describe registry
coverage in one SQLite snapshot. This version reads all rows without a limit;
any read or verification failure fails the listing rather than returning a
partial success. A different owner lineage or epoch refuses.

```sh
quipu mini list --owner local
quipu mini recover --owner local --name working --lease-seconds 300
quipu mini hold --owner local --name working --lease-token TOKEN
```

`recover` takes an exclusive, durable lease for 1–3600 seconds (default 300).
Expiry uses the home process clock, never a timestamp supplied by the caller.
Keep the returned opaque token private. While a lease is live, every merge,
including a retry by the original owner, refuses with `recovery-fenced` (CLI
exit 44). A second recoverer also refuses, including the same principal.
Acquisition and merge admission serialize under the SQLite registry writer.
Expiry permits another acquisition or an ordinary merge without cleanup.

`hold` records a durable recovery hold receipt and releases the lease while
retaining the registration and file. It requires the current unexpired token;
an expired token cannot release a successor's lease. Successful retirement also
releases the lease in the home retirement transaction. To preserve a mini for
later inspection, finish with `hold`; to abandon it, use the existing `retire
--reason abandoned` flow. A lease does not grant extra graph write authority.

The server exposes `POST /mini/list` with JSON `{ "owner": "STORE_ID",
"log_epoch": "EPOCH" }`, and `POST /mini/recover` with those fields plus
`name` and optional `seconds`. `POST /mini/hold` adds `name` and `token` to
the scope fields. All three require an authenticated principal authorized by
the existing server credential policy for the served physical owner. An
anonymous open-write configuration is insufficient. The owner fields are
identity checks, never filesystem paths or authority claims; these endpoints
cannot select another file or routed owner. CLI access uses the protected
local owner configuration and the existing native ownership admission.

Native callers use `mini_fork::recovery::{list, acquire, hold}` after admitting
their owner authority. Routed callers use `GraphSetOwner`'s dedicated recovery
methods. A principal string is audit data and does not authenticate a caller.

`quipu mini register` and `quipu mini materialize` create a private mini with
write-time declaration bindings. Each local transaction binds its canonical
declaration map, including the distinction between an absent declaration row
and an empty map. The binding commits or rolls back with the local write.

## Select members and bound the base

Both `register` and `materialize` require an explicit graph set: repeat
`--writable IRI` for writable members and `--reference IRI` for read-only,
read-through members. A mini copies its writable members only; a reference
member is recorded and read at home (see
[Read-through reference members](#read-through-reference-members)).

For a catalog-bound mini, select **1 to 256 distinct graph IRIs** across both
roles, including at least one writable graph. Use exact IRIs. A graph cannot
appear twice, even in different roles. All writable graphs must share one home
file. A routed owner requires its complete catalog graph set as writable
members. The legacy owner allows a subset of its registered graphs.

The CLI checks each reference against the selected owner's store ID.
A reference to another owner fails with `unsupported-cross-owner-reference`
(exit 66). Standalone proposals have no home and cannot use references.

```sh
quipu mini register --owner local --name working \
  --writable urn:example:primary --writable urn:example:provenance \
  --base-row-budget 12000000 --timestamp 2026-01-01T00:00:00Z
```

`--base-row-budget N` overrides the selected owner's `base_row_budget` key in
the protected JSON file named by `QUIPU_MINI_OWNERS`. For example, set
`owners.local.base_row_budget` to `12000000`. Omission preserves the default
**10,000 rows per member**. The budget is an inclusive, finite row count;
zero admits only empty members and never disables the bound. A member above
the budget refuses with `base row budget exceeded`.

The count is **rows active at the cut**: `op = 1`, `tx <= cut`, and a valid
interval still open at the cut (`valid_to IS NULL OR retracted_tx > cut`).
This is the row set the mini copies, and the same set the merge planner reads
as a member's home base. Retracted history, and intervals closed at or before
the cut, are neither counted nor copied. Measure with the same transaction cut
and predicate before choosing a budget, for example 1.5 times the measured
active rows, rounded up.

The budget applies separately to every writable member, rather than to their
sum. Reference members are never copied, so no budget applies to them. Registration records the chosen budget in the home entry
and mini identity; materialization, base verification and later merge digests
reuse it. Older entries without this field retain the 10,000 default. The
standalone local-sync ROOT journal retains its separate default bound.

## Promote a frozen head

A registered mini with one writable archive can send its changes to home.
The home operator sets `QUIPU_MINI_ARCHIVES` to a JSON map from authenticated
principal IRI to exact archive IRI, for example
`{"urn:principal:alice":"urn:archive:alice"}`. The signer must match that
principal. Home must also have a current governed key registration and a
`ClientWriteGrant` covering that key, home lineage, graph and every changed
predicate. A shared bearer alone cannot promote. Neither spelling of ROOT is
eligible. The route cannot enroll keys or issue grants.

On Unix, freeze the mini using `client_changeset::mini::propose` with the
home member journal from the registered cut and a fresh `ProposalIdentity`.
Sign the returned `prepared` value with the existing registered key using
`prepared.sign(&key)`. Save that `SignedChangeSet` as private JSON beside
the mini, appending `.promotion.json` to its filename. The signature binds
the mini name, store, epoch, head transaction, cut, scrubbed declarations
and delta. Keep those bytes for recovery even if the mini advances.

For the CLI with the `remote` feature, add a dedicated remote owner to
the private `QUIPU_MINI_OWNERS` file. Replace the example public key with
the registered Ed25519 public key in hex. Use a private directory and files
with no group or other access.

```json
{
  "version": 1,
  "owners": {
    "archive": {
      "mini_directory": "/srv/minis",
      "graph": "urn:archive:alice",
      "home": "https://home.example",
      "token_file": "/srv/secrets/archive-bearer",
      "public_key": "<registered public key>"
    }
  }
}
```

Run `quipu mini promote --owner archive --name findings` to submit
`findings.db.promotion.json`. The CLI verifies the pinned signature and
uses HTTPS without redirects. MCP clients send the same signed object
inline as `proposal` to `quipu_mini_promote`.

1. Look up the operation with `action=lookup`. Only `absent` permits
   `action=apply`. The CLI performs this check automatically.
2. Home compares the registered cut with the signed proposal and merges
   against current data. A conflict returns `base`, `ours` and `theirs`
   per held slot. No slot commits and no receipt is created. Review the
   rows before preparing a new proposal. The CLI returns exit 35.
3. Confirm acceptance by lookup. Home verifies the receipt fingerprint
   and reconstructs the archive at the accepted transaction to check its
   hash, every insert and every deletion. The CLI compares the receipt
   and exact N-Quads with the signed request. The receipt comes from the
   authenticated home and has no independent offline signature.
4. If confirmation fails, the CLI reports `UNKNOWN` and exits 75. Preserve
   the signed file and retry the same command. Never change the operation ID
   to recover a lost response.

### Retire after remote promotion

Use a build with the `remote` feature. In the protected owners file, add
`"promotion": {"owner": "archive", "signer": "writer"}` to the **local**
bound owner. Replace `writer` with the registered signer. The remote owner
must pin the same graph and mini directory as the local registration.

Keep the original signed file. After checking acceptance, save the complete
JSON result from `mini promote` as `findings.db.receipt.json` beside
`findings.db.promotion.json` with mode 0600. For a custom mini filename,
append each suffix to that filename. Then run the following commands.

```sh
quipu mini retire --owner local --name findings --reason promoted --timestamp 2026-02-01T00:00:00Z
quipu mini status --owner local --name findings
```

Retirement performs only an authenticated lookup at the archive. It compares
the entire retained response and rebuilds the signed changeset from the
registered cut and current mini. A different head, signer, graph, operation
or result refuses retirement. Keep the files and retry the same command if
confirmation or closure is uncertain. The fence pins the exact evidence
across an interrupted retirement.

Check that `state.registry` is `retired`, `state.mini_fenced` is true and
`retirement.last_merge` is `promoted`. Compare `retirement.fenced_head`
with the selected transaction, `promotion.receipt` with the accepted receipt
and `promotion.inserted` and `promotion.deleted` with the original readback.
Status reads the local registry offline. The archive evidence is separate
from local merge history. Use `final-merge` for local merges and `abandoned`
only for explicit discard.

## Refresh a clean long-lived mini

```sh
quipu mini refresh --owner local --name working --timestamp 2026-02-01T00:00:00Z
```

Refresh retains the mini's identity and advances its recorded home cut by
replaying the home's change feed for writable members. Reference members remain
read-through. For `--owner local`, set `QUIPU_MINI_OWNERS` to the path of the
protected JSON file containing the `owners.local` entry. Refresh needs no
separate feature switch and enables neither client routing nor scheduled refresh.

Merge local proposals first, including held remainders. Refresh refuses them
with `unmerged-local-writes` (exit 41). Shapes pinned during materialization
are part of the clean cut and do not count as local proposals.
Current cuts pin only active home shapes; a shape removed after the cut
requires a new fork.
A changed home log epoch, unavailable
feed gap or unreplayable record requires a new fork: `refork-required` (exit 45).
A changed shape pin also requires a new fork. Each refresh admits at most
262,144 feed rows across transactions and a conservative 64 MiB encoded bound.
Larger gaps refuse with `refresh-limit` (exit 46), without applying a partial refresh.

The result's `refresh` object records an intent id, `from`, `through`, and
`rows_applied`. Rows, local cut and clean-head marker commit atomically. A
persistent local fence prevents proposals during reconciliation, and the home
registry blocks competing merges and retirement while its intent is pending.
A crash can leave the old cut or the complete new cut, with reconciliation still
pending. Retry `refresh` with the same owner, name and file: it uses the retained
home intent, verifies the local state, finishes the home baseline and releases
the fence. Do not remove protocol tables or force writes past the fence. An
interrupted operation can report `UNKNOWN`; inspect and retry before assuming
that it wrote nothing. The retained intent is integrity evidence under the
existing owner authority, not a new authentication capability.

## Declaration verification

`quipu mini merge` verifies the complete declaration set before planning or
writing at home. Verification and carriage use the same SQLite read snapshot.
Successful merges keep the home applier's identity and carry the mini's original
declarations in the receipt.

Merge exits with code **43** and a typed JSON error when verification refuses:

| Error code | Meaning | Recovery |
| --- | --- | --- |
| `declaration-binding-mismatch` | Declarations differ from the recorded bindings, are malformed, or contain an extra row. | Preserve the mini for inspection and create a fresh fork. |
| `declaration-binding-missing` | A binding is absent, or the mini uses an older or unsupported binding format. | Create a fresh fork from home. |

A declaration refusal writes no home transaction or receipt. Old minis are
refused by default; opening them with a newer writer does not backfill historical
bindings. Preserve their proposed changes and reapply them through the ordinary
write path of a fresh mini before merging.

Bindings use SHA-256 over versioned canonical JSON in the existing transaction
records; the mini identity record names the binding version. They detect changes
to stored declarations relative to those records. They do not authenticate a
writer or protect against replacement of both declarations and bindings by
someone with unrestricted write access to the entire database. Continue to
protect mini files and use the normal home admission gates.

## Carried-shape integrity

`quipu mini plan` and `quipu mini merge` compare the mini's current active
shapes with the revision pinned at materialization. Edited, added or removed
shapes refuse with `shape-pin-drift` before a home transaction or receipt is
written. The check reads the live registry in the same snapshot as planning;
shape rows beyond the latest data transaction cannot hide from admission.
Preserve a changed mini for inspection and create a fresh fork from home.

Run both process-level integrity controls with:

```sh
just test --locked --no-default-features --features shacl --test cli_mini merge_refuses_changed
```

## Private main-store HTTP conformance

The process-level conformance test materializes two disposable minis through
`quipu mini materialize` and serves each as a server's main database with
`read_auth = "bearer"` and distinct synthetic bearers. It checks `/knot`,
`/knot/status`, `/validate`, transaction-pinned `/query`, and `/watermark`;
anonymous requests and the other store's bearer receive 401, while `/health`
and `/version` remain public.

A retained `X-Quipu-Write-Id` is a no-replay fence: a repeated write returns
400 without advancing the watermark. Recover a lost answer using
[`/knot/status`](../reference/rest-api.md#completion-evidence-after-a-lost-response) with the original
request and write ID. The test also verifies that a pinned read stays unchanged
after a later write while the current read and watermark advance.

Run the focused test with:

```sh
just test --locked --test cli_mini --no-default-features --features shacl,onnx,server materialized_mini_main_supports_private_orchestrator_surface
```

## Diagnose an unproved materialization rollback

If `register` or `materialize` fails after the home reserves the mini's term
space, the CLI exits **75** with code `cleanup-unknown` and `writes: UNKNOWN`.
The home could not prove that the rollback completed. The JSON `error` object
then carries the underlying failure as `cause`:

```json
{"code": "cleanup-unknown", "writes": "UNKNOWN",
 "cause": {"stage": "fill", "kind": "sqlite:DiskFull",
           "message": "sqlite error: database or disk is full"}}
```

- `stage` is the materialization step that failed: `open`, `record`, `fill`,
  or `complete`.
- `kind` is a stable error class. A native mini refusal reads as
  `mini-quipu-refusal:<code>`. A SQLite failure reads as `sqlite:<result code>`.
- `message` is the underlying diagnostic, with absolute paths replaced by
  `<path>`, capped at 512 bytes.

Fix the cause, run `quipu mini list` to confirm whether a registration
remains, then retry under the same name.

## History stays at home

A catalog-bound mini holds each writable member’s active rows at its cut plus local
edits. It never copies history, so it cannot answer what was true before the
cut, or a valid-time question about any instant. Native callers read a member
through `MiniQuipu::member_rows_as_of(graph, as_of, home)`. For writable members:

- A current-state read, or a transaction position at or after the cut, is
  answered locally (`Answered::Local`).
- A history read with a home store supplied is answered at home as of the
  mini's cut (`Answered::Home`), so it never mixes in home changes the mini
  has not seen. A store of another lineage refuses with `wrong-owner`.
- A history read without a home refuses with `history-at-home`. The message
  names the home route: home lineage, epoch and cut transaction.
  `MiniQuipu::home_route()` returns the same route as data.

A local position before the cut has no home meaning. It refuses with
`history-at-home` through `MiniQuipu::at` and `member_rows_as_of`, even with a
home supplied; ask home with a home position. `MiniQuipu::admit_read` applies
the same check to any `AsOf` before a caller reads the store directly. The CLI
reports `history-at-home` with exit code 64.

## Read-through reference members

A reference member is recorded in the mini's catalog, with its home owner,
and holds none of its rows on the mini. Use it for graphs the agent reads but
never writes, such as a board's provenance and archive.

- `member_rows_as_of(reference, as_of, Some(home))` answers at home as of the
  mini's cut (`Answered::Home`), for a current read too. Home changes after
  the cut are not included.
- Without a home, the read refuses with `read-through-at-home`, naming the
  member and the home route. It is never answered empty. The CLI reports it
  with exit code 64.
- A local write to a reference member refuses with
  `X6 read-only-reference-member`, through `transact`, `transact_graphs` and
  the store's ordinary write path.

Queries over the writable members, such as readiness and dependency queries
over a board's primary graph, are answered locally.

## What a fork costs

`register` and `materialize` copy only writable members’ rows that are
active at the cut. They find those rows through the current-fact index and
read them in table order; they never walk a member's history. The new file
then holds those rows plus the store's secondary indexes, built once after the
copy. Every copied row is current, so the partial index `idx_current_gea`
would duplicate `idx_geav`; a mini leaves it out, and does not rebuild it when
opened. Every other index stays. Fork time therefore scales with:

- The active rows of the members. Each is read on the home, rendered into the
  base journal, copied, and read back once to prove the copy hashes to the
  recorded base digest.
- The size of the new file. Each fact's value is repeated in several indexes,
  so a mini of a few million rows can be several gigabytes, and writing it is
  the largest single cost.

On one measured home (a 57.6 GB file, 40.8 million fact rows) a fork of a
four-graph board with 4.87 million active rows, out of 10.3 million history
rows in those graphs, wrote a 6.3 GB mini. Three runs on a shared SATA SSD
took 290, 416 and 477 seconds. In the fastest run the stages were: home read
and base journals 73 s, registration 8 s, copy 46 s, index build 52 s, commit
79 s, copy verification 20 s and completion 10 s. The index build and commit
grew to 170–181 s and 68–123 s when the disk was busy. These timings describe this fixture.
Measure on your own storage before choosing a graph set or scheduling forks.

`examples/mini_fork_cost.rs` repeats this measurement on a disposable copy of
a home.

The same claim can be visible in two members, for example an item that is
still in a project graph and in its archive. A materialization carries it in
both members.
