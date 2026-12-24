# Releasing

Only release PRs edit `CHANGELOG.md`; ordinary PRs supply conventional titles.
The existing git-cliff generator assembles entries without per-PR hand edits.
Exact subject corrections in `cliff.toml` preserve immutable bare history.
Git's default `Revert "<subject>"` form is accepted when the wrapped subject is
conventional, including nested reverts. The generator classifies these as
`revert` entries in the **Reverted** section. Reverts of nonconventional subjects
still require an exact correction and release-note coverage.
Versioned records under `releases/` generate `releases/BREAKING-CHANGES.md`;
the git-cliff header preserves its link, verified by `just breaking render --check`.

## The normal release path

Run the examples from an `intigraph/quipu` checkout. The linked workflows
describe when jobs are eligible. Check Actions runs, repository variables,
branch protection and rulesets separately for the current hosted configuration.

[Scheduled release proposal](../.github/workflows/release-pr-daily.yml)
requests a run every six hours (00:00, 06:00, 12:00 and 18:00 UTC).
Check the run history if a proposal is missing. Main pushes never regenerate it,
including pushes containing only release metadata. The refresh
decision for an open proposal runs in this order:

1. More than 20 commits behind main, or a head commit over 24 hours old:
   refresh.
2. Auto-merge not armed: refresh.
3. Auto-merge armed and the release freshness check has failed: refresh,
   because a stale proposal can never become the release main needs.
4. Auto-merge armed and the required checks are unknown: stop with an error.
5. Auto-merge armed: keep the head while every required check is passing,
   pending or skipped; otherwise refresh.

The head timestamp resets after a refresh; the PR creation timestamp does not.
Failed GitHub reads stop the refresh decision.

To request the same bounded refresh manually:

```sh
gh workflow run release-pr-daily.yml --ref main
```

Both triggers require a refresh decision and CI readiness on the measured
main snapshot. Before generation the job requires the [proposal
credential](release-token.md), checks that main still points at the measured
commit and rechecks proposal protection. A newly protected proposal skips
generation, correction and auto-merge changes. After correction and
verification, the workflow requests auto-merge on the exact final head.
Hosted rules determine required checks and merge queue admission.

The workflow corrects its changelog and runs
`scripts/sync-python-binding.py` on that branch. The correction commits
`CHANGELOG.md`, `bindings/python/Cargo.toml` and `bindings/python/Cargo.lock`
together, including when only binding versions changed. A failed sync stops
before the correction is pushed. The release workflow builds and tests Python wheels and an sdist from the
resolved tag, attaches them to the GitHub release, and gates crates.io publication
on their success. It does not publish to PyPI.

After merge, [Release](../.github/workflows/release.yml) waits for CI readiness
on the push SHA. Pending or unreadable CI can defer the cut. When release-plz
creates a release, the tag and merge commit can have different IDs even with
identical trees, as observed for v0.6.0. The optional share verifier compares
trees and checks provenance against the tag commit.

## Release PR checks

Version-only release PRs run Build, Test (default/shacl), and Pre-commit checks.
The changelog section check, release commit guard and package version verification
retain their existing checks. The merge queue recognizes the same version-only
diff even though it has no release branch name; adding code or changing a dependency
keeps full coverage. Windows native, wheels/sdist and pendant review skip verified
release PRs. Native and pendant checks run on main, and wheels run nightly.

Keep the existing fast required contexts and aggregates. If protection also requires
`windows-native`, `Wheels (linux-x86_64)`, `Wheels (linux-aarch64)`,
`Wheels (macos-arm64)`, `Sdist`, `Test sdist (build wheel from sdist)`,
`Test wheel (<platform>, py<version>)`, `Binding crate fmt + clippy` or
`pendant review`, the repository owner must remove those contexts from required
checks, including rulesets used by the merge queue. No workflow changes protection.

Artifact production stays in `release.yml` after the tag is cut. Tags created with
`GITHUB_TOKEN` do not trigger another workflow, so the cutting run invokes the
artifact jobs directly. Python packages explicitly check out that tag. The native
and Wasm jobs check tag identity on manual dispatch. On a push that created a
release, failure of native, Wasm or Python packaging prevents inline crates.io
publication and raises the unpublished-crate alert. Repair the assets first,
then recover publication separately.

## Repairing a release whose asset upload failed

For an existing release, set `tag` to the exact tag whose assets need repair.
Use the same value for the workflow ref and upload target.

```sh
gh workflow run release.yml --ref "${tag:?set the release tag}" -f tag="$tag"
```

The native and Wasm jobs build the dispatched ref and can overwrite archives
and checksums together with `--clobber`. Omitting `--ref` selects the
default branch. On dispatch, [assert-tag-is-head](../.github/actions/assert-tag-is-head/action.yml)
refuses an unresolved tag or a commit mismatch before upload. Correct the ref
if it fails. A matching checksum alone cannot establish the build's origin.

