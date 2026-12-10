# Per-agent Seeds minis on a live board

Status: design for the second mini-Quipu milestone, 2026-12-06. It builds on
[Per-agent Seeds DB on a mini-Quipu](per-agent-seeds-mini.md), which proved
the lifecycle on disposable files. This note decides how a live board uses it.
Nothing here is activated: every behaviour below ships default OFF behind one
switch. Quipu stays generic. The Seeds and orchestrator rules named here are
implemented in those projects, and Quipu learns none of them.

## The problem

Today every read and write an agent makes goes to the shared home server.
Under load, reads queue behind writes and the whole crew slows down together.
A per-agent mini moves an agent's working reads and edits onto a private file
and returns them as one merge. The milestone-1 proof left five questions open
for a live board (what stays at home, fork scope, merge cadence, what home
readers see, rollback). Each has one ruling below.

## 1. What stays at home

**Ruling: every change another reader acts on is written at home immediately.
Only reads and narrative edits move to the mini.** An inventory of the board's
home readers (scheduler, plates, inbox, notifications, reactions, the live
brief, alerting, human-routing surfaces, forge and landing helpers) showed
that a claim-only reservation leaves too much stale. These go to home at once,
through the ordinary compare-and-set, never through a merge:

- claim and assignment, before the fork, so the fork's cut contains it;
- close and reopen;
- dependency and blocker edges, and anything else that changes readiness;
- priority, rank, due date, deferral and hold;
- questions to people and their answers;
- messages and acknowledgements, and receipts of external effects.

The list is a classification rule, not an allowlist: **any field is
actionable unless Seeds declares it narrative.** Every status transition,
lane, label, type, expiry, default and decision field, and any field that
carries authority, a reference, a binding or a retention intent, is actionable.
A text edit that asks a question, gives a command, or records a verdict or risk
is actionable too, and is written at home as an ask or comment there.

Only declared narrative fields are batched in the mini and merged later:
comments and notes that ask nothing, and progress text. Drafts of new child
items stay unpublished drafts until admission. They carry no claim, dispatch or
routing promise, and they keep the existing collision refusal.

