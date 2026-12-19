# Mechanical merging and scheduled release proposals

## Preparation state

This branch prepares workflow and documentation changes. It does not enable a
queue, alter branch protection, create credentials, or arm another merge bot.
Activate only after the current 0.16.0 release publishes and this tier-3 workflow
change has a complete-green independent review. Keep the existing deployment
health, signed-write smoke and automatic rollback safeguards.

The baseline is a seven-day sample of 112 merged PRs: green-to-merge p75 was
10.9 hours, and 106 had no GitHub review recorded. Measure the same cohort after
activation: target p75 below two hours over seven days, with zero author branch
refreshes caused solely by another PR merging. Source preparation is not that
acceptance result.

## Interim auto-merge

The preparation read found auto-merge already enabled, strict freshness off,
and seven required contexts: Format, Clippy (default), Clippy (shacl),
Test (default), Test (shacl), Build, and Release correctness. Preserve these
contexts and record fresh protection JSON before any later settings change.

After a non-author approves an exact proposal, the normal risk gate must admit
its current content before enabling native squash auto-merge for that head.
Use the expected-head option and re-read the auto-merge state. Pending checks
remain pending. Never enable an unreviewed higher-tier proposal, and never let
the ordinary bot auto-merge a workflow change. Changes anywhere under `.github/`
retain tier 3 and a human-reviewed landing through the existing workflow lane.

Native auto-merge is the merge executor, not an alternative review authority.
Retain vetoes and operator holds. A reviewer changing a verdict or a proposal
changing content invalidates the prior admission. An unchanged patch does not
need another broad source audit merely because main advanced; use the supported
content-bound admission and preserve any refusal.

With strict freshness off, do not add a branch-updater that rebases every green
PR after every merge: that recreates the measured CI and review churn. Refresh
only actual conflicts or an explicit current-base refusal. If a branch-updater
is later installed, restrict it to those cases and measure its own events.

## Record native approvals as GitHub status

The native signed receipt is the review of record. The shared GitHub account
cannot formally approve its own PR; preserve that refusal without attempting
another identity. A comment alone is not the required machine-readable gate.

Publish a commit status with context `review/approved` on the current proposal
head only after the normal verifier accepts its native signed receipt. Name the
non-author reviewer and receipt ID in the status description and link the
PR evidence as its target. When the native receipt includes its review time,
include `reviewed_at` as an RFC3339 UTC value ending in `Z`; historical receipts
without that field remain UNKNOWN to the metrics reader. Never substitute the
status creation time for the native review time. Re-read the status, commit and receipt
binding. An unavailable verifier, missing receipt, changed content, non-approval
or recorded veto must leave the status non-successful. A successful status on an
old head does not approve a new head; revalidate the content-bound receipt before
publishing a status on a successor head. Preserve earlier verdict history.

This dependency is one-way: the publisher verifies the native receipt and exact
head/content binding, independently of CI and merge admission. Run it outside the
PR workflow graph, so review preparation never waits for the status it produces.
A later signed CHANGES from the approving reviewer for the same head revokes the
status; an earlier CHANGES cannot revoke a later approval. Serialize approval and
revocation on the publisher host under the same per-head lock. Keep both history
and indeterminate writes, and reconcile by reading before attempting another write.

Classify required contexts explicitly before changing protection. The seven CI
contexts apply to both the PR head and main. `review/approved` applies only to the
PR head: main's squash commit does not inherit its reviewed SHA. Unknown required
contexts refuse admission until classified. The native accepted receipt remains
an independent merge requirement even when a successful status is visible.

After the current release, save the protection JSON and add `review/approved`
to the seven existing required contexts. Keep the native non-author rule and
workflow tier-3/manual exception. Native auto-merge can then wait on both the
actual CI checks and this approval status. Do not enable a formal GitHub approval
requirement that the shared account cannot satisfy. No repository settings are
changed by this preparation branch.

The reviewer router must route a fresh green proposal to one eligible non-author
and observe the native receipt and matching status. Integrate with the existing
router owner rather than adding another dispatcher. A delivery attempt or dormant
cron is not acceptance. The DORA reader must distinguish native signed approvals
published as statuses from formal GitHub review objects; do not relabel historical
comments or failed self-approvals as reviews.

Because a main push deploys Quipu, tiers 0 and 1 also need a non-author receipt
in this rollout. Do not infer a release or ledger-bot exemption from a low tier.
Codex-only reviewer selection belongs to the existing router; historical receipts
do not establish the reviewer's harness at signing, and the status makes no such
claim.

## Daily release proposals

**Status update.** The schedule described in this section was the original
design. `release-pr-daily.yml` (workflow name "Scheduled release proposal")
now runs on cron `0 */6 * * *`, every six hours, and also has a
`workflow_dispatch` trigger: a deliberate, named manual run for when a
scheduled run does not happen, never triggered by a push. Each run first
decides with `scripts/release_pr_refresh.py` whether to rewrite the proposal at
all: an open proposal armed for auto-merge whose required checks pass, are
pending or are skipped is left alone unless it is more than 20 commits behind, older than 24
hours, or its "Release PR freshness" verdict failed. A run that does refresh
waits for exact-SHA CI correctness, requires that `main` still points at the
measured snapshot, and re-reads the proposal before generating. When checks
stay pending beyond the wait budget, no proposal is written and the next
six-hourly run (or a manual dispatch) is the next attempt. The original text
follows unchanged as historical evidence; where it says 07:00 UTC, once per
day, or that no new dispatch path is added, the paragraph above governs.