Dispatch skips release-plz, inline crates.io publication, its alert and the
MCP Registry job. After native artifacts succeed, it can still run Python
packaging, dispatch `publish-conformance-release.yml` on main with the release
tag (it attaches the conformance report, then rebuilds the public docs), wait for
the trusted share and notify downstream repositories. These jobs also apply
to newly created releases on push.

## Three guards between a release PR and its tag

These came from 0.16.5 (aegis-0zr). The release PR was prepared at about 05:40Z.
PRs #901 and #903 merged after that, and the release PR then merged on top of them. The
commit that was tagged shipped those two PRs, but the section did not list them.

1. **Release PR freshness** (status on the release PR head). Every push to `main`,
   and every new or regenerated release PR head, runs
   `scripts/release-pr-freshness.sh` (`.github/workflows/release-pr-freshness.yml`).
   It builds the exact squash commit the PR would merge as and verifies the section
   against it. When the result is stale, the diagnostic status goes red; it
   never dispatches a regeneration on a main push. The bounded proposal
   schedule owns refreshes, and the merge queue checks the combined tree.
   Only a same-repository
   `release-plz*` PR into `main` counts; a fork PR never does, and two open release
   PRs are an error, not a choice. The pre-cut changelog verifier below remains
   strict even when main advances after a proposal was prepared.
2. **The cut is verified before it happens.** The `release-plz` job runs
   `verify-changelog.sh --version <v>` on the commit it is about to tag, and
   refuses to tag if anything is missing. To repair a refused version, correct
   the unshipped section on the release PR. If the release PR already merged,
   submit a repair release PR for that same untagged version on `main`. Title it
   with the canonical release subject, `chore: release v<v>`, so that its squash
   commit is a repair release commit. The changelog PR check admits this canonical
   title on same-repository branches, including repair branches, and still verifies
   completeness before merge:

   ```sh
   scripts/fix-changelog.sh --version "${version:?set the untagged version}"
   ```

   The repair commit must pass CI and the pre-cut check. `release_commit_guard.py` accepts the newest first-parent commit with the
   canonical subject for the same untagged version as the cut point. A repair
   titled anything else, or naming another version, stays untagged, like every
   other later push.
3. **CI and Release never cancel the release commit's own run.** Both workflows
   give `chore: release v*` its own concurrency group.

## When a release is cut but not fully published

### The trusted repository share

The `repository-share` job runs only when the repository variable
`TRUSTED_REPOSITORY_SHARE_ENABLED` is `true` and the binary artifacts were built
successfully. It does not build the pendant. It waits for the
configured trusted producer, which runs on its own host and reads live outward
policy from its configured endpoint. Hosted runners never receive that policy.
If the producer is unavailable, this job fails with "Trusted repository share
missing". It is a separate job, so crates.io and the MCP Registry are no longer
skipped because of it (they were for 0.16.4 and 0.16.5).

Before publishing, the producer executes every declared repository competency
query from the pendant's own imported registry. Each must return a nonempty,
complete result; an empty answer or missing query stops publication. Subject
filters are checked against the public entity minter so a namespace change
cannot silently ship unusable questions. Run `just docs competency-test` for
the RDF positive and refusal controls.

The job waits up to 90 minutes for the archive, checksum and provenance.
With the variable off, the native Linux job records the deferral. A green
build alone does not establish share availability. The recovery procedure
assumes a latest-only producer (0.16.4 was superseded). Verify its current
schedule, policy and eligibility for the requested tag with the operator.

Recover the producer using the private operations runbook, then wait for its
normal scheduled run or use that runbook's scoped recovery command. Once its
assets are uploaded, inspect them and rerun only the waiting job:

```sh
gh release view "${tag:?set the release tag}" --json assets --jq '.assets[].name' | grep repository.pendant
gh run rerun --job "${share_job_id:?set the repository-share job ID}"
```

Don't use **Re-run failed jobs** on a run from before this change. On those runs
the share check was a step of `Binaries (x86_64-unknown-linux-gnu)`. Re-running
that job rebuilds the binary and uploads it again with `--clobber`, and the
producer's receipt binds the sha256 of the binary that was published first.

### Downstream notifications

The destinations in `release.yml` still use the `scbrown` owner. Confirm
delivery in each downstream repository independently.

- `notify-tap` sends `stack-release` to `scbrown/homebrew-tap` for a
  well-formed, published stable release. A missing `HOMEBREW_TAP_DISPATCH_TOKEN`
  or failed dispatch produces a warning. Verify any scheduled reconciliation
  at the destination.
