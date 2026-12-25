# A small witness service

Status: proposed design; nothing here is built. It serves the
[witness of an enrolled store](ownership-witness-enrollment.md) and the
[recovery on another host](enrolled-store-recovery.md).

## Recommendation

Build `quipu-witness`: a separate program in this repository, behind its own feature, with
one SQLite file. It keeps the first record of a key, enforces the expiry of a recovery
decision, and refuses to serve when it may have lost a record.

The witness must keep the first record for each key and check an expiry in the same step. A
common S3 server does not have to do the first (Garage 2.2.0 and 2.6.0 overwrite) and has no
way to do the second. The server and the default build do not grow.

## What it speaks

Only what the client in `witness/s3.rs` uses, with the same request signature. Everything
else gets 405, and a `PUT` without `If-None-Match: *` gets 400.

| Request | Answer |
| --- | --- |
| `PUT` of a record | 200 stored; 412 the key exists, nothing changed; 422 a rule of the record is broken, nothing stored |
| `GET` of a record | 200 with the exact bytes, their digest as `ETag`, and the recorded time; 404 |
| List of one prefix | At most 513 names, so that the client's limit of 512 stays visible |
| Any request, key not allowed | 403 |
| Any request, service in the refusing state | 503 with one reason |
| Database or disk error | 500 |

Every answer after the signature check carries the identity of the witness and its newest
record number.

