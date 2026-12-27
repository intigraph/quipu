# Recover an enrolled store or graph set on another host

Status: proposed design; nothing here is built. **It changes a decision.** The
[witness design](ownership-witness-enrollment.md) excludes a takeover without
the old host ("Confirm that v1 has none"). This page adds one, under the
conditions set there: physical proof, and a distinct cause on the witness. It is
off by default, and each use needs the signed decision of a named human.

## Recommendation

An enrolled store is bound to its path, device and inode, so a copy is refused.
After a total loss there is therefore no supported way back.

Restore the legacy file and the owner file together from one backup, **import no
facts**, and move their ownership to a new generation at the witness. At 4.9
million facts and 58 GB, direct reads should be back after 15 to 40 minutes and
writes after 43 to 71 minutes. The server stays read-only until the full content
check has passed. These are sums of steps, [not a run](#e-time-and-memory).

| Alternative | Why not now |
| --- | --- |
| Automate today's emergency path: edit a copy, import every moved graph | 2.5 to 7.7 hours projected, and a returning old host still writes |
| Promote a second host that follows all the time | Minutes and little loss, but a permanent second host, and it needs the same witness step |

## A. The command

```sh
# 1. Dry run. Writes only to its private directory, never to the witness.
quipu store recover --backup DIR --config quipu.toml --journal-dir DIR \
  --source-proof proof.json --plan-out plan.json
# 2. A named human reads the plan and signs a decision, on another machine.
# 3. Execute exactly this plan. The same command resumes it.
quipu store recover --execute --plan plan.json --decision decision.json
# Before the set decision exists, the other possible outcome. It needs no file of
# the lost host: the first form reads the operation from the witness for signing.
quipu store recover --abandon OPERATION --config quipu.toml --request-out abandon.json
quipu store recover --abandon OPERATION --config quipu.toml --decision decision.json
```

The dry run is the default and can serve as a regular drill. It downloads nothing
and changes no store. It unpacks and hashes the backup in its private directory
and reports what would happen.

### Off by default, and only by a human

`--execute` and `--abandon` refuse unless all of this holds:

1. `[quipu.recovery] enabled = true` in a configuration file that only root can
   write. The default is `false`.
2. `approvers_file` names the humans who may decide, each with an Ed25519 public
   key. Root owns it. Its digest is in the backup receipt and in the plan, and a
   different digest refuses, so nobody can add an approver during the emergency.
3. `decision.json` is signed by one of these keys. It names the human, the
   action (`recover` or `abandon`), the operation ID, the plan digest, the reason
   and an [expiry](#expiry) of at most 24 hours. `--operator NAME` alone is not a
   decision. For `abandon` the plan digest is the one that the witness holds.

**No agent or service may start a takeover.** No agent, service or job key may be in
`approvers_file`, and no timer, job or remote endpoint calls the command. A
signature proves which key signed, not who held it. So the private keys stay with
the humans, on no host where agents or services run.

### What the decision is bound to

The plan is one JSON document. The signature covers its digest:

- a new operation ID, receipt digest, `approvers_file` digest and the SHA-256 of every file in the backup;
- the cut: time, last transaction and epoch of each store;
- the complete member set, the catalog digest, and revision R to R+1;
- for each store the witness head as read: the `Active` record and its version. The
  attempt number is reported but not bound, see [late reservations](#c-graph-sets-both-or-none);
- for each store the new placement: machine ID, path, device and inode of the
  unpacked file, principal and new epoch;
- the physical proof and the proof of the key revocation.

Before the first durable step, `--execute` computes all of it again. A moved head,
another file, another host, a missing member or an expired decision is a **stale
plan** and refuses. The way on is a new dry run and a new decision.

**Proof of the old host:** it is powered off or its storage is removed, *and* its
witness key is revoked. `proof.json` says who confirmed each of the two, how and
when. The command cannot check that it is true. A revoked key alone is not proof.

### Expiry

Expiry limits how long a signature can **decide** something. The witness enforces it, at
the moment it records the decision. Nothing that happened before counts: not a check, not
a pause, not the time of sending.

| Moment | An expired signature |
| --- | --- |
| Before the first reservation | Stale plan. Nothing happened: new dry run, new decision |
| Reserved, no set decision | The witness refuses `Recover` for this operation, for good. No extension and no second signature for the same plan. Two ways out, [below](#expired-before-the-decision) |
| `Recover` was recorded in time | Does not matter. Every later step must be completed, on any host, at any time, or the set would hang between two sides. This is the **only** thing allowed after expiry |
| `Abandon` is recorded | Does not matter. The missing abandoned outcomes are written |

**The rule at the witness.** In one atomic step it does three things, in this order:

1. The key already exists: answer "exists" and change nothing, at any time. The caller reads
   the record back. So a lost reply is resolved, also after expiry.
2. The record is a `Recover` and the witness's own clock has reached the expiry, or the
   witness cannot trust its clock: refuse, and store nothing.
3. Otherwise store the record with the time of the witness, and answer only when it is
   safely on disk.

A request that was delayed on the way counts by its arrival in this step. A check in the
command may save work, but nothing depends on it. The record carries the expiry of the
signed decision and the recorded time. A reader refuses a `Recover` whose expiry differs from the
signed one, or that was recorded at or after it.

**The clock is trusted** only if the operating system reports it as synchronised and it is not
behind the newest record. Otherwise the witness records no `Recover`. Reading, reservations
and `Abandon` stay possible.

#### Expired before the decision

Something may already be reserved, paused or copied. Two ways out, no third:

- **Abandon.** A human signs a fresh `Abandon`. The authority goes back to the old side, which
  may continue if it is healthy.
- **A new decision with a new number.** The same `Abandon` closes the expired operation first. Then
  a new operation starts, with a new ID, dry run, plan and signature.

Until one of them is complete the board stays read-only or down. The copy that the expired
operation made is not served, not used by the new operation, and not deleted by any program.
A human removes it.

**Checks.** Any doubt refuses:

- both files match the SHA-256 in the backup receipt, with no WAL beside them;
- store IDs, epochs, members and fences match the catalog of the same backup;
- a file that belongs to a set is refused alone;
- no multi-file batch is pending;
- every witness is `Active` at the authority named in the receipt. An older
  snapshot needs `--from-generation N`, which is part of the plan. A head that this
  same operation has moved is a [resume](#resume-on-the-same-or-another-host);
- the Quipu release is the one that wrote the backup, so no migration runs.

**The plan shows** old and new generation, epoch and path per store, cut time, last
transaction, missing parts and loss. Every write after the cut is lost: with a
daily backup, more than a day in the worst case. The witness cannot tell whether
a newer backup exists. Two ways to shorten this are open: a full copy of the owner
file every two hours, or only its changed pages to a second host. The lab run at
real size measures **both**. The second one is chosen only if its copy is
identical and the server is not disturbed, otherwise the first.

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
| Authority, release, content digests, digest of `approvers_file` | Yes | **Add** to the receipt |

## B. The witness decides

**What the witness must be able to do:** keep the first record for each key, and enforce the
[expiry](#expiry) in the same atomic step. An S3 server that ignores `If-None-Match` on
`PUT` is not suitable: it overwrites. Measured on 2026-12-25 with the real server on loopback:
Garage 2.2.0 and 2.6.0 both answer 200 to a second create and store the second record. A signed
URL with an end time does not close the gap either. Garage 2.2.0 refused a late request, but stored one
whose headers came in time and whose body came three seconds after the end. So recovery needs a
[small witness service](ownership-witness-service.md) with one database transaction per record,
without update or delete.
Quipu must test its witness and refuse one that overwrites.

The witness holds create-only records in one chain per store. Recovery adds three
record types. The *anchor* is the store with the lowest store ID of the set.

| Key | Record | Content |
| --- | --- | --- |
| `reserved/<g>/<k>`, **anchor** | `RecoveryReserved`, complete | The **full bytes** of the plan, the signed `recover` decision and both proofs |
| `reserved/<g>/<k>`, other stores | `RecoveryReserved`, reference | Operation, plan digest, key and digest of the anchor reservation |
| `decision/<g>/<k>`, **anchor only** | `SetDecision`: `Recover` | Digest of the anchor reservation and of the reservation of **every** other member, the expiry from the signed decision, the recorded time |
| same key | `SetDecision`: `Abandon` | Digest of the anchor reservation, operation, full member list, fresh signed `abandon` decision. No other reservation is named |
| `outcome/<g>/<k>`, each store | `Recovered` or `RecoveryAbandoned` | Digest of the set decision, restored cut |
| `active/<g+1>`, each store | The existing record | New owner and epoch; its predecessor is the digest of `Recovered` |

`Recovered` is not `Retired`: retiring says that the source sealed its last write.
Nobody sealed anything here. The ordinary `retire` and `abandon` refuse a
`RecoveryReserved`, and recovery refuses every ordinary reservation. So a loss
**during** a retirement stays refused: a sealed cut may exist.

- **The old host restarts:** the witness is ahead of its journal, so it refuses.
  An older release knows none of the new records and refuses too.
- **The old server still runs: it is not fenced.** It asks the witness only at
  startup; each commit checks only the local journal. A revoked key stops only a
  restart. That is why the physical proof is required. As a second line, a
  running server should read the head every minute and stop writing when it sees
  a newer owner. An unknown answer changes nothing.
- **Witness not reachable or not clear:** recovery and handover refuse. There is no
  override. An ordinary start of the owner follows [its own rule](#a-restart-while-the-witness-is-away).
- **Witness lost too:** refuse. A restored copy may miss the last record, so it
  counts as lost. The only way on is a separate command that gives the data a
  **new store ID** and enrollment. Followers refuse the other ID, so histories
  never mix.
- **Independence is a precondition.** The witness must share no host, no storage and
  no address with the store. This must be proven and recorded before a store is
  enrolled in production. If it is unknown, the store must not move.

### A restart while the witness is away

Today every start needs the witness. Without it the whole server exits, also the graphs that
are not enrolled, and also with `read_only = true` (measured on `bd34edc0d`). A server that already runs
goes on. A service restarts far more often than its machine, so this must change.

| Start of the owner | Writes |
| --- | --- |
| The witness confirms this owner | Yes. The server then writes a *permit* |
| Witness away, valid permit | Yes, and it reports "witness not confirmed" |
| Witness away, no valid permit | **Read-only.** It asks again every 10 seconds. After a confirmation, one restart opens writes |
| The witness answers, but refuses the key, or shows a reservation or another owner | Read-only, and a human is paged. An answer is never "away" |

"Away" means no connection, a timeout, a server error, or a witness that is in its own refusing
state after a restore. Local checks do not change: a journal, inventory or file that does not
match still refuses.

**Why this is safe.** Another host becomes the owner in two ways only. A takeover needs the old
machine off or its storage removed, and a machine that was off has a new boot. A handover starts on
the owner itself, which deletes the permit first. So a valid permit shows that neither has
happened since the last confirmation. Such a restart is as safe as a server that never stopped.

**The permit**

1. It lies **outside the store folder, in memory-backed runtime storage** such as `/run`, and never in a
   backup, snapshot or replica. Otherwise a restore could bring back a deleted permit together with
   its matching journal. Startup refuses a permit directory that is not memory-backed, or that lies in the store folder.
2. It is gone after a new boot and after a container restart. Both then start read-only. It must
   survive an ordinary service restart, so the service definition keeps the directory
   (systemd: `RuntimeDirectoryPreserve=yes`).
3. It names the boot ID, store ID, file identity, witness identity, owner, generation and
   journal digest. One permit is needed per store of a set. Any difference means no permit.
4. Only a start that the witness confirmed writes it. `retire` and every other transition delete it
   **before their first record at the witness**, under the same exclusive lock.
5. A running server that sees a newer owner deletes it, then stops writing.

It is new authority. The existing startup receipt stays a record for audits and admits nothing.

**What the program cannot see, so the runbook forbids it for an owner, by name:**

- Resuming a machine or container from a snapshot **with its memory**, or moving it while it runs.
  Boot ID and permit come back with it, and so does the running server. It counts as a new boot: restart it.
- Putting a removed disk back into the old machine while that still runs. After "storage removed"
  as proof, the disk may return only to a machine that has been powered off since.

**Read-only must be visible.** An alert fires when a store runs without a confirmation for five minutes,
and at once when it started read-only for that reason. A log line is not enough.

**Checked with a small model:** backup, restore, service, container and machine restarts, a takeover,
a handover that stops after any step, and a witness that comes and goes, in every order. In all 236
states there are never two owners, and no start opens writes during a handover. Each rule is needed:

| Rule left out | States with two owners |
| --- | --- |
| Permit inside the store folder | 4, by a restore after a handover |
| Permit deleted last instead of first | 4 |
| Boot not compared | 4, by a takeover |
| Resumed with memory | 112 |
| Disk back into the running machine | 4 |

**What stays:** after a reboot during a witness outage the store is read-only until the witness is
back. After a power cut the witness must therefore start by itself; an ordinary
restart with its own database is not a restore. In read-only, followers get no stream before PR 6.

## C. Graph sets: both or none

There is no transaction across two witness chains, and one winner per chain is not
enough: store A could be recovered and store B abandoned. So the set has **one**
decision, and it is durable before any store has an outcome.

1. Reserve the anchor. This one create stores everything that anybody needs later:
   it either exists complete or not at all. The dry run builds the exact record and
   refuses if it is above the limit of one record (64 KiB today). It holds no secret.
   Two rival recoveries meet here, and one wins.
2. Reserve the other stores, in store ID order. Without the matching anchor
   reservation a member reservation is not valid.
3. Create `SetDecision` at the anchor. This is the single point of no return.
   `Recover` needs the reservations of **all** members and carries their digests.
   `Abandon` needs only the anchor reservation. Both compete for the same
   create-only key, so one wins.
4. Every outcome follows it. A store's outcome is created only after the decision was
   read back, and it carries its digest. An outcome that contradicts the decision, or
   has none, makes the chain unreadable: everything refuses.

A single store is a set with one member and takes the same path.

**Abandon without the old journal.** Today `abandon` compares the journal of the
source, to be sure that it sealed no cut. After a total loss there is no journal.
The proof is different here: the reservation is a `RecoveryReserved`, for which no
source ever seals. A `SetDecision` with `Abandon`, signed by a human for this
operation, is the authority. It returns each chain to the old owner at generation g.
The files on the new host can then never start, because they name generation g+1.
The lost new host needs no physical proof for this: if it still runs, it finds the
decision and cannot recover any more.

**Late reservations.** A slow process of the abandoned operation may still reserve a
member afterwards. `Abandon` covers the operation in **every** member of the list,
whenever the reservation appears. So anybody who finds it writes `RecoveryAbandoned`
for it, with no new signature. Its bytes are fixed by the decision.

This moves the attempt number of that store, perhaps in the middle of the next
operation. Therefore a plan binds the `Active` record and not the attempt number.
Between the head in the plan and the reservation, only attempts that a recorded
`Abandon` ended may lie. Any other record in between is a stale plan. An operation
reserves each store once at most, so this cannot repeat.

- **No partial writable set.** The server starts a set only if every member is
  `active/<g+1>` under the same decision and the catalog is published.
- The catalog moves to revision R+1, each route to generation G+1 and its new
  epoch. The transaction that renews the legacy epoch also moves the fence rows;
  startup requires an exact match. The catalog is published last, and without it
  no server starts the set.
- The preparation seal stays unchanged. A new row in the owner file links the old
  file identity to the new one. Until PR 7 reads it, reverse and retire refuse.
- Every follower needs a new first copy, because its cursor names the old epoch.
  Grants pinned to R or G must be issued again.

## D. Durable steps

| Step | Durable change | If it stops here |
| --- | --- | --- |
| 1 | Dry run: unpack both files into a private directory on the target file system, hashing them | A human deletes it, or continue |
| 2 | Signed decision | It [expires](#expiry) |
| 3 | One transaction per file: epoch, enrollment binding, fence rows, and a `recovery` row | Resume. If the host is lost: start over, the witness knows nothing yet |
| 4 | Reserve the anchor with the complete plan, then the other stores | A reserved store cannot restart on the old host. Resume, or `--abandon` from any host |
| 5 | **Set decision** | `Recover`: no way back, only forward. `Abandon`: only back |
| 6 | Outcome for every store | Resume; the decision fixes each record |
| 7 | `active/<g+1>` for every store | Resume; each record is read back |
| 8 | Rename into place without replacing; journals, then inventories | Resume; without a journal no server starts |
| 9 | Enrolled open of both files, catalog, receipt | Resume |
| 10 | Start **read-only**, full check | Stays read-only |
| 11 | Check accepted, restart with writes | Stays read-only |

A lost reply is resolved by reading the exact key back.

### Resume, on the same or another host

A resume does not ask "is everything as at the start?". The heads have moved, and the
files are changed. It asks "is this a state that this operation produces?".

**The witness is the memory, from the first reservation on.** The anchor reservation
holds the plan, the signed decision and the proofs. Every later record follows from
them. A local intent file only saves work; losing it loses nothing.

| Witness state of the set | Allowed next step |
| --- | --- |
| No reservation, heads as in the plan | Reserve |
| Anchor reserved, no decision, any number of other reservations | Same placement: reserve the rest and decide. The witness refuses `Recover` after expiry. Any host, any time: a fresh signed `Abandon` |
| `Recover` | Write missing outcomes, then missing `active/<g+1>`. Never abandon |
| `Abandon` | Write the abandoned outcome of every reservation of this operation, also of late ones. Then a new plan |
| A reservation without its anchor reservation | Refuse |
| All `active/<g+1>` for **this** placement | Local steps 8 to 11 |
| `active/<g+1>` for another placement | This host is not the owner. Recover again, see below |
| Anything else, or unknown | Refuse |

**Changed files.** Step 3 writes the `recovery` row in the same transaction as the
change: operation, plan digest, SHA-256 of the unpacked file, cut and new
authority. A file is therefore one of three:

- no row, and its hash is the one in the plan: step 3 has not run;
- the row of this operation, with the device and inode, epoch, fences and last
  transaction that the plan gives: step 3 is complete, do not repeat it;
- anything else: refuse. Before the decision: a new plan with a new copy. After it: treat the
  new host as lost.

**The new host is lost too.** The next host needs no local file of it.

- *Before the first reservation:* start over with a new plan.
- *Before the set decision:* the third host reads the anchor reservation. It shows
  the operation, the members and the plan digest, also if no other store is reserved
  yet and nobody has kept the plan. A human signs `Abandon` for them. Then a **new**
  operation, with its own plan and decision, names the third host.
- *After `Recover`:* the third host first writes the missing outcomes and
  `active/<g+1>` for the lost placement. Their bytes are fixed by the decision, so any
  host writes the same ones. This makes nobody a writer, since that host is off.
  Then a **new** operation recovers from generation g+1. It needs new physical proof
  for the lost host, a revoked key, and a new human decision.

A resume on the same placement needs no new signature: it reads the recorded one
again, and [expiry](#expiry) says until when it counts. Another placement always needs
a new operation and a new signature.

**Checked with a small model:** two stores, a first host that can stop for ever at every
point with its check and its create as separate steps, a third host that knows only
the witness, a late member reservation, and expiry at any time. The first host never looks at
the time: it may send `Recover`, pause, and send it again. In all 420 reachable states:

- no two outcomes contradict each other;
- **no first `Recover` is recorded after the expiry of its signature.** The case does occur: in 6 states the
  witness refuses one;
- a `Recover` that arrives after a fresh `Abandon` changes nothing;
- a `Recover` recorded in time is completed after expiry;
- the third host alone reaches an end in at most 16 steps: operation 1 completed, or
  operation 2 decided.

The model finds the faults it should find. If only the sender checks the time, a late
`Recover` is recorded in 6 states. With only the plan digest in the anchor the third host gets stuck,
with the attempt number in the plan the next operation gets stuck, and with one decision per
store the outcomes contradict each other. The signature of operation 2 is taken as fresh; its
own expiry follows the same rule and is not modelled again. It is no proof for the real code.
PR 3 brings the model into the repository as a test.

## E. Time and memory

The clock starts with a prepared host. The time until a human has decided is extra.

| Step | Full read | Minutes | Basis |
| --- | --- | --- | --- |
| Download 17 to 21 GB | Of the archive | 5 to 25 | Assumed |
| Unpack and hash | Yes | 2.5 to 5 | Lab; hashing assumed to fit |
| New ownership, both files | No | 5.3 | Lab, for enrollment |
| Start, read-only | No | 2 to 5 | Assumed, with the known slow start fixed |
| **Direct reads are back** | | **15 to 40** | Sum |
| Full content check | Yes | 26 | Lab, one pass |
| Accept and restart | No | 2 to 5 | Assumed |
| **Writes are back** | | **43 to 71** | Sum |
| First copy for the main follower | Of its graphs | 10 to 16 | Projection |
| **Follower is back**, as the server works today | | **53 to 87** | Sum |

So reads fit into one hour, and writes only in the better half of the range.

### Read-only until the check has passed

The check is SQLite integrity plus the content digests of both files. Until it has
passed, the server accepts no write. A failed check then costs time and no data.

- **The file enforces it.** The `recovery` row starts as `unchecked`. A server refuses
  to start with an `unchecked` file unless `server.read_only = true`, so a forgotten
  setting cannot open writes. An offline command changes the row to `checked`. It
  needs the report of a passed check for exactly this file and cut.
- **Failed, stopped or unknown:** the row stays `unchecked`, the server stays read-only
  and a human is paged. An alert also covers a check that never reported. The way on is
  a new recovery from an older backup, with a new decision.
- **It affects the whole service.** `read_only` is one switch for the server. Graphs that
  have nothing to do with the set refuse writes too, and expiry and retention workers
  pause. Opening writes needs one more restart.

Tested on 2026-12-24 with two small synthetic stores, a real cutover and a loopback
witness. The server was the release build of `bd34edc0d` (`7cc1aaa97` plus the stream
admission fix). The refused start was seen on `7cc1aaa97`:

| Read-only start of an enrolled set | Result |
| --- | --- |
| Start with admission, `central_reads` on, reader pool in the process | Works |
| Read a moved graph | Works |
| `/update` to ROOT and to a moved graph | 403 `server_is_read_only` |
| Restart without `read_only`, then write | Works |
| `/share/asof`, `/replicate/stream` | **403: they count as write endpoints** |
| `scoped_replication` configured | **The server refuses to start** |
| Reader processes (`read_processes` above 0) | Refused by `process_pool::validate`, by reading |

Two things follow. The recovery configuration must leave out the replication
registries until the check has passed. And followers get no copy before that. PR 6
would let replication-only credentials read in this state. The follower would then be
back after 25 to 56 minutes. Without that part the design still works, with the times
above. The refusal to write to an `unchecked` file is mandatory in every case, also if
the replication part ships separately.

Leaving out the import alone still projects to 50 minutes or more. To stay below 8 GiB, recovery and check must also
avoid four existing calls: `VACUUM INTO` in `store restore` (rewrites the file),
`owner_cut` (whole file in memory), `read_prepare` (up to 4 GiB of journal), and the
member digest (a whole graph in memory). The check needs a streaming digest.

## F. What this does not protect against

- A false proof: an old server that still runs keeps accepting writes.
- A stolen approver key. The signature shows the key, not the person.
- Loss of the writes after the cut. If the old disk survives, there is no merge.
- Replay: a decision nonce spent after the cut is unspent; push deliveries may repeat.
- A cloned disk with the same machine ID, path, device, inode and journal.
- Forged records by anyone who holds a valid witness key.

## G. Pull requests and tests

| PR | Content | Tests |
| --- | --- | --- |
| 0 | Quipu tests its witness; the witness service with expiry | The overwriting server is refused. Against the real service, not an emulator: two at once, one wins; `Recover` paused before the store step and past the expiry refuses; clock not synchronised or set back refuses `Recover` but answers reads; same record again after expiry answers "exists"; update and delete refused by the database; a stop after the answer loses nothing |
| 1 | Running server watches the witness head; the permit and the read-only start | Resumed old host stops within one interval; an outage stops nothing. Every row of the start table; each permit field changed; permit directory on disk or in the store folder refused; restore of the folder after a handover; handover stopped after each step; service restart keeps the permit, container and machine restart do not; refused key pages |
| 2 | Receipt fields, read-only backup check | File from another set, missing file, changed byte, pending batch |
| 3 | New records, set decision and walk | Recover against abandon: one wins for the **whole** set. Outcome without or against the decision refuses. Old reader refuses. Ordinary retire and abandon refuse a recovery reservation. Record above the size limit refuses in the dry run. The model from section D |
| 4 | Dry run, plan, approvers and signature check | Off by default; no, foreign, changed, expired or agent-signed decision; decision for another plan or action; approvers file changed after the backup; each stale plan field; nothing written |
| 5 | Execute, abandon and resume, for one store and for sets | See below |
| 6 | Read-only until checked; replication reads in that state | `unchecked` refuses a writable start; failed, stopped and missing check stay read-only and page; report of another file refuses; every write endpoint 403 |
| 7 | Reverse and retire after a recovery; streaming check | Recover, write, reverse, equal digests |
| 8 | New store ID after a lost witness, if wanted | Follower refuses to join the histories |

**PR 5 runs as a matrix**, with sets of one, two and three stores. Stop after every
durable write of steps 3 to 9, also between two stores, and once with a lost reply for
each witness write. Then continue in each of three ways: same host; same host without
the intent file; another host without any local file. Every case must end in one of two
states: all stores active under one decision, or all back at generation g. The test
fails if a server ever starts writable with fewer than all members. Two processes
with opposed decisions, and two rival recoveries, run at every point.

**Loss before the decision, with an expired signature**, is one named test:

1. Reserve only the anchor. Then remove the new host completely: files, plan,
   decision and intent file. No copy of the plan is left anywhere else.
2. Move the witness time past the expiry. Do it once before the old process sends `Recover`, and once
   between its check and the store step at the witness.
3. A third host tries `Recover` with the recorded signature, and with a fresh one for
   the same plan: both refuse, and the witness is unchanged.
4. The third host reads the operation from the witness, and a fresh signed `Abandon`
   is recorded. An expired `Abandon` refuses.
5. The old process wakes up and reserves the second store. Run this before the
   abandoned outcomes, after them, and between the two reservations of the next
   operation. It is ended as abandoned with no new signature.
6. A new operation on the third host runs to the end, with all stores at g+1.

Its counterpart: the expiry passes directly after `Recover` is recorded, and the new host
is lost. A third host completes every outcome and `active/<g+1>` without any new
signature, and then recovers from g+1.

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
- `abandon` compares the journal of the source and a sealed cut: `abandon` in
  `witness/mod.rs`. Unknown key names stop the walk: `walk.rs`, same directory.
- `read_only` refuses replication registries: `replication_policy`,
  `src/server/replication_profile.rs`.
- Whole file or graph in memory: `owner_cut`, `routed_reverse_preflight.rs`;
  `digest_facts`, `set_lifecycle_digest.rs`.

**Assumed:** that the service manager keeps the permit directory as described (PR 1 tests it);
the lab times (synthetic stores, not repeated here); that the backup tool cuts both files at one
point; that a new store ID breaks no stored reference.

**Measured, and false:** an earlier version of this page assumed that an existing S3 server
honours `If-None-Match`. Garage does not, see [B](#b-the-witness-decides).
