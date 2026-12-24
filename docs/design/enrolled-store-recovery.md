# Recover an enrolled store or graph set on another host

Status: proposed design; nothing here is built. **It changes a decision.** The
[witness design](ownership-witness-enrollment.md) excludes a takeover without
the old host ("Confirm that v1 has none"). This page adds one, under the
condition set there: physical proof, and a distinct cause on the witness.

## Recommendation

An enrolled store is bound to its path, device and inode, so a copy is refused.
After a total loss there is therefore no supported way back.

Restore the legacy file and the owner file together from one backup, **import no
facts**, and move their ownership to a new generation at the witness. This
should take 25 to 56 minutes at 4.9 million facts and 58 GB.

| Alternative | Why not now |
| --- | --- |
| Automate today's emergency path: edit a copy, import every moved graph | 2.5 to 7.7 hours projected, and a returning old host still writes |
| Promote a second host that follows all the time | Minutes and little loss, but a permanent second host, and it needs the same witness step |

## A. The command

```sh
quipu store recover --backup DIR --config quipu.toml --journal-dir DIR \
  --operator NAME --source-proof proof.json
# after reading the report, the same command with:
  --execute --plan SHA256
```

The default is a dry run. It writes nothing and can serve as a regular drill.
`--config` is the new host's configuration. `--plan` is the digest of the
dry-run report, so nobody executes without seeing what is lost.

**Proof before execution:** the old host is powered off or its storage is removed,
*and* its witness key is revoked. `proof.json` says who confirmed this, how and
when. The witness keeps it. The command cannot check that it is true.

**Checks.** Any doubt refuses:

- both files match the SHA-256 in the backup receipt, with no WAL beside them;
- store IDs, epochs, members and fences match the catalog of the same backup;
- a file that belongs to a set is refused alone;
- no multi-file batch is pending;
- the witness is `Active` at the authority named in the receipt. An older
  snapshot needs `--from-generation N` and is reported as such;
- the Quipu release is the one that wrote the backup, so no migration runs.

**Report:** old and new generation, epoch and path per store, cut time, last
transaction, missing parts and loss. Every write after the cut is lost: with a
daily backup, more than a day in the worst case. The witness cannot tell whether
a newer backup exists.

**What the backup must hold.** Today: both files, receipt, catalog.

| Item | Needed? | Source |
| --- | --- | --- |
| Enrollment journals | No | Rebuilt from the witness. Keep them out: an old journal is a rollback |
| Inventories, sidecars | No | Rebuilt: path, device and inode are new |
| Witness state | Yes | Read live, never from a backup |
| Witness keys and CA | Yes | Secret store, a new key; the receipt names only the profile |
| Exact plan bytes | For a later reverse | Already sealed inside the owner file |
| Coordinator journal | For a later reverse or retire | **Add**: it holds the sealed legacy digests |
| Read policy, grants, credential registry | For reads | **Add**: they cannot be rebuilt |
| Authority, release, content digests | Yes | **Add** to the receipt |

## B. The witness decides

The witness holds create-only records in one chain per store. Recovery adds:

1. `reserved/<g>/<k>`: the existing request record, naming the new placement.
2. `outcome/<g>/<k>`: a **new type**, `Recovered`: restored cut, operator, proof.
   It is not `Retired`, which says that the source sealed its last write.
3. `active/<g+1>`: the new owner with a new epoch.

- **The old host restarts:** the witness is ahead of its journal, so it refuses.
  An older release cannot read `Recovered` and refuses too.
- **The old server still runs: it is not fenced.** It asks the witness only at
  startup; each commit checks only the local journal. A revoked key stops only a
  restart. That is why the physical proof is required. As a second line, a
  running server should read the head every minute and stop writing when it sees
  a newer owner. An unknown answer changes nothing.
- **Witness not reachable or not clear:** refuse. There is no override.
- **Witness lost too:** refuse. A restored copy may miss the last record, so it
  counts as lost. The only way on is a separate command that gives the data a
  **new store ID** and enrollment. Followers refuse the other ID, so histories
  never mix. Prevention: the witness must share no host and no disk with the store.

## C. Graph sets: both or none

- There is no transaction across two witness chains. Recovery reserves both, in
  store ID order, before it completes either. The first reservation picks the winner.
- The catalog moves to revision R+1, each route to generation G+1 and its new
  epoch. The transaction that renews the legacy epoch also moves the fence rows;
  startup requires an exact match. The catalog is published last, and without it
  no server starts the set.
- The preparation seal stays unchanged. A new row in the owner file links the old
  file identity to the new one. Until PR 7 reads it, reverse and retire refuse.
- Every follower needs a new first copy, because its cursor names the old epoch.
  Grants pinned to R or G must be issued again.

## D. Durable steps

