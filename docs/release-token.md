# Release PR credential

[Scheduled release proposal](../.github/workflows/release-pr-daily.yml)
requests a run every six hours and accepts manual dispatch. Check Actions
history for actual runs. The workflow reads proposal state and checks main
with `GITHUB_TOKEN`. When refresh is needed and CI is ready, it requires
`RELEASE_PLZ_TOKEN` before checking the measured main SHA and revalidating
the proposal. The checkout persists this credential for the correction's
`git push`. The proposal action and correction step also use it so checks can
run on the final PR head.

[Release](../.github/workflows/release.yml) keeps `GITHUB_TOKEN` for
`release-plz release`. See the [release runbook](RELEASING.md) for the
separate artifact, registry and downstream notification requirements.

## Provision

The original setup targeted `scbrown/quipu`. A token scoped to that owner
cannot reach [the current repository](../Cargo.toml), `intigraph/quipu`.
Confirm the organization's current token policy and approval requirements
before creating a **fine-grained personal access token**.

- Resource owner: `intigraph`.
- Repository access: **Only select repositories**, select **quipu**.
- Repository permissions: **Contents: Read and write**,
  **Pull requests: Read and write**. Metadata read access is automatic.
- No Actions, Workflows, Administration, or account permissions are needed
  for this PR-only credential. It does not change workflow files or bypass
  branch protection.
- Set an expiration and arrange renewal before it expires.

Store it as the repository **Actions secret `RELEASE_PLZ_TOKEN`** at
`intigraph/quipu` → Settings → Secrets and variables → Actions. Enter the value
there, never in a commit, issue, command argument, or log. A repository secret
is used because this job has no environment configured. A missing secret
fails explicitly before the proposal workflow can create or update a PR; there is no
silent fallback to `GITHUB_TOKEN`.

This is the PAT implementation. An App is an alternative, not an additional
credential to provision: it would require Contents and Pull requests write
permissions, installation on this repository, an App ID/private key, and a
workflow step generating an installation token. That alternative is not wired
here. The PAT author is the owning account; Git commit author text alone does
not determine which credential authenticated the push.

See the [release-plz token contract](https://release-plz.dev/docs/github/token)
and [GitHub PAT guidance](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens).

## Why publication keeps its current credential

Changing the credential for the combined release action would also enable
`release: published` workflows. `crates.yml` still has that trigger, alongside
the inline publisher in `release.yml`; enabling both could race two publishers.
The explicit `release` and `release-pr` commands isolate PR authentication
without changing release-event delivery. The `release` step retains its ID and
`releases_created` output consumed by the artifact and publishing jobs.

The split does not fix changelog baseline selection. An earlier ordered split
was measured ineffective for that different problem: release-plz used the
published crate as its baseline, not tag existence. The inline changelog
corrector and both verification paths remain necessary.

The corrector takes the pending version explicitly from `Cargo.toml`. It renders
that version's commits since the previous release tag, then restores the previous
release's historical changelog tail from that tag. This recovers notes accidentally
appended to a released section without changing published wording: the new commits
belong in the pending section. Tags predating a tracked changelog keep the existing
history and remain subject to the duplicate checker. A missing release heading in
either snapshot refuses the correction. Run `just changelog-verify-test` to exercise
the frozen-history and pending-section regression controls.

A GitHub PAT cannot configure crates.io Trusted Publishing. Registry delivery
still requires the crate owner's publisher configuration for the existing
workflow and a successful publish verified at the registry. The GitHub
credential and registry configuration are separate provisioning steps even
when requested together.

## Activation and acceptance

After provisioning or rotating the secret, observe a scheduled or manual
proposal run that actually creates or updates a PR. A protected proposal or
a skipped generation step cannot demonstrate that the credential works.

1. Record the Scheduled release proposal run and PR number. Read the PR's
   current `headRefOid` after changelog correction finishes.
2. Inspect branch protection and applicable rulesets for main. Record current
   required checks, approval and queue policy. Workflow job names alone do
   not establish these requirements.
3. Read workflow runs and check runs for that exact SHA. All required contexts
   must actually report and finish successfully; zero checks is failure.
   Re-read the PR SHA afterwards and repeat if it changed.
4. Confirm runs did not conclude `action_required` and did not require a
   manual or automated approval. Correlate their run IDs with the approval
   automation log if one is configured; an unparked green run proves the workaround, not this fix.
   A reused bot-authored PR is not proof of new PAT-authored PR creation.
5. Verify the release operation still uses `GITHUB_TOKEN` and its existing
   inline delivery jobs. Treat later tag/assets, service deployment, and
   crates.io version movement as separate observations.

Read-only commands (substitute the observed PR and SHA):

```bash
gh pr view PR --repo intigraph/quipu --json author,headRefOid,url
gh api repos/intigraph/quipu/branches/main/protection/required_status_checks
gh api repos/intigraph/quipu/rules/branches/main
gh api --paginate 'repos/intigraph/quipu/actions/runs?head_sha=SHA&per_page=100'
gh api --paginate 'repos/intigraph/quipu/commits/SHA/check-runs?per_page=100'
```

If a policy read is unavailable, record the requirement as unknown and
confirm it with a repository administrator. If activation fails, preserve
run IDs and errors. Check token scope, expiration, approval and secret
availability before retrying. Keep required checks and approval policy intact.
