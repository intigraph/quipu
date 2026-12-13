# Hold gate

The `hold` label means a pull request must not land. A label gates nothing by
itself. Auto-merge that was armed before the label went on still fires, and the
merge queue never reads labels. `.github/workflows/hold-gate.yml` makes the
label enforceable. Its `hold-gate` check fails while the PR carries `hold` and
passes otherwise.

## What the check does

- **Pull request events** (`opened`, `synchronize`, `reopened`, `labeled`,
  `unlabeled`) re-run the check, so adding or removing `hold` turns it red or
  green within one run.
- **Merge queue** (`merge_group`) runs resolve the PR number from the queue
  branch `gh-readonly-queue/<base>/pr-<N>-<sha>`. They then read the merge
  queue of the base branch through the GraphQL API, find the entry whose head
  commit is the group head (it must be PR N), and check that entry and every
  entry ahead of it, because a batched group carries the entries ahead of N.
  Commit subjects are never used to find members: a merge commit or a custom
  squash subject need not name its PR. If any member is held, the group fails.
  It also fails if the queue cannot be read, answers with more than 100
  entries or an incomplete page, or has no single entry for the group head.
- Labels are read live through the REST API at run time and never taken from
  the event payload. A re-run therefore reports the label state at the time it
  runs.
- Permissions are `contents: read` and `pull-requests: read`. The job has no
  checkout and uses no secrets. Any failure to resolve or read a PR fails the
  check, so an error never lets a PR through.

The check alone cannot stop a merge group whose run already passed before
`hold` went on. The dequeue workflow below closes that gap, and also removes a
PR that enters the queue while it already carries `hold`.

## Dequeue and disarm when `hold` is added

`.github/workflows/hold-dequeue.yml` runs on two `pull_request` events:

- `labeled`, and its job runs only when the added label is `hold`.
- `enqueued`, when the PR enters the merge queue. A PR queued while it already
  carries `hold` fires no `labeled` event, so this is what removes it within
  seconds instead of waiting for `hold-gate` to fail its merge group.

Either way it re-reads the PR's live labels, never the event payload, and does
nothing if the PR does not carry `hold`. Otherwise it reads the PR's state
through GraphQL and acts:

| PR state                    | Action                                                   |
| --------------------------- | -------------------------------------------------------- |
| In the merge queue          | `dequeuePullRequest`, then a comment on the PR           |
| Auto-merge armed            | `disablePullRequestAutoMerge`, then a comment on the PR  |
| Both                        | Both mutations, one comment                              |
| Neither                     | Nothing; the `hold-gate` check holds the PR              |

A refused mutation fails the job with an `::error::` that names the mutation
and the token. The other mutation is still attempted, and the comment says
which steps did not happen and that a maintainer must finish them by hand. A
state that cannot be read or comes back incomplete fails the job before any
mutation. A failed comment also fails the job. The comment says whether the
label was added or the PR was queued while it carried the label. If an
`enqueued` run finds the PR no longer queued, it logs a warning and leaves the
PR to `hold-gate`.

Release a held PR by removing `hold`, then re-queueing it or re-arming
auto-merge. The workflow does not undo itself.

### Token

The job declares `contents: write` and `pull-requests: write` and uses
`GITHUB_TOKEN` by default. The first log line names the token it used,
`GITHUB_TOKEN` or the `HOLD_DEQUEUE_TOKEN` secret.

- `disablePullRequestAutoMerge` works with `GITHUB_TOKEN` and
  `pull-requests: write`.
- `dequeuePullRequest` needs a token that may merge the PR. If the job logs
  `dequeuePullRequest was refused ... with GITHUB_TOKEN`, add a repository
  secret `HOLD_DEQUEUE_TOKEN`. Use a GitHub App installation token or a
  fine-grained token with **Contents: read and write** and **Pull requests:
  read and write** on this repository, issued to an identity that may merge.
  The job prefers that secret when it is set.

Until a refused dequeue is fixed, remove the PR from the queue by hand in the
PR's merge box, or with `gh pr merge <N> --disable-auto` while it is still only
armed.

The trigger is `pull_request` with `types: [labeled, enqueued]`. Same-repository PRs
receive the declared write permissions. Fork PRs log a clear skip before any
API call because their token is read-only; a maintainer must dequeue and
disarm those PRs manually. This avoids the public-repository Actions policy
restriction on `pull_request_target` without changing repository policy. The
job never checks out or runs PR code.

## The check only blocks when it is required

A failing check that is not required changes nothing. An administrator has to
add `hold-gate` as a required status check. Do this only after the workflow is
on the default branch. Otherwise every PR waits for a check that never reports.

The ruleset below adds that requirement without editing the repository's
existing rulesets or branch protection. It requires the check from the GitHub
Actions app (`integration_id` 15368), so a status posted under the same name by
some other source does not satisfy it. A ruleset's required checks also apply to
the merge queue.

```json
{
  "name": "hold-gate required",
  "target": "branch",
  "enforcement": "active",
  "conditions": {
    "ref_name": { "include": ["~DEFAULT_BRANCH"], "exclude": [] }
  },
  "rules": [
    {
      "type": "required_status_checks",
      "parameters": {
        "strict_required_status_checks_policy": false,
        "required_status_checks": [
          { "context": "hold-gate", "integration_id": 15368 }
        ]
      }
    }
  ]
}
```

Save it as `hold-gate-ruleset.json`, then apply it, per repository:

```bash
repo=intigraph/quipu
# Read-only: does a merge queue rule already exist on the default branch?
gh api "repos/$repo/rules/branches/main" --jq '[.[].type] | index("merge_queue") != null'
# Read-only: is a hold-gate ruleset already present?
gh api "repos/$repo/rulesets" --jq '.[] | select(.name == "hold-gate required") | .id'
# Apply (admin):
gh api -X POST "repos/$repo/rulesets" --input hold-gate-ruleset.json
```

Roll back by deleting that ruleset:
`gh api -X DELETE "repos/$repo/rulesets/<id>"`.

## Verifying on a test PR

1. Open a throwaway PR, arm auto-merge, and add `hold`. `hold-gate` turns red,
   and the PR does not merge. `hold-dequeue` disarms auto-merge and comments.
2. Remove `hold` and re-arm auto-merge. `hold-gate` turns green, and the PR
   can merge.
3. Add `hold` again, then queue the PR (`gh pr merge <N> --auto` with the
   queue enabled). `hold-dequeue` runs for the `enqueued` event, removes the PR
   from the queue and comments. The PR timeline shows a removed-from-queue
   event by `github-actions`.
4. Close the test PR without merging.

Rollback: revert `hold-dequeue.yml`. `hold-gate` stays the backstop.

## Other repositories

The workflow does not depend on anything else in this repository, and it can be
copied unchanged into any repository that uses auto-merge or a merge queue.
There is one exception. In this repository the job's `concurrency` block uses
the per-PR runner slots that `scripts/check-pr-runner-budget.py` requires. In a
repository without that budget, delete the job-level `concurrency` block. Then
apply the ruleset above to that repository. `hold-dequeue.yml` has no
repository-specific parts and can be copied unchanged next to it.