`release-pr-daily.yml` generates a candidate at 07:00 UTC once per day. The
candidate is based on the scheduled main snapshot, waits for exact-SHA CI
correctness, and refuses a snapshot that main has already superseded. If checks
are pending beyond the existing budget, no proposal is written; the next daily
run is the next automatic attempt. No hourly retry or new dispatch path is added.

The daily job retains release-window coverage, semver policy, the dedicated PR
credential, and the existing changelog correction and verification. Ordinary
pushes do not regenerate its branch. `release.yml` still publishes a reviewed
release merge and builds its artifacts using its original credential, outputs
and exact-SHA guard. The daily proposal job has no registry token and cannot
invoke the publishing command. No release PR, tag or artifact is hand-edited.

This separates candidate cadence from ordinary main traffic; it does not waive
the final release-window review or exact-base admission. The release owner must
review the final candidate and any genuine integration delta. Resolve that
admission in the queue rollout rather than asserting that a stale release window
has been reviewed. Publication remains a separate observed result.

## Organization merge queue

After the repository transfer, re-read owner identity, plan support and queue
availability. The existing CI merge-group trigger must report all required
contexts on the proposed merge result. Save protection settings, stage a queue
with bounded concurrency, and retain the workflow-change exception. Do not
activate it before an observed merge-group run can report the required checks.
In particular, prove how the reviewed PR head binds to the synthetic merge-group
SHA before requiring the admission context there; a status on the original PR
head alone is not that proof.

Exercise one reviewed low-risk PR through queue admission, merged-result CI,
actual merge, and the normal deployment smoke. Then admit the remaining eligible
PRs. Keep one observed main-tip watch and attribute a real failure before
reverting. Do not count cancelled or missing runs as green.

### Observed merge-group behavior

Two trial runs against a temporary queue on a scratch branch, with the same
required contexts as main, established these facts before the queue was
enabled on main:

- The queue builds one squash commit per entry on top of the queue base. Its
  subject ends with the entry's `(#N)` suffix, and its ref is
  `gh-readonly-queue/<base>/pr-<N>-<base-sha>`.
- `ci.yml` runs on `merge_group` and reports all seven required CI contexts on
  the group commit.
- The pendant merge check must handle the `merge_group` event. Without that
  handling it refused the event, failing Test (shacl) and Release correctness
  and ejecting the entry (#1183 added it).
- After all required contexts passed, the queue merged exactly the verified
  group commit: the branch tip equals the group SHA.
- With squash, a group commit has one parent, so the pendant check verifies
  the queue base against the queued content but replays no two-parent merge.
  The pull request path still replays the synthetic merge before enqueue.

`review/approved` is required on main, so each group commit needs it too. It is
published on the group commit only when every queued entry's head carries an
accepted non-author receipt and a successful status. Otherwise a failure is
published and the entry is ejected. Entries whose approval comes from the
ledger-only exemption are refused under the queue until that path is designed.

## Rollback and measurements

Disable only the newly enabled auto-merge admissions if their head/review binding
fails. Restore saved queue/protection settings through the same reviewed path.
Revert this workflow branch to return release-PR generation to pushes. Preserve
published tags and artifacts; runtime rollback uses the existing deployment lane.

Track daily green-to-merge delay, native approval-status coverage, branch-refresh
cause, queue failures and deployment smoke/rollback outcomes. The seven-day
acceptance window begins after activation, not at this branch's preparation.

## References

- [GitHub approving-review restrictions](https://docs.github.com/en/pull-requests/how-tos/review-pull-requests/approving-a-pull-request-with-required-reviews)
- [Release-plz command separation](https://release-plz.dev/docs/github/quickstart)
- [Release PR update behavior](https://release-plz.dev/docs/usage/release-pr)

## Runner capacity for the merge queue

Ordinary pull-request jobs across this repository share four runner slots.
Each job's concurrency group uses one slot for `pull_request`; merge-group,
main-push, release and scheduled jobs use a distinct key for each run, attempt,
job and matrix arm. Existing tests, feature matrices and correctness summaries
remain intact. The CI workflow still cancels superseded runs of the same PR.

Each slot uses `queue: max` and does not cancel running jobs. GitHub retains up
to 100 pending jobs per slot; exceeding that bound cancels additional jobs and
requires fresh qualification. Cancellation is never a passing result. See
[GitHub's concurrency contract](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/control-workflow-concurrency).
The budget limits this repository's ordinary PR load; other repositories and
non-PR workloads can still consume the account's hosted capacity.

Aggregate jobs keep `always()` to report upstream failures, with an explicit
PR-only `!cancelled()` guard so superseded PR runs can stop. Main, release and
merge-group verdicts keep their existing behavior. Artifact-upload cleanup
steps may still use `always()` within a job. See
[GitHub workflow cancellation](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-cancellation).

Run `just ci-pr-budget check` and `just ci-pr-budget test` to audit every
PR-triggered workflow and reject jobs that escape the budget, replace pending
work, or accidentally serialize merge-group matrix arms.

The initial observed queue timeout was 60 minutes; #1188 was ejected without a
merge after its group could not obtain a runner. The owner raised the ruleset's
status-check timeout to 180 minutes. Rollback restores that field to 60; the
queue remains SQUASH/ALLGREEN/max-one and branch protection remains intact.

Accept the scheduling change only after two consecutive queue entries merge
without timeout ejection while ordinary PR CI runs. Record each group's
creation, first job start, required-check completion, merge timestamp and exact
commit. Measure actual latency; an offline budget audit is not that proof.
