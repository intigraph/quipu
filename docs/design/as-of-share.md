# As-of scoped share: the replica bootstrap

Status: implemented as source. `POST /share/asof` (`src/server/asof.rs`)
serves the cut built by `src/asof_share.rs`, and the shared applier
(`src/applier_bootstrap.rs`) consumes it. This document fills in the bootstrap
half of `local-sync-mode.md` §5. The text below is the reviewed design. Where
the implementation differs or has moved on, §Implementation notes says so;
that section governs. The book's
[`POST /share/asof` reference](../book/src/reference/rest-api.md#post-shareasof)
is the user-facing contract. Nothing here grants a second principal any read.

## Problem

This section records the problem as it stood before the route existed. It is
kept as the design's premise, not as a description of current main.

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
                             "frozen": {"pack_content_hash": "...", "frozen_at": "2026-..."}}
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
- `policy_digest` identifies the fixed policy version. Callers with different
  graph grants receive the same digest (see [implementation notes](#implementation-notes)).
- Each graph's `digest` is the shared applier's `share_graph_digest`: SHA-256
  over its records as compact UTF-8 JSON with keys sorted at every level,
  the lines sorted and joined by `\n`. A `sha256:` prefix is allowed. The
  producer spills the largest pending run when the combined runs reach
  32 MiB. It merges the sorted runs into the hash. The threshold applies
  across graphs and a single record can take a run past it.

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

## Implementation notes

These notes compare the design above with current main. Where they disagree,
these notes govern.

- **The replay-only premise.** Full feed replay is no longer the only
  complete bootstrap. A follower bootstraps from this cut, including frozen
  graphs, and then tails `/changes`. Full replay remains the fallback named in
  §Rollback.
- **Frozen graphs.** The cut reads a frozen graph from its verified pack, as
  designed. The manifest's `frozen` object is
  `{"pack_content_hash", "frozen_at"}`, where `frozen_at` is the freeze
  timestamp from the source's pack registry. It does not carry a
  `frozen_at_tx` transaction number. Unfrozen graphs carry `"frozen": null`.
  The scoped replication stream (`POST /replicate/stream`) still refuses
  frozen graphs. A follower whose scope includes one can bootstrap from the
  cut, but its stream request for that scope is refused.
- **Policy digest.** `policy_digest` is SHA-256 over the fixed identifier
  `quipu-asof-policy/write-class-principal/v1`
  (`src/asof_share/manifest.rs`). It does not change with the admission path
  described below, so it identifies the manifest's policy version and does
  not identify the caller or its grants.
- **Request and admission.** The request accepts `graphs`, `expected_store_id`
  and optional `context_graphs`, `tx` and `destination`. Unknown fields are
  refused. An explicit `tx` must be a positive JSON integer. The route checks
  graph access before reserving a stream slot, then takes the process-wide
  read-phase lock.
- **Authorization.** The route is still refused in read-only mode. Besides an
  authenticated writer, the source now accepts the replication-only identities
  and the graph-scoped replication grants described in the book's
  [authentication reference](../book/src/reference/rest-api.md#replication-only-identities).
  A scoped caller without a current `replicate` grant for every scope and
  context graph receives `403` before any cut is taken. The grant is
  rechecked before each frame is sent.
- **Destination and declaration scrub.** The request accepts an optional
  `destination`, `"outward"` by default. Only `"internal"` keeps the
  `host` and `session` keys of carried write declarations. Any other
  destination removes them before records are serialized, and the manifest
  lists them in `declarations_scrubbed`. An audience binding for an exact
  receiver also undergoes this scrub. The manifest records both internal
  and audience-bound destinations. It omits the default outward destination
  and omits `declarations_scrubbed` when empty.
- **Optional signature.** When the source has a stream signing identity, it
  signs the manifest (`sign_manifest`, domain `quipu-asof-manifest/v1`) and
  sends the hex signature as `manifest_signature` in the `quipu.asof` or
  `quipu.asof.begin` frame. The route uses the writer's
  signing identity even for pooled reads. Without an identity the field is
  `null`. A follower
  configured with an admitted, signed bootstrap descriptor refuses a manifest
  that is unsigned, signed by another key, or differs from the descriptor's
  lineage, epoch, scope digest, policy digest or manifest hash. A follower
  without such a descriptor does not check the signature.
- **Read-phase limits.** The ceilings in §Budget are the defaults of
  `asof_share::Limits`: 300 s of read time, 1 GiB of WAL growth, an 8 GiB
  spool quota, a 1 GiB free-disk floor and a 32 MiB spill threshold. The server
  always uses these defaults. The configuration keys
  `asof_read_timeout_secs` and `asof_wal_growth_max_mib` named in §Budget were
  never added, and no configuration key changes these values. A library caller
  of `asof_share::cut` can pass its own `Limits`; the tests do this to lower
  the ceilings. Only the spool directory is configurable, through
  `QUIPU_ASOF_SPOOL_DIR` (default `<tmp>/quipu-asof-spool`).
- **Graph-set owners.** With `owner_cut`, the route cuts one routed owner
  (`src/asof_share/owner.rs`, `src/server/asof_owner.rs`). The cut opens its
  own read-only connection and begins its snapshot while the owner's commits
  are fenced, so it is one publication cut and holds no pooled reader. The
  composed-read permit accounts for that connection. The manifest schema is
  unchanged: `source` and `watermark_tx` are the owner's identity and
  published local transaction, and `source_head_tx` equals `watermark_tx` so
  that it does not disclose an unpublished head.
  The time and WAL baselines are taken just before that snapshot is pinned and
  travel with it, so both ceilings and the reported read phase count the whole
  pinned interval, including the part before the scan is set up. The disk
  allowance is fixed before the snapshot opens.
  `examples/owner_copy_budget.rs` measures it on synthetic data under the
  default limits. Release build, a 2,000,000-fact board beside a
  500,000-fact sibling graph, 200 facts in each transaction, a 2.1 GiB owner
  file on a memory filesystem, one writer committing during the read:

  | Measure | Result | Limit |
  |---|---|---|
  | Read phase | 5.9 s | 300 s |
  | Read phase and digest merge | 6.7 s | none |
  | Peak RSS | 134 MiB, 95 MiB over the start | 256 MiB growth (target) |
  | Spool | 694 MiB, 696 parts | 8 GiB |
  | Commits fenced while the snapshot opened | 1.3 ms | none |

  On disk, 200,000 facts read in 0.5 s, which is in line with that. A cold
  2.1 GiB file on a slow disk was not measured. Neither was the transfer or
  the apply at the reader.
- **Spool accounting.** The cut charges each spool part and sorted run before
  writing it, including residual runs spilled during the final merge
  (`src/asof_share/support.rs`). A new cut sweeps expired spools after one
  hour. The 120 s and 256 MiB production targets remain unmeasured here.
- **Epoch changes.** The follower must stop, discard its state and bootstrap
  again when the source epoch changes. Removing the route stops new cuts
  but leaves previously adopted cuts in place.
- **Refusals.** In addition to the `cut_aborted` and `cut_in_progress`
  responses designed above, `503` with `Retry-After: 60` also answers
  `stream_capacity_exhausted` when every stream slot is taken. Scope and
  identity refusals are `400`. The scope is 1 to 64 graphs, context graphs
  included, with no graph in both lists. The source-local graph-metadata graph
  and graphs contributed by an attached pack are refused.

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
