# As-of scoped share: the replica bootstrap

Status: implemented as `POST /share/asof` (`src/asof_share.rs`,
`src/asof_share/`, `src/server/asof.rs`). This document fills in the bootstrap
half of `local-sync-mode.md` §5. The design text below is kept as written; the
[current implementation notes](#current-implementation-notes) record where the
shipped route differs from it. Per-graph read authorization (that design's P1,
second half) is a separate design. Nothing here grants a second principal any
read.

The "Problem" section is the original motivation. Its premise that replaying
the feed from zero is the only complete bootstrap path is historical: the
as-of cut described here is that path now.

## Problem

A follower must start from a state equal to its source at some transaction
`T`, then tail `/changes` from `T`. Today it cannot do either well:

- **Replaying the feed from zero** is the only complete path. It is expensive:
  a single-record `/changes?since=0` page takes seconds on a large store. It
  also cannot reproduce a frozen graph, because a deep freeze removes that
  graph's rows from the feed.
- **`POST /acquire`** (`quipu-acquisition/v1`) cuts a consistent, pinned,
  hashed read, but cannot serve as the bootstrap:
  - Its canonical N-Triples cannot carry a fact's valid interval, so the
    bootstrapped replica cannot equal a source that the feed describes with
    valid time.
  - It has no `log_epoch`, so a follower cannot tie the cut to the history it
    will tail.
  - It has an 8 MiB cap with no chunking.
  - It refuses frozen graphs.

## Design

### The cut reuses acquisition; the payload is change records

The as-of share is produced exactly as an acquisition is:

- one SQLite read transaction;
- the store identity, head and epoch read inside it;
- every selected graph read at one validated transaction `T`;
- complete, or an error with no partial receipt.

What changes is the payload. Each live fact at `T` is emitted as an `assert`
record in **the same JSON record form as `/changes`**:

- `entity`, `attribute`, `graph` (`"ROOT"` for the default graph, which is cut
  only when named);
- the typed `value`, with bytes as base64;
- `valid_from` and `valid_to`;
- the asserting transaction's `tx`, `timestamp`, `actor` and `source`.

A follower converts bootstrap records and tail records with **one**
record-to-datum conversion, the shared applier's. A fact is live at `T` when:

- it was asserted at or before `T`;
- it was not retracted at or before `T`;
- its valid interval is whatever the source stores for it at `T`.

The replica proves equality with the same canonical live-fact digest the
feed-replay conformance tests use. A text form that cannot carry valid time
or bytes is refused, not offered as a degraded bootstrap.

### Manifest

```json
{
  "schema": "quipu-asof-share/v1",
  "source": {"store_id": "...", "log_epoch": "..."},
  "watermark_tx": 742611,
  "source_head_tx": 742630,
  "scope": ["<graph IRI>", "..."],
  "context_graphs": ["<graph IRI>", "..."],
  "scope_digest": "sha256:...",
  "policy_digest": "sha256:...",
  "shapes_hash": "sha256:...",
  "completeness": {
    "valid_time": true,
    "bytes": "lossless",
    "graphs": {
      "<graph IRI>": {"records": 123, "digest": "sha256:...", "frozen": null},
      "<frozen graph IRI>": {"records": 45, "digest": "sha256:...",
                             "frozen": {"pack_content_hash": "...", "frozen_at": 700001}}
    }
  },
  "producer": {"version": "...", "git_sha": "...", "git_dirty": false},
  "declarations_scrubbed": ["host", "session"]
}
```

- `watermark_tx` is the last source transaction included. The follower tails
  from it.
- `scope_digest` is SHA-256 over the compact JSON
  `{"context_graphs": [...], "scope": [...]}`, each list sorted. The lists are
  tagged, so moving an IRI from one to the other always changes the digest.
- `policy_digest` is SHA-256 of the fixed policy identity
  `quipu-asof-policy/write-class-principal/v1` (`POLICY` in
  `src/asof_share/manifest.rs`). It names the rule the route enforces. It does
  not hash the caller's own grants: two callers with different scoped
  replication grants receive the same `policy_digest`.
- `destination` and `declarations_scrubbed` are omitted for the default
  outward destination with nothing scrubbed. An outward cut removes the
  `host` and `session` keys from every carried write declaration and lists
  them in `declarations_scrubbed`, so a receiver can tell a scrubbed
  declaration from an undeclared one. The example shows that outward default.
  `internal`, or an audience binding for an exact receiver, must be requested
  by name; either one is stamped in `destination` and skips the scrub.
- Each graph's `digest` is the shared applier's `share_graph_digest`: SHA-256
  over its records as compact UTF-8 JSON with keys sorted at every level,
  the lines sorted and joined by `\n`. A `sha256:` prefix is allowed. The
  producer cannot sort millions of lines in memory, so it sorts runs of at
  most 32 MiB, spills them beside the spool and merges them into the hash;
  the bytes hashed are the same.

The manifest's own hash is computed the same way as the acquisition receipt
hash.

### Size: the feed's chunk frames, not a second scheme

A cut that fits one frame is one `quipu.asof` frame, `{manifest, records}`. A
larger cut uses the change stream's oversized-transaction frames:

- `quipu.asof.begin` with the manifest, `source_tx = watermark_tx`, the part
  count, totals, the digest and the source;
- numbered `quipu.asof.part` frames with a running `digest_before`;
- a `quipu.asof.commit` barrier repeating the digest and the source.

These are the same transport-neutral `FeedFrame`s, so the hub and any
transport carry them unchanged. A follower stages every part and applies
nothing until the barrier digest matches. A disconnect mid-cut discards the
stage and restarts the cut; it never resumes half-way.

### Budget

A whole-board cut is one SQLite read transaction over the production store
(about 9.3M current facts). While it is open it pins the WAL: checkpoints
cannot complete past it, and the WAL grows with every write that lands during
the cut. The cut is therefore bounded in four ways.

**(b) The transaction is open only while reading, never while sending.**

- Under the read transaction, the producer streams records into an on-disk
  **spool**: one file of canonical JSON lines per cut, in the scratch
  directory.
- It feeds each record to the whole-cut part digest and to its graph's
  digest runs as it writes. Spilling a sorted run holds at most one run's
  memory (32 MiB, shared by all graphs), and the ceilings are checked after
  every spill.
- It closes the transaction as soon as the scan ends and passes its final
  ceiling check. Merging the digest runs and writing the last part happen
  after that and hold no snapshot, so no non-SQLite work can pin the WAL
  past the read.
- Frames are then sent from the spool with no transaction open.
- So a slow or stalled follower holds a file on disk, never the source's
  snapshot. The WAL is pinned only for the read phase, which is bounded by the
  source's own disk and CPU, not by any network.
- The spool is named by the manifest hash and deleted when its stream ends.
  Serving a re-request of the same cut from its spool is a later
  optimization; until then a re-request takes a new cut. Spools a crashed
  send left behind are swept after one hour.
- **Disk allowance.** Before the transaction opens, the cut fixes its
  allowance: the quota (default 8 GiB) minus every byte already under the
  spool directory (spools being sent, digest runs, a partial spool), and
  never more than the free disk above a floor (default 1 GiB). One read
  phase runs at a time, so no other cut draws on it. With no allowance the
  cut is refused and never pins the WAL. Each part and each sorted run is
  charged against the allowance before it is written; passing it aborts as
  `spool_quota`. A write that still fails for lack of disk (ENOSPC) aborts as
  `disk_full`. Either way the partial spool and runs are deleted.

**(a) Targets at production size**, to be measured on a scratch copy of a
production-sized store in the source PR, never against production:

- Read phase: at most **120 s** wall time for a whole-board cut.
- Peak RSS growth: at most **256 MiB** over the idle process, independent of
  board size. Records are streamed to the spool, never collected in memory.
- Spool size: reported, expected to be a few GiB at production size. The PR
  states the measured figure and the per-fact cost.

The PR records the build profile (release), the store size, the fact count,
and all three numbers. A target that is missed is a design defect to fix or a
ceiling to re-rule; the budget is never loosened silently.

**(c) The WAL ceiling: refuse or abort, never partial.** During the read
phase the producer checks its elapsed time and the WAL file's growth since the
cut began:

- inside SQLite, as the connection's progress handler, every 1,000 VM steps
  (the WAL file at most once a second), so even one slow statement is
  interrupted mid-step;
- every 10,000 records;
- after every spilled digest run;
- once more when the scan ends, just before the transaction closes and before
  any manifest exists, so a short or empty cut cannot finish past a ceiling.

Either ceiling aborts the cut:

- wall time over `asof_read_timeout_secs` (default 300);
- WAL growth over `asof_wal_growth_max_mib` (default 1024).

An abort:

- rolls back the read transaction, so checkpoints resume;
- deletes the partial spool;
- answers `503` with `{"error":"cut_aborted","reason":"wal_ceiling|time_ceiling|spool_quota|disk_full","retry_after_secs":...}`.

No manifest and no frame of an aborted cut is ever sent. A follower treats it
as "no bootstrap yet" and retries later; it never applies part of a cut.

**(d) Admission.**

- At most **one** read phase runs per source at a time. A second request
  while one is reading gets `503` with `Retry-After`. It is not queued behind
  the open transaction, because queued cuts would extend the pinned window
  back-to-back.
- Sending from finished spools is limited by the existing stream slots, not
  by this lock.
- The route is write-class, so only authenticated writers can start a cut at
  all.

### Frozen graphs (the bootstrap must equal the source)

A frozen graph's rows live in its mounted pack. Freezing respaces term ids
but not transaction ids: `facts.tx`, `facts.retracted_tx` and
`transactions.id` are not remapped. So the pack can be read as of `T` exactly
like main:

- The cut reads the frozen graph's live facts at `T` from the pack.
- It emits them as ordinary records.
- It names the pack's `content_hash` and freeze transaction in `completeness`.

A follower rebuilt from the share therefore equals the source, including
frozen graphs. Its feed tail then correctly carries nothing more for them.

If a selected frozen graph's pack is not mounted, or fails its hash
verification, the cut is refused. It is never emitted without that graph.

### Handoff to the tail, and epoch changes

The follower records `(store_id, log_epoch, watermark_tx)` and tails
`/changes?since=watermark_tx`. Every page and every chunk frame names its
source. On any page whose `log_epoch` differs from the recorded one, the
follower:

1. stops;
2. refuses to splice;
3. discards its state;
4. bootstraps again from a fresh as-of share.

A freeze or thaw mints a new epoch; a freeze or thaw that moves no rows does
not.

### Route

`POST /share/asof` with `{graphs, context_graphs?, tx?, expected_store_id}`.

- `tx` absent means "now": the cut is taken at the head read inside the
  transaction.
- The same validation as `/acquire` applies: 1–64 registered committed graphs
  (frozen allowed), no dataset expansion, no implicit ROOT, unknown fields
  refused.

**Authorization.** Until per-graph read authorization lands, the route
requires an authenticated **write-class** principal: it is listed with the
write endpoints for bearer authorization and read-only mode. That is
fail-closed. No unauthenticated or read-only caller can pull a cut, so no
second principal is served before the read model's ruling exists. Making the
route read-class is a change for the read-authorization work, not for this
one.

The new route also needs the same classification every route gets:

- an entry in `http_auth`'s endpoint lists (write-class here), which the
  route-completeness test checks;
- a `share_completeness` classification for anything it persists (the spool
  is scratch, not store state);
- a `rest-api.md` reference entry.

## Verification plan

- **Equality:**
  1. Bootstrap at `T` under concurrent writes, then tail from `T`.
  2. Compare: the follower's live digest equals the source's live digest at
     the tail's end, and also at `T` itself.
  3. Control: a replica built by full feed replay from zero equals it too.
- **No gap or overlap:** a write committed during the cut appears exactly
  once, in the tail, never in the cut.
- **Valid time and bytes:** fixtures with bounded and open intervals and a
  byte value replay exactly. Sabotage: dropping `valid_to`, or emitting
  `bytes_len`, turns them red.
- **Frozen graph (s24.1.1):**
  1. Freeze a graph and take a cut.
  2. The follower's digest equals the source's, including the frozen graph.
  3. Control: the same flow without the frozen-pack read fails equality.
  4. An unmounted pack refuses the cut.
- **Epoch conformance (s24.1.1):**
  1. The follower is at `watermark_tx`; the source freezes another graph,
     which bumps the epoch.
  2. The follower's next page names the new epoch.
  3. It refuses to splice, re-bootstraps, and equals the source again.
  4. Control: with no epoch check, splicing would leave the follower unequal.
  5. A no-op freeze does not bump, and the follower keeps tailing.
- **Budget, on a scratch copy of a production-sized store:**
  - Measure and report the wall time and peak RSS of the read phase against
    the targets.
  - Abort controls:
    1. a write load during the cut that pushes the WAL past a lowered ceiling
       aborts the cut, sends no manifest, and lets checkpoints resume;
    2. a lowered time ceiling aborts the same way;
    3. a slow follower reading from the spool does not hold a read transaction
       open (checked via the WAL checkpointing during the send).
  - A second concurrent cut is refused with `Retry-After`.
  - One slow statement is interrupted by the time ceiling mid-step; an empty
    cut past its ceiling is aborted by the final check; neither leaves a
    spool or sends a frame.
  - After the scan, a TRUNCATE checkpoint from another connection completes
    (the snapshot is released before digest runs are merged). While the
    scan runs, the same checkpoint is blocked (the control).
  - No disk allowance refuses the cut before it reads. Bytes in nested run
    directories count against the quota.
- **Scope digest:** moving an IRI between scope and context changes the
  digest; reordering a list does not.
- **Chunking:** a cut over the frame budget arrives as begin, parts and
  commit. A dropped part refuses the commit and records nothing. A
  disconnect restarts the cut.
- **Authorization:** the route refuses no bearer, refuses read-only mode, and
  refuses an unknown or dataset IRI. Control: an authenticated write-class
  principal succeeds.

## Rollback

- Remove the route. Nothing else changes, and no stored state is added.
- Followers fall back to full feed replay, which still cannot reproduce frozen
  graphs.

## Current implementation notes

Checked against current `main`. These notes take precedence over the design
text above where they differ.

**Request.** `{graphs, context_graphs?, tx?, expected_store_id,
destination?}`. Unknown fields are refused. `tx`, when present, must be a
positive JSON integer.

**Manifest signature.** When the source has a signing identity, the response
carries `manifest_signature` (on the single `quipu.asof` frame and on the
begin frame of a chunked cut). It signs the domain-separated canonical manifest
bytes (`quipu-asof-manifest/v1`). The server takes the identity from the
writer, so a cut served through a pooled reader is still signed. Without an
identity the field is `null`. A follower that pins a public key outside the
frame verifies it with `verify_manifest`. The signature does not establish
trust in the key.

**Admission order.** The route takes, in order:

1. scoped replication access, when the caller authenticated with a dedicated
   scoped replication credential. A caller whose grant does not cover every
   scope and context graph gets `403`.
2. a stream slot. When none is free, it answers `503`
   `stream_capacity_exhausted`.
3. the process-wide read-phase lock. When another cut is reading, it answers
   `503` `cut_in_progress`.

The route stays write-class in `http_auth` for ordinary bearer callers.

**Ceilings and quota.** The server builds the cut with `Limits::default()`:
300 s read time, 1 GiB WAL growth, an 8 GiB spool quota, a 1 GiB free-disk
floor and a 32 MiB shared digest-run threshold. The setting names
`asof_read_timeout_secs` and `asof_wal_growth_max_mib` above are design names.
They are not read from configuration on this route. The 32 MiB threshold
triggers a spill of the largest pending run. It is not a strict per-run byte
cap.

The quota statement "each part and each sorted run is charged against the
allowance before it is written" holds for spool parts only. A spilled digest
run is charged after it has been written and flushed. A residual run spilled
while digests are merged after the read phase is not charged at all. Peak spool
disk can therefore exceed the allowance by up to one run, plus the residual
runs. Treat the quota as a post-write check for runs until both paths are
pre-charged and peak usage is measured under a forced spill with an
insufficient allowance. Spools left by a crashed send are swept after one hour
when the next cut starts.

**Production targets.** The 120 s and 256 MiB targets in (a) remain targets.
No production-sized measurement is recorded in this document.

**Frozen graphs.** The as-of cut reads a selected frozen graph from its
mounted pack and records `pack_content_hash` and `frozen_at`. The live
replication stream (`/replicate/stream`) shares the scope rules but still
refuses a frozen graph. A frozen graph can therefore be bootstrapped by a cut
but not tailed by that stream.

**Epoch changes and rollback.** The source names its epoch on every page and
frame. Stopping, discarding state and bootstrapping again on an epoch change
is the follower's job. The route does not discard or re-bootstrap a follower
automatically. Removing the route stops new cuts but does not revert followers
that have already adopted a cut.
