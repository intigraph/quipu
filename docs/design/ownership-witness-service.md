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

Every answer after the signature check, the 503 too, carries the *height* of the witness: its
identity, the newest record number and the running digest up to that number. Every request
carries, inside its signature, the height that this host [remembers](#what-each-host-remembers).

**The order of the checks is fixed:**

| | Check | Answer | What the host may conclude |
| --- | --- | --- | --- |
| 1 | Signature wrong, key revoked, or key not allowed here | 403, also while the service refuses | Refused. The [permit](enrolled-store-recovery.md#a-restart-while-the-witness-is-away) does not help |
| 2 | The remembered height contradicts the database | 503 `history-lost`; from now on for everyone | Loss. The permit does not help, a human is paged |
| 3 | The service is waiting or refusing | 503 with the reason | Away. A valid permit of this boot counts |
| 4 | Everything else | As in the table above | |

The host also checks for itself, before it looks at the status: another identity, a lower
number, or the same number with another digest means loss, **even on a 503**. Only then does it
ask whether the witness is away. A 502 or 503 from the proxy carries no height; no connection and
a timeout do not either. Those are ordinary outages. Today's client reports a 403 and a 503 as
the same unknown, so it needs a change (PR 4).

**TLS** ends at a proxy on the same machine; the service listens on loopback only. The client
accepts nothing but `https`. The proxy must pass the `Host` header unchanged, because it is signed.

## One create

The body is read completely first, with a limit of 64 KiB and 10 seconds. Then, one at a time:

1. `BEGIN IMMEDIATE`. The key exists: 412, at any time.
2. The record is decoded with the shared decoder. An unknown type or version, or a record that
   does not belong to its key: 422. A type whose checks are not built yet is unknown here, also
   if the decoder can read it. So a `Recover` gets 422 until PR 2.
3. Only for a `Recover`: the [checks below](#what-a-recover-must-match). Otherwise 422.
4. Insert the record with its number and the time.
5. Only for a `Recover`: read the [clock](#the-clock) again. Not trusted, or the expiry is
   reached: `ROLLBACK` and 422. This is the last step before the commit, so a pause after step 3 does
   not help a late record.
6. Commit with `synchronous=FULL`, write the [number file](#has-something-been-lost), answer.

A pause between step 5 and the commit remains. It changes no result: the transaction holds the
only write lock, so no `Abandon` can come between. A reader who sees no decision after the
expiry has learned nothing; only a recorded `Abandon` ends an operation.

### What a `Recover` must match

The decision key can be used once. A wrong `Recover` that is stored would block it: readers would
refuse the record, and no `Abandon` could take its place. So the service compares everything
that lies in its own database, in the same transaction:

- the anchor reservation exists at its key, is complete, and has the digest that the `Recover` names;
- operation, plan digest and expiry are those of the anchor reservation;
- the members are **exactly** the stores of the plan in that reservation: none missing, none
  twice, none foreign;
- for each other member, its reference reservation exists at the key with the planned
  generation, has the digest that the `Recover` names, and points back to this anchor
  reservation, operation and plan;
- for each member, that reservation is the newest record of its chain, and the generation in it follows
  the active one.

Any difference: 422, nothing stored, and an `Abandon` can still win the key. The service does not
verify the human signature. It knows no approvers, and every reader verifies it.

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

A restored database looks healthy. Three things together show a loss.

### The number file

It holds the height and lies outside the database folder and **in no backup**. It is written to
a new file, synced and renamed, after each commit and before the answer. It shows a restored *database*.
No answer shows a record that the file does not cover.

### What each host remembers

A copy of the **whole machine** brings database and number file back together, and they agree. Only
somebody else can notice. So each Quipu host stores the newest height that it was shown,
durably and **before it acts on the answer**. It lies next to the journal and is in no backup.
A host without it says "nothing remembered".

The service keeps the running digest of every record. So it can compare a remembered height with its own
history at that number, also when it has gone on since. A higher number or another digest is a loss.
A host with a wrong memory can therefore stop the witness. That is the safe side.

### A new boot waits for every host

Comparing is not enough. Host A has seen record 7, host B only record 6, and the machine is put back
to 6. If B comes first, it writes another record 7, and nobody has refused anything yet. So:

| Found at start | State |
| --- | --- |
| Same boot (a marker in `/run`, as for the permit), and the file agrees | **Serve** |
| New boot, and the file agrees or is exactly one record behind | **Wait**: 503 to everyone, but each request already delivers a remembered height |
| All hosts on the list have asked in this boot, and none contradicts | **Serve**, by itself |
| Any contradiction, at any time, also while serving | **Refuse** as lost |
| Database behind the file, empty or different | **Refuse** as lost |
| Number file missing or damaged | **Wait** for a [human](#when-a-human-must-decide) |
| A host on the list says "nothing remembered" | It counts as **not asked**. The service goes on waiting |

After a power cut this needs no hand: a host whose witness is away asks every 10 seconds. One
record more than the file is the crash between commit and number file; nobody was told about it, and the service
completes the file.

**The list of hosts** is part of the history, not of the configuration: a rollback would
also bring back an older configuration. Adding or removing a host is a record, signed by a
human. It counts only after every host that stays on the list has remembered it. So a rollback to before the
change is noticed by a host that is still asked. A new key may create nothing before that.

### Checked with two models

Each explores every order of its steps. The first treats everybody who saw a record as one, with up to
three records: commit, number file, answer, crash, restore of the database.

| Rule left out | States that serve after losing a record that somebody saw |
| --- | --- |
| None | 0 of 210 |
| Answer only after the number file | 3 |
| No read of a record that the file does not cover | 3 |
| The number file itself | 10 |

The second has **two hosts with separate memories**, either of them absent for any time, and restores the whole machine.
It allows another record at the same number.

| Case | States that serve after a loss |
| --- | --- |
| A new boot waits for every host | 0 of 486 |
| No waiting, hosts compare when they ask | 184 |
| A host acts before its memory is durable | 1055 |
| A human wrongly states "not restored" | 184; 0 once the other host has asked again |
| No waiting, numbers without digests | 92 even after the host has asked again |

Changing the list of hosts is argued above, but it is not in the models.

### What stays outside, so the deployment must exclude it

- **A snapshot with memory, a live move, or a running copy.** The boot marker comes back too. The service must
  run where nobody takes such snapshots, on a machine of its own. The operator page forbids them by name.
- **A restored disk image may not serve by itself.** The wait does that, as long as one host saw
  something newer. The machine is started without a network first, and a human compares.
- **A host and the witness put back together, on the same day.** If no other host saw the lost record,
  nobody can know. No host may be restored as an image without a new enrollment.

If the deployment cannot show that these hold, no store is enrolled.

## When a human must decide

There is no HTTP route for it, only a local command:

```sh
quipu-witness status
quipu-witness open --decision decision.json --execute
```

It is a dry run without `--execute`. The decision is signed by a named human and is valid once. It
binds the identity, the height of the database, and the list of hosts with the height that each one
remembers. The command compares each of these with the digest at that number, and records the opening in
the history.

| Situation | Can it be opened? |
| --- | --- |
| Number file missing or damaged, every host has shown its memory, none contradicts | Yes |
| The file, or any host, knows a higher number or another digest | **Never.** Lower numbers from other hosts change nothing |
| One host cannot be asked, or remembers nothing | **No.** It counts as lost |

**Lost means:** a new witness with a new identity. Each store then gets a **new store ID** and a new
enrollment, as in the [recovery design](enrolled-store-recovery.md#b-the-witness-decides).

## Identity and keys

- `quipu-witness init` makes a random identity once and refuses an existing database. The
  configuration of each store pins it. The client refuses another identity.
- One key belongs to one host. It names who remembers.
- A key names the prefixes where it may create, always with their probe space. **Every key may
  read and list everything**: a takeover must read the chain of the lost host. Records hold no
  secret.
- A revoked key gets 403 at once, without a restart of the service, and also while the service refuses.
- Key files must be readable by the service user only. No secret appears in logs, errors, metrics
  or `--help`.

## Operation

| Topic | Rule |
| --- | --- |
| Place | A machine of its own, without snapshots with memory, live moves or copies. No shared host, storage, power or address with a store. A witness that shares one is not a witness |
| Start | By itself after a power cut, before or after Quipu. It serves when every host on the list has asked |
| Backup | Daily, with SQLite's own copy, without number file and boot marker. It helps to read the past, not to go on after a loss |
| Copies | One. A second writable copy would be a second truth |
| Upgrade | Stop, replace, start. No schema change in this version |
| Metrics | Up, waiting or refusing with the reason, hosts still missing, clock trusted, newest number, refused creates by reason, age of the last good backup |

**When it is away:** a running owner goes on; a restart in the same boot goes on with its permit;
a restart after a new boot is read-only. Recovery and handover wait.

## Steps

| PR | Content | Proof against the real program over HTTP |
| --- | --- | --- |
| 1 | Create, read, list, keys, triggers, number file, remembered heights, list of hosts, waiting and refusing, metrics | 40 races with two clients and with eight: one winner, first bytes stay. `kill -9` after an answer, 100 times: every answered record is there. Older, empty or missing files: 503. **Whole state put back to an older copy, two clients with their own memories, the behind one first: no create is accepted; the other one then shows the loss.** Same number with another record: loss. Foreign prefix and revoked key: 403, also while refusing. `Recover`: 422 |
| 2 | Clock and `Recover`; after the record types exist in the shared decoder | Expiry between arrival and transaction, slow body, **pause between check and insert**, clock not synchronised, clock set back: nothing stored. The same record again after the expiry: 412. Member missing, twice, foreign, with another digest, operation or generation, or with a link to another anchor: 422, and an `Abandon` still wins the key |
| 3 | `open`, change of the list, backup, operator page | A higher number in the file or at any host, another digest, one host not named: refused. A decision used twice: refused |
| 4 | Client: pin the identity, remember before acting, read the answer in the fixed order | 503 with another identity or lower height and a valid permit: no writes. 403 and a valid permit: no writes. **No connection, or a 503 that fits, with a valid permit of this boot: writes.** Crash between answer and memory: nothing was acted on |

Each rule gets one test that fails without it. PR 1, 3 and 4 come before a store is enrolled in
production. PR 2 is needed before a recovery on another host.

Choosing a host, keys, the alert after five minutes and the backup job belong to a deployment, not
here.

**Rollback:** nothing uses the service until a configuration names it. Afterwards a store cannot
simply go back to another witness: its chain lives here. That needs a new enrollment.

## Decided in the review

1. In the refusing state reads and lists get 503 too.
2. A `Recover` is compared with its anchor reservation, and with every member.
3. For an opening, one host that cannot be asked means that the witness is lost.

## Open for the reviewer

A power cut may stop the witness and destroy a host at the same time. Then nothing was restored,
but that host never asks again, and the service waits for ever. By rule 3 it counts as lost, and every store needs a new ID before it
can move. The other way is a signed statement of a human that the machine was not restored. The model shows its price: a wrong
statement serves after a loss until the missing host returns.

**Recommendation: keep rule 3 and do not build the statement.** It is the safe side, and nothing is written yet that
would make it hard to add. The price is known: after such a cut, a recovery on another host needs new store IDs.