**Before any home write, the agent re-reads the fields it acts on at home**
(the item's revision, owner, status, blockers and holds) and the write is a
compare-and-set against that revision. A mini's cut is a working view; it is
never the evidence for an action, however recently it was forked. A mini also
records its cut revision, so a reader can tell how old its view is.

Why: the expensive traffic is an agent's reads and its stream of working
edits. The changes that move other people's work are few and must not wait.
Where a home write is required, the mini applies the same change locally after
home confirms it, so the agent's view stays consistent.

## 2. Fork scope

**Ruling: one mini per job, retired when the job stops. A long-running agent
gets one mini per session, retired at its cycle.** A mini always holds the
whole writable set of the board from one cut (the board's primary graph of
items and comments, and its ephemeral graph), plus read-through reference
members (the board's provenance and archive). A fork without the whole
writable set cannot answer the dependency and ready queries an agent runs, so
it is refused.

### Read-through reference members

**Ruling: a mini copies its writable members only.** A read-only member is
recorded in the mini's catalog as a read-through reference: the mini knows
the member and its home owner, and holds none of its rows.

- Readiness and dependency queries over the primary graph still answer
  locally, from the copied writable set.
- A read that needs a read-through member is routed home and answered there
  as of the mini's cut, so it never mixes in home changes the mini has not
  seen. Without a home it refuses with the typed reason
  `read-through-at-home`, which names the member and the home route. It is
  never answered empty from the mini.
- A local write to a read-through member is refused (X6), by the mini's write
  path and by a SQL backstop on the file.

The merge contract is unchanged: a merge proposes changes to the writable
members only, against the cut revision.

Because every row a mini copies is active at the cut, a partial current
index over the same columns as a full index would hold the same rows. A mini
leaves that duplicate out (`idx_current_gea`, which duplicates `idx_geav`) and
keeps every index a mini query plan needs, including the partial indexes the
ready-query pushdown and the member journal require.

### A mini holds active state; history stays at home

**Ruling: a mini holds the active state of each member at the cut, and
nothing older.** A row is active at the cut when it was asserted at or before
the cut and its valid interval was still open there. That is the same row set
the merge planner already reads as a member's home base. Retracted rows, and
intervals closed at or before the cut, are not copied.

History, as-of and audit reads go home. A mini cannot answer what was true
before its cut, or a valid-time question about any instant, because the closed
intervals that answer them were never copied. Such a read is routed to home
when the caller has a home configured, and is answered there as of the
mini's cut. Without a home it refuses with the typed reason `history-at-home`,
which names the home route (home lineage, epoch and cut). A mini never
answers a history read from its partial copy. Its own positions start at the
cut: the cut and every local edit after it are its own history, and a local
position before the cut refuses the same way.

This follows rule 1: a mini is a working view, never evidence, and history
is evidence. The merge contract is unchanged. A merge proposes changes
against the cut revision, and home applies them with compare-and-set against
that revision.

### Unit size

The size of the unit depends on the measured cost of forking the active state
of the board graph set. The decision rule:

Rows are checked in order and the first match wins:

| measured active-state fork of a production-size board copy | unit |
|---|---|
| no measurement, or the measurement is incomplete | not viable: no rollout |
| fork p95 above 60 s, or the mini above 2x the board's graph-set size | not viable for live use; fix fork cost first |
| fork p95 above 10 s | one per agent, kept fresh from the home event stream between jobs, and re-forked only after a merge |
| otherwise | one per job (the default above) |

Fork time is the wall time to materialize the active state of the whole
writable set from one cut (read-through members are recorded, not copied),
and the mini size is that file's size. The
measurement is the board-copy timing item. The design is written for the last
row; no rollout happens until the measurement reports.

## 3. Merge cadence

**Ruling: merge on close, on stop, and on a 30-minute timer.**

- **Before close**: the close itself is a home write (rule 1), so the mini
  merges its pending narrative first and then closes at home, with the
  merge receipt in the close reason.
- **On stop**: a job's end, or an agent's stop or cycle, always proposes a
  merge of everything unmerged before the mini is retired.
- **On a timer**: a mini with unmerged changes older than 30 minutes proposes
  a non-closing merge. The timer sets how often a merge is attempted; it is not
  a lag guarantee. A held merge, or an owner that is offline, can keep changes
  local for longer, and that age is shown (rule 4) rather than hidden. Any
  freshness objective is admitted separately.

Merges use the existing atomic mode: the whole proposal is admitted, or it is
held with zero home writes.

**A held merge stops new work for that agent, never its current work.** The
item stays in progress at home and is marked merge-held with the conflict
summary; it cannot close while held. The agent resolves it with the existing decision encoding (`quipu
mini merge --decisions`) before it can take another item. A job cannot report
DONE while its merge is held. Nothing is dropped: the held proposal stays in
the mini, and the mini is not retired while it holds unmerged changes.

## 4. What home readers see while work is local

**Ruling: home shows that local work exists and how old it is; it never shows
local content before admission.** Because rule 1 keeps every actionable change
at home, what a home reader can miss is narrative only. It normally arrives
within one timer interval; a held or stranded mini shows its age instead.

The orchestrator publishes, for each active mini, through its ordinary admitted
control surface: owner, item, base home revision, count of pending edits, time
of the oldest pending edit, last admitted merge revision and time, and state
(`clean`, `pending`, `held` or `unknown`). Readers display it separately from
their own fetch time, as "home through X; local changes pending since Y". A
successful home poll never clears a pending or held state; only an admitted
merge does. Missing or stale status is `unknown`, never `clean`.

Status needs readers as well as a producer. Before rollout, each home reader
that acts on board state either reads the mini status (and says which status
revision it used) or states that it has no mini coverage. Native work-item
ingress excludes comments, so its event stream can never prove that no mini has
pending changes.

Notifications and reactions fire on home admission, never on local edits.
Time-windowed panels ("closed in the last 24 hours") use home admission time
and say so.

## 5. Rollback

**Ruling: one switch returns every agent to live, home-only use, and no
unmerged proposal is lost.** The orchestrator's Seeds mode is `live` (the
default) or `mini`. Setting it back to `live`:

1. stops new forks immediately;
2. lets each active mini merge at its owner's next stop, as usual;
3. hands any mini that cannot merge (its owner is gone, or its merge is held)
   to the stranded-mini recovery, which merges it or holds it and reports it,
   never deletes it;
4. reports the list of minis still holding unmerged changes until it is empty.

Home stays authoritative throughout, so rollback needs no data migration.

## Rollout order

1. Measure fork and merge cost on a production-size board copy (rule 2).
2. Seeds: the home-write split and merge-back before close (rules 1 and 3).
3. Orchestrator: fork on spawn, merge on stop, retire, all default OFF.
4. Orchestrator mini status publication (rule 4) and recovery of stranded
   minis (rule 5).
5. Pilot one ephemeral job lane on one host, with a rehearsed rollback.
6. Remote agents fork from home and merge back through signed changeset
   admission.

Each step is independently reversible and keeps the board authoritative at home.
