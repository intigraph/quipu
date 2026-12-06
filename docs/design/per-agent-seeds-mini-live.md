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

These are batched in the mini and merged later: comments and notes that ask
nothing, progress text, and drafts of new child items (which become real at
admission, keeping the existing collision refusal).

Why: the expensive traffic is an agent's reads and its stream of working
edits. The changes that move other people's work are few and must not wait.
Where a home write is required, the mini applies the same change locally after
home confirms it, so the agent's view stays consistent.

## 2. Fork scope

**Ruling: one mini per job, retired when the job stops. A long-running agent
gets one mini per session, retired at its cycle.** A mini always holds the
whole board graph set from one cut (the board's items, comments, provenance
and its ephemeral graph), plus read-only reference graphs. A partial fork
cannot answer the dependency and ready queries an agent runs, so it is
refused.

The size of the unit depends on measured cost. The decision rule:

| measured on a production-size board copy | unit |
|---|---|
| fork p95 at most 10 s and the mini at most 2x the board's graph-set size | one per job (the default above) |
| fork p95 above 10 s | one per agent, kept fresh from the home event stream between jobs, and re-forked only after a merge |
| fork p95 above 60 s | not viable for live use; fix fork cost first |

The measurement is the board-copy timing item. Until it reports, the design
assumes the first row, and no rollout happens before it reports.

## 3. Merge cadence

**Ruling: merge on close, on stop, and on a 30-minute timer.**

- **Before close**: the close itself is a home write (rule 1), so the mini
  merges its pending narrative first and then closes at home, with the
  merge receipt in the close reason.
- **On stop**: a job's end, or an agent's stop or cycle, always proposes a
  merge of everything unmerged before the mini is retired.
- **On a timer**: a mini with unmerged changes older than 30 minutes proposes
  a non-closing merge, so home never lags local work by more than about 30
  minutes.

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
at home, what a home reader can miss is narrative only, bounded by the
30-minute timer.

The orchestrator publishes, for each active mini, through its ordinary admitted
control surface: owner, item, base home revision, count of pending edits, time
of the oldest pending edit, last admitted merge revision and time, and state
(`clean`, `pending`, `held` or `unknown`). Readers display it separately from
their own fetch time, as "home through X; local changes pending since Y". A
successful home poll never clears a pending or held state; only an admitted
merge does.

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