- `notify-apt` sends `release-published` to `scbrown/apt` after native success
  unless cancelled. It has no prerelease filter. Configure `APT_DISPATCH_TOKEN`
  with Contents write access limited to that repository. Missing credentials,
  transport errors and responses other than HTTP 204 fail the job.

Correct the credential or network problem, then rerun that job alone. It
rebuilds nothing:

```sh
gh run rerun --job "${apt_job_id:?set the notify-apt job ID}"
```

Confirm delivery in the [publisher
runs](https://github.com/scbrown/apt/actions/workflows/publish.yml). A
`repository_dispatch` run should appear shortly after the release. Run
`python3 scripts/test-apt-dispatch.py` to exercise the step offline.

### Publishing a cut release to crates.io

A cut release whose `crates` job did not succeed now shows a red
`crates.io NOT published` job. When the asset jobs are fixed, publish the tag
through the manual lane. Dispatch it on the tag, and run a dry run first:

```sh
tag="quipu-ai-v${version:?set the version without a leading v}"
gh workflow run crates.yml --ref "$tag" -f version="$version" -f dry_run=true
```

Wait for the dry run to pass and confirm the intended version before
dispatching the permanent publish in the same shell.

```sh
gh workflow run crates.yml --ref "$tag" -f version="$version" -f dry_run=false
```

After completion, verify that exact version and recover the MCP listing
separately if needed.

```sh
curl -fsS -H 'User-Agent: quipu-release' "https://crates.io/api/v1/crates/quipu-ai/$version" \
  | jq -e --arg version "$version" '.version.num == $version'
```

crates.io Trusted Publishing is configured per workflow file. If only
`release.yml` is registered for `quipu-ai`, the `crates.yml` lane is refused at
"Authenticate with crates.io" and nothing is published. The crate owner then has
to add `crates.yml` as a second trusted publisher on crates.io.

A crates.io version is permanent, so whoever owns the release lane decides
whether a skipped version, such as 0.16.4 after 0.16.5, is published at all.

## Rehearsing the release workflow without touching a real release

A pull request cannot exercise `release.yml`'s asset path — this is not a hypothetical gap:
v0.3.33's release-side wasm job died (`spawnSync .../target/release/quipu ENOENT`) while the
PR-side job was green on the identical commit, because what the PR job exercised was
`ci.yml`'s environment rather than `release.yml`'s.

Before rehearsing, confirm that downstream effects are acceptable. Even a
prerelease can dispatch conformance and notify apt. Check producer eligibility
before expecting a trusted share. Deleting the tag cannot undo external work.

1. Create a throwaway tag such as `rehearsal-<unique-name>` at the intended
   commit and create a **prerelease** for it. Confirm it is marked prerelease.
2. Set `tag` to that throwaway tag and use the asset repair command above.
3. Inspect native and Wasm uploads, Python wheels and sdist tests, conformance
   dispatch, share status and downstream notifications. Check actual delivery
   separately from the dispatch result.
4. After the jobs finish, remove the throwaway release, its assets and tag.

A human-published prerelease can trigger [crates.yml](../.github/workflows/crates.yml).
Its publish job skips prerelease events. Manual dispatch takes a separate path.
The shared publish guard rejects rehearsal refs (`rehearsal-*`, `*-rehearsal`,
`test-*`), prerelease versions and version mismatches.

Measured on 2026-09-05: the rehearsal at `rehearsal-wasm-20260905-0951` fired run `33959092337`,
which failed **only because crates.io Trusted Publishing is unconfigured**. That is worth stating
plainly, because it is the reason the guards above are not optional: a procedure whose safety
depends on a different system being broken is not safe, it is untested — and it would have expired
silently the moment Trusted Publishing was configured. Every refusal in
`scripts/ci/crates-publish-guard.sh` holds with Trusted Publishing fully working, and
`scripts/ci/crates-publish-guard.sh --selftest` demonstrates each of them (plus a control arm, so
the suite can tell a correctly strict guard from a uniformly broken one). CI runs that selftest in
`Pre-commit checks`, which gates `release-correctness`.

That tag's commit *is* the commit being built, so `assert-tag-is-head` passes — the guard is
designed to permit exactly this.

This procedure was exercised on 2026-09-05 (run `33959094905`) against a throwaway prerelease at
`8ca4bcd`. It is also what proves the repair form above, because a rehearsal dispatched with
`--ref <tag>` *is* the repair form: the guard printed

```text
tag rehearsal-wasm-20260905-0951 -> 8ca4bcd73f7021c18d7b4b272cdbbb588ffcaa55
this run built                   -> 8ca4bcd73f7021c18d7b4b272cdbbb588ffcaa55
OK: rehearsal-wasm-20260905-0951 is the commit this run built.
```

and all nine steps of the wasm asset job passed, including the shared build and smoke actions and
the upload. That run is the first green execution of the release-side wasm job since it died on
v0.3.33.

## How crates.io publication works

The normal publisher is the push-only `crates` job in `release.yml`.
`crates.yml` accepts manual dispatch and published release events. An eligible
stable release event requests a real publish. Manual dispatch defaults to a dry run.

**Why the publish moved.** `crates.yml` triggers on `release: [published]`, but a release created
by a workflow using `GITHUB_TOKEN` does not trigger further workflows, and release-plz creates the
release that way. Measured 2026-09-05 as a controlled pair: v0.3.34's release produced **no**
`crates.yml` run at all, while a prerelease created by hand on the same day **did**. The cost of
that was six versions: crates.io served 0.3.27 from 2026-08-27 while the repo shipped through
0.3.33, so `cargo add quipu-ai` silently installed nine-day-old code. A missing crate fails loudly;
a stale one succeeds silently, which is why nobody noticed.

Running the publish as a job in `release.yml` removes the cross-workflow event entirely — there is
nothing left to be swallowed. It requires successful Wasm, native and Python
packaging, because a crates.io version, once published, is permanent.

**Do not read a green `crates.yml` run as a publish.** The 2026-09-03 run was `success` and moved
nothing: it was dispatched with `dry_run=true`, and the dry-run branch skips both the
authentication and the publish steps, so it goes green without exercising either. That
indistinguishability is now fixed at both ends — the dry-run branch says in the log that it
published nothing, and the real branch ends by polling crates.io and **failing** if the registry
does not serve the version it was asked to publish.

Use the exact-version query in the [recovery steps](#publishing-a-cut-release-to-cratesio).
Include a descriptive User-Agent. The maximum version alone cannot confirm
publication of an older release.

The crate is published as `quipu-ai`. The `quipu` name on crates.io belongs to an unrelated
post-quantum cryptography library.

## The MCP Registry listing

On a push that created a release, successful native artifacts and crates.io
publication enable `mcp-registry`. Notifications and share verification run
independently. The [MCP workflow](../.github/workflows/mcp-registry.yml)
builds and tests `ghcr.io/intigraph/quipu:<version>` from the release tarball,
pushes the image and validates the stamped `server.json` even when listing
publication is skipped.

Publishing to the [official MCP Registry](https://registry.modelcontextprotocol.io)
requires both `refs/heads/main` and a true `publish` input. Release derives
that input from `MCP_REGISTRY_PUBLISH == 'true'`. Manual dispatch supplies it
directly and defaults to false. Check that the image is publicly readable
before requesting publication.

Nobody edits the version in `server.json`: the job stamps it from the tag. For a first publish or a
retry against an existing release, dispatch from `main`:

```bash
gh workflow run mcp-registry.yml --ref main -f tag="${tag:?set the release tag}" -f publish=true
```

Verify by the registry, not by the workflow:

```bash
curl -s 'https://registry.modelcontextprotocol.io/v0.1/servers?search=io.github.intigraph/quipu' \
  | jq -r '.servers[].server.version'
```

## Changelog boundaries after a release merge

**When the changelog gates.** Changelog staleness never gates an ordinary push
to main or CD. Every ordinary merge leaves the pending section stale by design;
git-cliff regenerates it in the release PR. The checks that block are:

- the release-plz/* and repair release PRs (`Changelog check`, before merge);
- the cut itself: Release refuses to tag a version whose section misses a
  packaged commit;
- on the release commit's own push, Release's `Verify changelog` job also runs
  `--main` and re-checks any pending release PR.

On any other push, that job still self-tests the guard and reports a merged but
untagged release, but its staleness steps are skipped.

On main, `just changelog-verify --main` checks the package version section up
through its release commit, using the tag when present or the first-parent
commit that set the version in `Cargo.toml` otherwise. It checks subsequent
packaged commits separately under `[Unreleased]` as an informational notice,
including the missing commit hashes. Unreleased is generated at release time by
git-cliff during release PR preparation; it is not hand-maintained per merge.
Frozen release sections remain strict on main and PRs. A pending release PR still
checks its own version section through its version transition. Explicit
`--range` remains available for a single-window investigation.

If a release merge remains untagged, Release reports `release vX merged at
<sha> but untagged:` with the failed job and step from that commit's Release
run. Pending retries and unavailable run details are identified explicitly.
Later pushes do not tag their own HEAD with the stranded version. Repair it with
a repair release commit (`chore: release v<v>`, step 2 above), which becomes the
new cut point. Rerunning the original release commit's Release run re-checks the
same defective tree and cannot cut it. A missing tag alone does not imply missing changelog entries.
