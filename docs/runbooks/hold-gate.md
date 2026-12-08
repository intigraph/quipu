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

Limit: if `hold` is added after a merge-group run has already passed, that group
still merges. Remove the PR from the queue as well, or disarm auto-merge with
`gh pr merge <N> --disable-auto` before it enters the queue.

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
   and the PR does not merge.
2. Remove `hold`. `hold-gate` turns green, and the PR can merge.
3. Close the test PR without merging.

## Other repositories

The workflow does not depend on anything else in this repository, and it can be
copied unchanged into any repository that uses auto-merge or a merge queue.
There is one exception. In this repository the job's `concurrency` block uses
the per-PR runner slots that `scripts/check-pr-runner-budget.py` requires. In a
repository without that budget, delete the job-level `concurrency` block. Then
apply the ruleset above to that repository.
