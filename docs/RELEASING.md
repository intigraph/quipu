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

## The normal path — nobody dispatches anything

`release-pr-daily.yml` considers a release proposal every six hours (00:00,
06:00, 12:00 and 18:00 UTC). Main pushes never regenerate the proposal,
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

Both scheduled and manual runs use the same protection, then require CI on the
measured main snapshot before generating anything. The protection is checked
again immediately before generation, after CI and setup; a newly protected
proposal skips generation, correction and auto-merge changes. After correction and
verification, the workflow arms auto-merge on the exact final head. As soon as
its required checks pass, GitHub can enter it into the merge queue; the queue
tests main plus the proposal. Extended checks are not additional queue gates.

The workflow corrects its changelog and runs
`scripts/sync-python-binding.py` on that branch. The correction commits
`CHANGELOG.md`, `bindings/python/Cargo.toml` and `bindings/python/Cargo.lock`
together, including when only binding versions changed. A failed sync stops
before the correction is pushed. The release workflow builds and tests Python wheels and an sdist from the
resolved tag, attaches them to the GitHub release, and gates crates.io publication
on their success. It does not publish to PyPI.

`release-plz` opens a release PR. Merging it to `main` tags the commit it built and the
`release` workflow publishes the GitHub release and its assets. That is the whole procedure.
The tag and the built commit agree by construction, because release-plz tags the very commit
the run is building.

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
and Wasm lanes retain their tag/tree guards. A failed artifact job prevents crates.io
publication and raises the existing unpublished-crate alert. Retry the workflow on
the same tag as below; no merge or merge hold is needed. Pendant publication retains
its existing trusted-producer gate.

## Repairing a release whose asset upload failed

`release.yml` has a `workflow_dispatch` path that takes a tag. It exists for exactly one
situation: a release whose asset upload failed, re-run against **its own commit**.

```sh
gh workflow run release.yml --ref <tag> -f tag=<tag>
```

Here and below, `<tag>` and `<v>` are placeholders: substitute the real tag
(for example `quipu-ai-v0.19.28`) and version (`0.19.28`) before running a
command. Pasted literally, the shell reads `<tag>` as an input redirection.

**`--ref <tag>` is the load-bearing part, and it is not the default.** The asset jobs check
out with no explicit `ref`, so they build whatever ref the workflow was dispatched on.
`gh workflow run` uses the repository's default branch unless you pass `--ref` — so the
obvious command builds `main` and merely *labels* the output with your tag.

That is not a cosmetic error. Every asset upload passes `--clobber`, both asset jobs run on
a dispatch (the binary tarball, its `.sha256`, and the repository pendant), and the checksum
files are regenerated in the same run — so they agree with the wrong build and a downloader
verifying the release **passes**. The substitution is self-consistent and undetectable, and
a release page is not revertible.

`assert-tag-is-head` refuses that case before any asset is written, and prints the command
above. If you are reading its refusal: you almost certainly omitted `--ref`. Add it. Do not
remove the check to get past it — the check is the only thing standing between a failed
upload and a silently corrupted published release.

An unresolvable tag also refuses, so the guard fails closed.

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
   scripts/fix-changelog.sh --version <v>   # rewrites only the <v> section
   ```

   The Release run for the repair commit cuts the version once its section covers
   it. `release_commit_guard.py` accepts the newest first-parent commit with the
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

The producer serves only the **latest** release. A release superseded before the
producer recovers never gets a share from its schedule. 0.16.4 is in that state.

Recover the producer using the private operations runbook, then wait for its
normal scheduled run or use that runbook's scoped recovery command. Once its
assets are uploaded, inspect them and rerun only the waiting job:

```sh
gh release view quipu-ai-v<v> --json assets --jq '.assets[].name' | grep repository.pendant
gh run rerun <release-run-id> --job <repository-share job id>  # rebuilds nothing
```

Don't use **Re-run failed jobs** on a run from before this change. On those runs
the share check was a step of `Binaries (x86_64-unknown-linux-gnu)`. Re-running
that job rebuilds the binary and uploads it again with `--clobber`, and the
producer's receipt binds the sha256 of the binary that was published first.

### The signed apt repository

After the binary archives are uploaded, the **Notify signed apt repository**
job sends a `release-published` repository dispatch to `scbrown/apt`, whose
publisher then repackages the release. The job needs the repository secret
`APT_DISPATCH_TOKEN`: a fine-grained token restricted to `scbrown/apt` with
Contents write access. A person must set it. The job fails when the secret is
missing, when the request cannot be sent, or when GitHub answers anything other
than 204. That failure is deliberate, because no scheduled run on the apt side
would pick up a missed release. Unlike the Homebrew tap, apt has no hourly
reconciliation.

Correct the credential or network problem, then rerun that job alone. It
rebuilds nothing:

```sh
gh run rerun <release-run-id> --job <notify-apt job id>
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
gh workflow run crates.yml --ref quipu-ai-v<v> -f version=<v> -f dry_run=true
gh workflow run crates.yml --ref quipu-ai-v<v> -f version=<v> -f dry_run=false
curl -s -H 'User-Agent: quipu-release' https://crates.io/api/v1/crates/quipu-ai | jq -r .crate.max_version
gh workflow run mcp-registry.yml --ref main -f tag=quipu-ai-v<v> -f publish=true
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

