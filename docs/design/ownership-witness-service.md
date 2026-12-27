# A small witness service

Status: the replacement has been selected. The service is still a design. It serves the
[witness of an enrolled store](ownership-witness-enrollment.md) and the
[recovery on another host](enrolled-store-recovery.md).

## Decision

Build `quipu-witness`: a separate program in this repository, behind its own feature, with
one SQLite file. It keeps the first record of a key, enforces the expiry of a recovery
decision, and refuses to serve when it may have lost a record.

The witness must keep the first record for each key and check an expiry in the same step. A
common S3 server does not have to do the first (Garage 2.2.0 and 2.6.0 overwrite) and has no
way to do the second. The server and the default build do not grow.

### Before enrolling a board graph

Keep the [endpoint check](../book/src/getting-started/configuration.md#what-the-witness-server-must-do)
when switching to this service. It can detect an overwrite. Passing it says nothing
about a decision that expires while the request is in flight.

Board enrollment waits for **all four [steps](#steps)**. Test the deployed server
software on an isolated fixture over HTTP. Race two different bodies for one key,
restart after the success reply and read back the winner's exact bytes. Then pause
a valid `Recover` inside the transaction until expiry. It must leave the key free
for `Abandon`. A retry of a decision recorded in time must still return 412.

Before enrollment, verify that neither ownership host shares power, storage,
network or a machine with the witness. Check the pinned identity, separate host
keys, daily backup and alert after five minutes without contact. If any of this
is unknown, leave the board unenrolled.

## What it speaks

Only what the client in `witness/s3.rs` uses, with the same request signature. Everything
else gets 405, and a `PUT` without `If-None-Match: *` gets 400.

| Request | Answer |
| --- | --- |
| `PUT` of a record | 200 stored; 412 the key exists, nothing changed; 422 a rule of the record is broken, nothing stored |
| `GET` of a record | 200 with the exact bytes, their digest as `ETag`, and the recorded time; 404 |
| *Ask* for the current opening, with a one-time number of the host | 200 with the opening and the same number, while waiting and while serving |
| *Show* the memory of a host, for one [opening](#a-new-boot-asks-every-host) | 204 counted; 503 not counted, another opening or nothing remembered |
| List of one prefix | At most 513 names, so that the client's limit of 512 stays visible |
| Any request, key not allowed | 403 |
| Any request, service refuses after a loss | 503 `history-lost` |
| Any request except *ask* and *show*, service waits | 503 `waiting` |
| Database or disk error | 500 |

Every answer after the signature check, the 503 too, carries the current *opening* and the
*height* of the witness: its identity, the newest record number and the running digest up to that
number. Every request carries, inside its signature, the height that this host
[remembers](#what-each-host-remembers) or "nothing remembered", and the opening that it is meant for. Only *ask* is meant for
no opening: it carries the one-time number instead.

A host with missing or damaged memory can only ask and show "nothing remembered".
It ignores every answer, even with a valid permit. The last column assumes intact memory.

**The order of the checks is fixed:**

| | Check | Answer | What the host may conclude |
| --- | --- | --- | --- |
| 1 | Signature wrong, key revoked, or key not allowed here | 403, also while the service refuses | Refused. The [permit](enrolled-store-recovery.md#a-restart-while-the-witness-is-away) does not help |
| 2 | The remembered height contradicts the database | 503 `history-lost`; from now on for everyone | Loss. The permit does not help, a human is paged |
| 3 | The service refuses after a loss | 503 `history-lost`, for *ask* and *show* too | Loss, as in 2 |
| 4 | *Ask* | 200 with the opening and the number, while waiting and while serving | [This is the current opening](#which-opening-is-the-current-one), if the number is still open |
| 5 | *Show* | For the current opening with a remembered height, 204. It counts once. For another opening, or with nothing remembered: 503, not counted | 204: my memory is known. It does **not** say that the service serves |
| 6 | The service waits, for hosts or for a human | 503 `waiting`, nothing done | Away. A valid permit of this boot counts |
| 7 | The request is meant for another opening | 503 with the current opening, nothing done | Ask, show, then repeat |
| 8 | Everything else | As in the table above | |

*Ask* and *show* come before the wait, because only they can end it. All other requests, reads and lists
too, have no effect until then. A start with the hosts A and B, opening 2, both remember 6:

| Request | Answer | Counted |
| --- | --- | --- |
| A creates, still for opening 1 | 503 `waiting` | |
| A asks | 200, opening 2 | |
| A shows for opening 1 | 503 | |
| A shows for opening 2 | 204 | A |
| A creates or reads for opening 2 | 503 `waiting` | A |
| B asks, then shows for opening 2 | 200, 204 | A, B: the service now serves |
| A creates for opening 2 | 200 | |

If B has lost its file instead, every *ask* gets 200 and every *show* gets 503.
Only A counts. A create still gets 503, even after B restarts.

A host with intact memory also checks for itself, before it looks at the status: another identity, a lower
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

For any difference in these comparisons the service returns 422 and stores nothing.
An `Abandon` can still win the key in those cases.

The comparisons miss a bad human signature when every reference is right. Quipu checks
the signature before sending. A faulty client with a host key or someone with a stolen
host key can still submit such a record. Without its own signature check the service
stores the `Recover`. Readers reject it. Every `Abandon` then gets 412. Recovery of this
set is locked for good. Each store needs a new store ID and a new enrollment.

### Open before PR 2

Choose before building PR 2. I recommend (a). The choice is still open.

- (a) Before inserting `Recover`, the service checks the human signature on the
  `recover` decision in the anchor reservation. The [plan](enrolled-store-recovery.md#what-the-decision-is-bound-to)
  in that reservation gives the digest of `approvers_file`. The service needs the file
  separately. It checks the digest before using the named human's Ed25519 key.
  If it cannot verify the decision, it returns 422 and leaves the key free.
- (b) Leave the check to Quipu and the readers. Accept the permanent lockout and
  enroll each store under a new ID if it happens.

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

It holds the height, the current opening with its state, and a loss once it is found. It lies
outside the database folder and **in no backup**. It is written to
a new file, synced and renamed, after each commit and before the answer. It shows a restored *database*.
No answer shows a record that the file does not cover.

### What each host remembers

A copy of the **whole machine** brings database and number file back together, and they agree. Only
somebody else can notice. Only enrollment creates a host's memory file, when adding the
host to the first list or to a changed list. An ordinary start, an *ask* and an answer
never create it. The file lies next to the journal and is in no backup. All processes of
a host use it under one lock.

With an intact file the host stores the newest height it was shown, durably and
**before it acts on the answer**. It also stores the opening for which it last showed its memory.

With a missing or damaged file the host says "nothing remembered". It saves no height
or opening from any answer and never acts. This holds across host restarts. The host
never counts, even for a human `open`. Treat it as lost or enroll it anew.

The service keeps the running digest of every record. So it can compare a remembered height with its own
history at that number, also when it has gone on since. A higher number or another digest is a loss.
A host with a wrong memory can therefore stop the witness. That is the safe side.

### A new boot asks every host

Comparing is not enough. Host A has seen record 7, host B only record 6, and the machine is put
back to 6. If B comes first, it writes another record 7, and nobody has refused anything yet. So
the service waits until every host has shown its memory.

An ordinary request does not prove that. It may have been signed before the host remembered 7,
and arrive later. So each wait is an **opening** with a random ID that is never used again:

1. The service starts an opening and writes it to the number file. Every answer names it.
2. A host with intact memory [asks for the current opening](#which-opening-is-the-current-one). Under its lock it reads
   its durable memory, stores the opening ID beside it, and signs both together. That is a *show*.
3. Only a show with a remembered height for the **current** opening counts. An older one never counts, but a contradiction
   in it still proves a loss.
4. When every host has been counted, the service writes "completed" to the number file, then the
   marker in `/run`, and serves.
5. From step 2 on, a host **acts only on answers of the opening that it stored**. An answer of an
   older one that was still on its way is dropped, and its result is unknown.

Step 5 is needed as much as the ID. Otherwise a host shows 6, and then acts on a late answer with 7.

#### Which opening is the current one?

The IDs are random and have no order. A host that has stored opening B cannot see from an old 503
with opening A that A is older. So **an ordinary answer never changes the stored opening**, neither a
503 nor a success. If it names another one, that is only a reason to ask:

1. Under its lock, a host with intact memory writes a new random number durably into its file, and then sends it with
   the question. There is one open question for each host, not for each process. A new number replaces the
   old one.
2. The service repeats the number in its answer.
3. Under the lock again, the host compares the number with its file. If it is the open question,
   the host reads its memory, stores the opening, deletes the question and signs the show, in one
   step. In all other cases it drops the answer.

| What arrives after the host has shown B | Effect |
| --- | --- |
| An old 503 that names A | At most a new question. The answer to it names B, and nothing changes |
| The late answer to an older question of any process of this host, naming A | Dropped, the number is no longer open |
| An old success for A | Dropped (step 5), its result is unknown |

So the order comes from the questions, not from the IDs. The answer that led to B belongs to the
latest question, and every older number is dead. A question that is asked later can only reach the
service that runs then: a service takes the exclusive lock of the database before it starts an
opening, and holds it as long as it runs. A second running copy of the machine stays
[outside](#what-stays-outside-so-the-deployment-must-exclude-it).

An answer may still name an opening that ended while the answer was on its way. That is safe: the
host has not shown its memory for the next opening yet. Whatever it does until then is in its
memory when it does. If a show was lost, the host reads its memory again and sends a new show.

A process that finds an open question waits for its answer first, up to the timeout of a request.
Only then does it ask a new one. So several processes do not cancel each other all the time.

| Found at service start | State |
| --- | --- |
| A recorded loss | **Refuse**, after every restart |
| The marker in `/run` names the opening that the number file calls completed, and the file agrees | **Serve**, same opening |
| Anything else, also a restart of the program in the middle of a wait, and the file agrees or is exactly one record behind | **Wait** with a new opening; nothing that was counted before stays |
| Database behind the file, empty or different | **Refuse** as lost |
| Number file missing or damaged | **Wait for a [human](#when-a-human-must-decide)**. Only the service number file is rewritten. A restart still waits for a human |

| While it runs | State |
| --- | --- |
| Every host that the list asks for was counted, none contradicts | **Serve**, by itself. If it waits for a human: go on waiting until `open` |
| A contradiction, at any time, also while serving | **Refuse** as lost. The loss is written to the number file before the answer |
| A required host starts or restarts with missing or damaged memory | It shows "nothing remembered" every time. It **never counts**. Neither wait can end |

With intact files after a power cut this needs no hand: a host whose witness is away asks every 10 seconds, and
shows its memory when the opening is a new one. One record more than the file is the crash between
commit and number file; nobody was told about it, and the service completes the file.

### Changing the list of hosts

The list is part of the history, not of the configuration. So a rollback brings back an older
list, and that list may lack a host that saw the lost record. Remembering by the hosts that stay
is not enough: start with A, add B, remove A, put the machine back to the time before B. Then only
A is asked. If A remembers nothing newer, the service serves, and what B saw is gone.

The rule: **before anybody new may act, every host of the old list remembers something newer than
the old list, also the host that leaves.** A change is two records, one change at a time:

| | Step | Who is asked in an opening |
| --- | --- | --- |
| 1 | A new host shows that it already remembers a height of this witness | Old list |
| 2 | `change`: the new list, signed by a human | Old **and** new list |
| 3 | Every host of the old and the new list shows that it remembers the `change`, **the leaving one too**. That is its fence | Old and new list |
| 4 | `done`: written by the service itself. Only now may a new host create, and only now is the key of the leaving host revoked | New list |

So whichever older list comes back, each host on it remembers something newer, or nobody has acted
since. This also holds for lists without a common host, and for several replacements in a row.

- **The leaving host cannot take part:** the change never gets its `done`. The service goes on
  until its next boot. Then it waits for that host for ever, and counts as lost. There is no
  exception.
- **The leaving host was deleted after `done`:** if an old list comes back, that host does not
  answer, and the service waits. That is safe.
- **A removed host comes back with its old key:** 403. If the machine was put back and the key is
  valid again, its memory contradicts, and that is a loss.

### Checked with models

Each explores every order of its steps. Every number counts the cases in which the service serves
although a host acted on a record that is gone. With all rules it is 0. "Yes": the search stopped at
the first loss. In both cases it is this one: B is shown, an old name of A arrives, then an old
success for A.

| Model | Rule left out | Loss |
| --- | --- | --- |
| **Database and number file**, up to three records | None | 0 of 210 |
| | Answer only after the number file | 3 |
| | No read of a record that the file does not cover | 3 |
| | The number file itself | 10 |
| **One opening**: two hosts, shows and answers that arrive late or never, restart of the program, whole machine put back | None | 0 of 52,306 |
| | A show must name the current opening | 28,188 |
| | A host drops answers of an older opening | 9,728 |
| | The same boot serves only after a completed opening | 82,033 |
| **The current opening**: two hosts, each with several processes and one shared file; questions, 503, successes and shows that arrive late or never | None | 0 of 274,971 |
| | An ordinary answer does not change the opening | Yes |
| | One open question for each host, not for each process | Yes |
| **The list**: three hosts, up to two complete replacements, put back to any earlier point | None | 0 of 17,602 |
| | The leaving host remembers the change | 7,033 |
| | During a change both lists are asked | 12,462 |
| | A new host acts only after `done` | 8,176 |

Step 1 of a change is not needed against a loss (0 without it). It only keeps a host without
memory from blocking the next boot. An earlier model with two hosts showed two more reasons: a
host that acts before its memory is durable (1,055), and a human who wrongly states "not
restored" (184).

A small program also runs the order of the checks for every state, request, opening and memory (320
combinations). With the earlier order, waiting before *ask* and *show*, the service never starts to serve.

Not in the models: messages in transit during a change of the list, more than two hosts in one
opening, and damage to a host's own memory.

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
binds the identity, the current opening, the height of the database, and the list of hosts with the
height that each one showed for this opening. The command compares each of these with the digest at
that number, and records the opening in the history. A human cannot supply a missing
height. If any host says "nothing remembered", `open` refuses even after repeated shows.

| Situation | Can it be opened? |
| --- | --- |
| Number file missing or damaged, every host has shown its memory, none contradicts | Yes |
| The file, or any host, knows a higher number or another digest | **Never.** Lower numbers from other hosts change nothing |
| One host cannot be asked, or its memory file is missing or damaged | **No.** It counts as lost |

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
| Start | By itself after a power cut, before or after Quipu. It serves when every host on the list has shown its memory |
| Backup | Daily, with SQLite's own copy, without number file and boot marker. It helps to read the past, not to go on after a loss |
| Copies | One. A second writable copy would be a second truth |
| Upgrade | Stop, replace, start. No schema change in this version |
| Metrics | Up, waiting or refusing with the reason, hosts still missing in this opening, a change without `done`, clock trusted, newest number, refused creates by reason, age of the last good backup |

**When it is away, with intact host memory:** a running owner goes on; a restart in the same boot goes on with its permit;
a restart after a new boot is read-only. Recovery and handover wait.

## Steps

| PR | Content | Proof against the real program over HTTP |
| --- | --- | --- |
| 1 | Create, read, list, keys, triggers, number file, remembered heights, list of hosts, waiting and refusing, metrics | 40 races with two clients and with eight: one winner, first bytes stay. `kill -9` after an answer, 100 times: every answered record is there. Older, empty or missing files: 503. **Whole state put back to an older copy, two clients with their own memories, the behind one first: no create is accepted; the other one then shows the loss.** The same with a show and a request that were signed before the boot and arrive late: not counted. **Program stopped in the middle of a wait, and again after a contradiction: it never serves.** Same number with another record: loss. **A start from waiting to serving, as in the table: ask 200, old show 503 and not counted, current show 204, every other request 503 until all hosts have shown. The same while it waits for a human: it serves only after `open`.** One required host repeatedly asks and shows "nothing remembered" across a host restart. Each show gets 503, the count stays short and the service never serves. Foreign prefix and revoked key: 403, also while refusing, and a height sent with them changes nothing. `Recover`: 422 |
| 2 | Clock and `Recover`; after the record types exist in the shared decoder | Expiry between arrival and transaction, slow body, **pause between check and insert**, clock not synchronised, clock set back: nothing stored. The same record again after the expiry: 412. Member missing, twice, foreign, with another digest, operation or generation, or with a link to another anchor: 422, and an `Abandon` still wins the key. All references right, human signature wrong: with (a), 422 and an `Abandon` still wins the key. With (b), readers refuse the stored decision and `Abandon` gets 412 |
| 3 | `open`, change of the list, backup, operator page | Whole state put back to before and into each step of a change, for {A} to {A, B} to {B}, for {A} to {B}, and for two replacements in a row: never a create. The leaving host is away: no `done`. A removed host with its old key: 403. A higher number in the file or at any host, another digest, one host not named: refused. A decision used twice: refused |
| 4 | Client: pin the identity, show its memory, remember before acting, drop answers of another opening, read the answer in the fixed order | An answer with a new record is held back, the host shows, the answer is released: not acted on. Two processes of one host, one lock: after B was shown, one gets the old 503 with A, the other the late answer to an older question with A, then both get an old success for A. The stored opening stays B, and nobody acts. 503 with another identity or lower height and a valid permit: no writes. 403 and a valid permit: no writes. **No connection, or a 503 that fits, with a valid permit of this boot: writes.** Crash between answer and memory: nothing was acted on. Remove the file before a new opening. Ask and show several times, restart the host and repeat. No height or opening saved, no action even with a permit, never counted, `open` refused, service never serves. Repeat with a damaged file |

Each rule gets one test that fails without it. PR 1, 3 and 4 come before a store is enrolled in
production. PR 2 is needed before a recovery on another host.

Choosing a host, keys, the alert after five minutes and the backup job belong to a deployment, not
here.

**Rollback:** nothing uses the service until a configuration names it. Afterwards a store cannot
simply go back to another witness: its chain lives here. That needs a new enrollment.

## Decided in the review

1. After a loss every request gets 503, reads and lists too. While the service waits, only *ask* and
   *show* have an effect.
2. A `Recover` is compared with its anchor reservation, and with every member.
3. One host that cannot be asked means that the witness is lost. This also holds after a power cut
   that destroys a host, and for a host that should leave the list. There is no signed exception.
   The price: every store then needs a new ID before it can move.
4. Only a show for the current opening counts, and a leaving host remembers its own removal first.
5. A host learns the current opening only from the answer to its own latest question.