**403 and 503 must stay apart.** Quipu reads 503 as "away" and may then use its
[permit](enrolled-store-recovery.md#a-restart-while-the-witness-is-away). 403 is an answer,
never "away". Today's client reports both as unknown, so it needs a small change (PR 4).

**TLS** ends at a proxy on the same machine; the service listens on loopback only. The client
accepts nothing but `https`. The proxy must pass the `Host` header unchanged, because it is signed.

## One create

The body is read completely first, with a limit of 64 KiB and 10 seconds. Then, one at a time:

1. `BEGIN IMMEDIATE`. The key exists: 412, at any time.
2. The record is decoded with the shared decoder. An unknown type or version, or a record that
   does not belong to its key: 422.
3. Only for a `Recover`: the [clock](#the-clock) is trusted, the expiry is not reached, and
   the record matches the anchor reservation. Otherwise 422.
4. Insert the record with its number and the time, and commit with `synchronous=FULL`.
5. Write the [number file](#has-something-been-lost).
6. Answer.

**One check more than the recovery design asks for.** The anchor reservation holds the signed
decision and lies in the same database. So step 3 also compares its digest and the expiry with
the `Recover`. Without this a wrong `Recover` would take the only decision key: readers would
refuse it, and no `Abandon` could take its place. The service does not verify the human
signature. It knows no approvers, and every reader verifies it.

**No update, no delete.** Three triggers, not two. With triggers on `UPDATE` and `DELETE` alone,
`INSERT OR REPLACE` still replaced a record without an error (tested), because SQLite does not
run delete triggers for it by default. A third trigger refuses an insert when the name or number
exists. Triggers stop mistakes. They do not stop somebody with write access to the file.

**Probes** in `<prefix>-probe/` take the same path, or they would prove nothing. They skip step 2,
may hold 1 KiB, and are limited to 10,000 for each prefix. After that a new probe key gets 422, so
an enrollment refuses. A start uses one fixed key and goes on.

A new record type therefore needs a **new witness first, then a new Quipu**.

## The clock

A `Recover` is refused as expired when `now + largest possible error >= expiry`. The error is
the kernel's own estimate (`adjtimex`, readable without special rights). The clock is trusted
only if all four hold:

- the kernel reports it as synchronised;
- the largest possible error is at most one second;
- it is not behind the time of the newest record;
- since the last look it moved like the monotonic clock, within one second.

A clock that is wrong but called synchronised cannot be seen here. If it is ahead, a decision
expires early, which is safe. If it is behind, a `Recover` can be recorded late by that amount.
So the time source is part of the deployment check. Reads, reservations and `Abandon` need no
trusted clock.

## Has something been lost?

A restored database looks healthy. So the newest record number lies in a second place, the
*number file*, together with the identity and a running digest over all records. It is written
to a new file, synced and renamed. It lies outside the database folder and **in no backup**.

| Found at start | State |
| --- | --- |
| Number and digest agree | Serve. This is every ordinary restart, also after a power cut |
| Database exactly one record ahead, digest of the rest agrees | A crash between steps 4 and 5. Write the file, then serve |
| Database behind, empty or different; file missing or for another identity | **Refusing state**: 503 for every request |

While the service runs, a failed write of the number file also leads to the refusing state. No
read shows a record that the file does not cover. Otherwise somebody could act on a record whose
loss nobody would notice.

A snapshot of the **whole machine** brings both files back together, and the service cannot see
that. So each Quipu host remembers the identity and the highest number that it was shown, next to
its journal. A lower number, or another identity, is treated as a witness that lost something:
the host does not start writes from it and pages a human. This is not "away" and no permit helps.
A host can notice only the loss of what it saw itself.

**Checked with a small model:** commit, number file, answer, read, crash, start, backup and
restore in every order, up to three records.

| Rule left out | States that serve after losing a record that somebody saw |
| --- | --- |
| None | 0 of 210 |
| Answer only after the number file | 3 |
| No read of a record that the file does not cover | 3 |
| The number file itself | 10 |

With snapshots of the whole machine there are 171 such states if hosts remember nothing, and none
if they remember the number. That model treats all hosts as one memory; the limit above still holds.

## Leaving the refusing state

There is no HTTP route for it, only a local command:

```sh
quipu-witness status
quipu-witness open --decision decision.json --execute
```

The decision is signed by a named human. It gives the identity, the number of the database, the
hosts that were asked, and the reason. The command is a dry run without `--execute`. It stores the
opening as a record of its own, so it stays visible.

**A database that is behind may not be opened.** A lost record may be the one that made
another host the owner. The human collects the remembered number from every host that ever used
this witness, also from those that are off.

- **Every one is at or below the number of the database:** nothing that a host remembers is
  missing. Open. This is the case when only the number file was lost.
- **One is higher, or one host cannot be asked:** the witness counts as lost. Make a new one with
  a new identity. Each store then gets a **new store ID** and a new enrollment, as in the
  [recovery design](enrolled-store-recovery.md#b-the-witness-decides).

The command cannot check that the list of hosts is complete. The decision names the hosts, so
this is a statement of a person and not a silent gap.

## Identity and keys

- `quipu-witness init` makes a random identity once and refuses an existing database. The
  configuration of each store pins it. The client refuses another identity.
- A key names the prefixes where it may create, always with their probe space. **Every key may
  read and list everything**: a takeover must read the chain of the lost host. Records hold no
  secret.
- A revoked key gets 403 at once, without a restart of the service.
- Key files must be readable by the service user only. No secret appears in logs, errors, metrics
  or `--help`.

## Operation

| Topic | Rule |
| --- | --- |
| Place | No shared host, storage, power or address with a store. A witness that shares one is not a witness |
| Start | By itself after a power cut, before or after Quipu |
| Backup | Daily, with SQLite's own copy, without the number file. It helps to read the past, not to go on after a loss |
| Copies | One. A second writable copy would be a second truth |
| Upgrade | Stop, replace, start. No schema change in this version |
| Metrics | Up, refusing state and reason, clock trusted, newest number, refused creates by reason, age of the last good backup |

**When it is away:** a running owner goes on; a restart in the same boot goes on with its permit;
a restart after a new boot is read-only. Recovery and handover wait.

## Steps

| PR | Content | Proof against the real program over HTTP |
| --- | --- | --- |
| 1 | Create, read, list, keys, identity, triggers, number file, refusing state, metrics | 40 races with two clients and with eight: one winner, first bytes stay. `kill -9` after an answer, 100 times: every answered record is there. Older database, empty database, missing file: 503. Foreign prefix: 403. The checks of a start and of an enrollment pass |
| 2 | Clock, `Recover`, comparison with the reservation; after the record types exist in the shared decoder | Expiry between arrival and transaction, slow body, clock not synchronised, clock set back: nothing stored. The same record again after the expiry: 412. Wrong expiry or digest: 422, and an `Abandon` still wins the key |
| 3 | `open`, backup, operator page | A decision with a number above the database refuses |
| 4 | Client: pin the identity, remember the number, tell 403 from 503 | Lower number and other identity refuse; 503 counts as away, 403 does not |

Each rule gets one test that fails without it. PR 1, 3 and 4 come before a store is enrolled in
production. PR 2 is needed before a recovery on another host.

Choosing a host, keys, the alert after five minutes and the backup job belong to a deployment, not
here.

**Rollback:** nothing uses the service until a configuration names it. Afterwards a store cannot
simply go back to another witness: its chain lives here. That needs a new enrollment.

## Open for the reviewer

1. In the refusing state **reads also get 503**. A warning on an ordinary answer would be missed by
   every client that does not know it. The operator reads with the local command.
2. The comparison with the anchor reservation makes the service know one relation between two
   records. Without it, one wrong `Recover` blocks a chain for good.
3. "One host cannot be asked" counts as lost. This is strict, and it can cost every store its ID.