To exercise it for real:

1. Create a throwaway tag at the commit you want to build.
2. Create a **prerelease** for that tag. Prerelease matters: a deploy lane that resolves the
   latest *published* release must not be able to select it. The dispatch requires the
   release to exist already, so create it before dispatching.
3. `gh workflow run release.yml --ref <throwaway-tag> -f tag=<throwaway-tag>`
4. Confirm the jobs are green and the assets are the ones you expected. The
   dispatch also runs the `python-packages` job, which builds and tests wheels
   and an sdist for the rehearsal tag.
5. Delete the release and the tag, and any assets the rehearsal attached.

**Creating that prerelease fires `crates.yml`.** `release: [published]` fires for prereleases as
well as real ones, so step 2 triggers the crates.io publish lane. The publish job refuses a
prerelease outright, and since aegis-pb4rzi it *also* refuses any ref named like a rehearsal
(`rehearsal-*`, `*-rehearsal`, `test-*`) and any version that is not the one the run explicitly
said it intended to publish. Without those, `cargo publish` would try to publish whatever version
`Cargo.toml` currently holds, under a tag nobody intends to ship.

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

## What a release does NOT do

A release **does** now publish `quipu-ai` to crates.io, but not from `crates.yml`. The real lane is
the `crates` job in `release.yml`, added for aegis-pb4rzi; `crates.yml` is the manual lane only.

**Why the publish moved.** `crates.yml` triggers on `release: [published]`, but a release created
by a workflow using `GITHUB_TOKEN` does not trigger further workflows, and release-plz creates the
release that way. Measured 2026-09-05 as a controlled pair: v0.3.34's release produced **no**
`crates.yml` run at all, while a prerelease created by hand on the same day **did**. The cost of
that was six versions: crates.io served 0.3.27 from 2026-08-27 while the repo shipped through
0.3.33, so `cargo add quipu-ai` silently installed nine-day-old code. A missing crate fails loudly;
a stale one succeeds silently, which is why nobody noticed.

Running the publish as a job in `release.yml` removes the cross-workflow event entirely — there is
nothing left to be swallowed. It runs after the wasm and binary asset jobs and only if both
succeeded, because a crates.io version, once published, is permanent.

**Do not read a green `crates.yml` run as a publish.** The 2026-09-03 run was `success` and moved
nothing: it was dispatched with `dry_run=true`, and the dry-run branch skips both the
authentication and the publish steps, so it goes green without exercising either. That
indistinguishability is now fixed at both ends — the dry-run branch says in the log that it
published nothing, and the real branch ends by polling crates.io and **failing** if the registry
does not serve the version it was asked to publish.

**Verify a publish by the registry, not by the workflow.** Note that crates.io requires a
`User-Agent`; without one it answers 403, which reads as "blocked" or "absent" rather than "you
forgot a header".

```bash
curl -s -H 'User-Agent: your-name (contact)' \
  https://crates.io/api/v1/crates/quipu-ai | jq -r '.crate.max_version'
```

The crate is published as `quipu-ai`. The `quipu` name on crates.io belongs to an unrelated
post-quantum cryptography library.

## The MCP Registry listing

The publishing job that runs last in a release, `mcp-registry`, calls `.github/workflows/mcp-registry.yml`. It builds
`ghcr.io/intigraph/quipu:<version>` from the release tarball, runs it the way VS Code does after an
Install click, pushes it, then stamps `server.json` with the released version and validates it.
It **publishes** to the [official MCP Registry](https://registry.modelcontextprotocol.io) only when
the repository variable `MCP_REGISTRY_PUBLISH` is `true`. The registry reads the image's ownership
LABEL with an anonymous pull and refuses a private image, so the variable waits until the
ghcr.io package is public.
(The alerting and tap-notification jobs, `crates-not-published` and
`notify-tap`, are defined after it and can still run.)

Nobody edits the version in `server.json`: the job stamps it from the tag. For a first publish or a
retry against an existing release, dispatch from `main`:

```bash
gh workflow run mcp-registry.yml --ref main -f tag=quipu-ai-v<version> -f publish=true
```

Verify by the registry, not by the workflow:

```bash
curl -s 'https://registry.modelcontextprotocol.io/v0.1/servers?search=io.github.intigraph/quipu' \
  | jq -r '.servers[].server.version'
```

### Changelog boundaries after a release merge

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