An intent file, written first, fixes the operation ID, epochs and paths. The same
command then resumes the same operation. A local lock stops a second run.

| Step | Durable change | If it stops here |
| --- | --- | --- |
| 1 | Unpack both files into a private directory, hashing them | Repeat |
| 2 | One transaction per file: epoch, enrollment binding, fence rows | Repeat; the files stay marked as enrolled |
| 3 | Rename into place without replacing; write sidecars | Repeat; without a journal no server starts |
| 4 | Reserve every store | The old host cannot restart. Repeat, or `--abandon` |
| 5 | `Recovered` for every store | **No way back.** Nobody can write; repeat |
| 6 | `active/<g+1>` for every store | Repeat; the record is read back |
| 7 | Journals, then inventories | Repeat |
| 8 | Enrolled open of both files, catalog, receipt | Repeat, then start the server |

A lost reply is resolved by reading the exact key back. `Recovered` and
`Abandoned` share one key, so one wins. If the *new* host dies after step 5, the
next one completes `active/<g+1>` for the dead placement, then recovers from
`g+1`. A loss during a retirement is refused.

## E. Time and memory

The clock starts with a prepared host and the decision made.

| Step | Full read | Minutes | Basis |
| --- | --- | --- | --- |
| Download 17 to 21 GB | Of the archive | 5 to 25 | Assumed |
| Unpack and hash | Yes | 2.5 to 5 | Lab; hashing assumed to fit |
| New ownership, both files | No | 5.3 | Lab, for enrollment |
| Start | No | 2 to 5 | Assumed, with the known slow start fixed |
| First copy for the main follower | Of its graphs | 10 to 16 | Projection |
| **Total** | | **25 to 56** | A sum, not a run |

**The full content check runs after the start**, while serving: SQLite integrity and
the content digests, about 26 minutes per pass (lab). If it fails, the server stops
writing and alerts, and the next recovery uses an older backup. Checking first
costs the hour: 50 to 85 minutes.

Leaving out the import alone still projects to 50 minutes or more. To stay below 8 GiB, recovery and check must also
avoid four existing calls: `VACUUM INTO` in `store restore` (rewrites the file),
`owner_cut` (whole file in memory), `read_prepare` (up to 4 GiB of journal), and the
member digest (a whole graph in memory). The check needs a streaming digest.

## F. What this does not protect against

- A false proof: an old server that still runs keeps accepting writes.
- Loss of the writes after the cut. If the old disk survives, there is no merge.
- Replay: a decision nonce spent after the cut is unspent; push deliveries may repeat.
- A cloned disk with the same machine ID, path, device, inode and journal.
- Forged records by anyone who holds a valid witness key.

## G. Pull requests and tests

| PR | Content | Tests |
| --- | --- | --- |
| 1 | Running server watches the witness head | Resumed old host stops within one interval; an outage stops nothing |
| 2 | Receipt fields, read-only backup check | File from another set, missing file, changed byte, pending batch |
| 3 | `Recovered` in model, codec and walk | Never two owners; old reader refuses; abandon against recover, one wins |
| 4 | Dry run | Stale snapshot, witness not reachable, witness lost; nothing written |
| 5 | Execute and abandon, one store | Stop at every step; lost reply; old host refused; two recoveries, one wins |
| 6 | Graph sets | As PR 5 for two chains; stop between the chains; one file alone refused |
| 7 | Reverse and retire after a recovery; streaming check | Recover, write, reverse, equal digests; failed check stops writes |
| 8 | New store ID after a lost witness, if wanted | Follower refuses to join the histories |

PR 1 must run on the old host before the loss, so it comes first. Support needs one
measured run at real size on two physical hosts.

## Verified in the code, and assumed

Verified by reading (function, file under `src/store/` unless a path is given):

- Restore refuses enrolled files; startup admits only the identical `Active` record:
  `restore`, `ownership_restore.rs`; `checked`, `ownership_admission.rs`.
- A commit checks the journal, not the witness: `state_on`, `ownership.rs`.
- One winner per key, and unknown record types refuse: `create` in `mod.rs` and
  `decode` in `records.rs`, both in `src/ownership_handoff_model/witness/`.
- Fences must equal revision and generation: `check_fence`, `graph_set_router.rs`.
- A new epoch or inode breaks the preparation, hence the refused `set-reverse`:
  `read_prepare`, `set_prepare_io.rs`. Plan bytes are inside: `Plan`, `set_prepare.rs`.
- Whole file or graph in memory: `owner_cut`, `routed_reverse_preflight.rs`;
  `digest_facts`, `set_lifecycle_digest.rs`.

**Assumed:** the lab times (synthetic stores, not repeated here); that the backup tool cuts both files at
one point; that the production witness honours `If-None-Match` and deletes
nothing; that a new store ID breaks no stored reference.
