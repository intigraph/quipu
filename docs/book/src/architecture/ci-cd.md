# CI/CD and Releases

> **Implementation status (2026-07-23, kelly):** ✅ **Implemented.** `.github/workflows/ci.yml`
> has correctness, invariant, and housekeeping jobs; `release.yml` uses
> `release-plz-action@v0.5` behind the exact-SHA correctness aggregate;
> `docs.yml` builds the mdBook and deploys to Pages. `release-plz.toml`, `cliff.toml`,
> `.pre-commit-config.yaml`, and `justfile` all present. (A `changelog-check.yml`
> guard now exists too — additive.) Verified by reading the workflows.

Quipu uses GitHub Actions for continuous integration and release-plz for
automated versioning and changelog generation.

## CI Pipeline

CI classifies changes using `ci/change-classes.yml`. Draft pull requests
skip many jobs. For a ready PR, a push to `main` or a merge-queue tree,
the class determines which jobs must run. Format, Clippy, Test and Build
have bypass jobs that preserve check names when their work is skipped.
**Test (shacl)** passes only when two parallel jobs, **Shacl test suite** and
**OWL test suite**, both pass; it reports the bypass itself.
**Generated docs drift** runs conditionally.

**Release correctness** checks the classification and job results with
`scripts/ci/change-class.py gate`. Missing or skipped required jobs fail
the gate. An optional job may be skipped, but a failure in a job the gate
depends on, including Format or Markdown lint, also fails the gate.
PR runs cancel superseded heads; main and merge-queue verdicts finish.

| Expensive surface | PR coverage | Nightly coverage |
|-------------------|-------------|------------------|
| Extended features, full build, three-OS ONNX, string-filter and mixed-load ratchets | Nightly | Every run |
| Seeded merge load and full W3C conformance re-derivation | Nightly | Every run |
| Python wheels, sdist and installed-artifact tests | Python/binding paths and their workflow controls | Full platform matrix |
| Wasm harness and browser bundle | Wasm sources, shared actions, lockfiles and their controls | Every run |
| Book build | Documentation sources and browser assets | Main source changes also rebuild Pages |

The CI schedule at 05:17 UTC is the single heavy-suite orchestrator. Python,
merge-load and conformance share their existing definitions through reusable
workflows, so nightly coverage cannot diverge into another copy. A manual CI
run exercises the same gate without publishing. `just ci test` checks this topology
and the release guards offline, including failure and missing-evidence cases.

Every PR also packs the Python source package without compiling it and refuses
one that lacks a file its Rust code embeds (`scripts/check-python-sdist.py`, a
pre-commit hook). maturin is pinned to one exact version for the check, the
workflow and `pip` builds, so a new maturin arrives in a PR, not in a nightly.

### Experimental nightly channel

Only a scheduled run on `main` can publish a nightly GitHub prerelease. All
nightly suites must succeed: failed, cancelled, missing or skipped suites refuse
**Nightly correctness**. Publication consumes the Linux x86_64 full-feature
CLI/server package already built in that run, verifies its checksum and embedded
source SHA, and requires the gate to name that same SHA. It never rebuilds after
the gate. Tags are immutable `nightly-<run-id>-<full-commit-sha>` prereleases, excluded from
`latest`; an existing different package is refused rather than overwritten.

To opt in, select the exact experimental nightly in the repository's Releases,
download `quipu-nightly-linux-x86_64.tar.gz` and its `.sha256`, verify with
`sha256sum -c`, then extract into a separate directory. Keep the previous
installation and a store backup before trying it. Consult `FEATURES.txt` for
ONNX runtime/model requirements. Experimental compatibility and schema changes
can break running systems; rollback may require the pre-upgrade store backup.
This channel does not publish crates, PyPI packages or Homebrew formulae.

A red scheduled gate or publication updates the single **Nightly correctness
failure** issue with the source SHA, failed-stage results and run URL. It does
not silently ship a partial nightly. Stable promotion is a separate release
review after a seven-day soak; this workflow never promotes a nightly or changes
the stable release workflow. A deferred optional failure is therefore discovered
on nightly rather than during an unrelated PR; fixes retain their PR-local tests.

## Release Automation

Pushes to `main` trigger the release workflow (`.github/workflows/release.yml`).
Before release-plz runs, it waits for CI's `Release correctness` check on the
exact pushed SHA. After a reviewed release PR merges, [release-plz](https://release-plz.ieni.dev/)
creates the tag and GitHub release. Its `publish = false` setting disables
crate publication through release-plz. Separate publishing jobs have their
own controls.

`release-pr-daily.yml` schedules release proposals every six hours
(00:00, 06:00, 12:00 and 18:00 UTC) and supports manual dispatch.
The two commands together:

1. Analyze conventional commits since the last release
2. Bump the version in `Cargo.toml`
3. Generate a changelog from commit messages
4. Create a GitHub release with a git tag

If the wait budget expires while correctness is queued, running, absent or
unreadable, the waiter reports **DEFERRED**, emits `ready=false`, and skips
release-plz. This is neither a code failure nor permission to publish. A genuine
completed non-success check still fails the waiter. `release-ci-ready.yml`
observes both CI and Release completion, then rearms only an initially deferred
Release whose exact SHA is still main and whose genuine correctness check is
terminal. It retries once, using the existing gate again. Superseded commits,
pull requests, foreign repositories and already retried runs are never rearmed.
If that one retry remains unready, inspect the recorded reason before an operator
reruns it; no deadline or completion event substitutes for a successful check.

### Conventional Commits

Commit messages drive changelog categories:

| Prefix | Category |
|--------|----------|
| `feat:` | Added |
| `fix:` | Fixed |
| `refactor:` | Changed |
| `doc:` | Documentation |
| `test:` | Testing |
| `chore:` | Miscellaneous |
| `ci:` | CI/CD |

git-cliff applies the first matching rule in `cliff.toml` order, so the prefix
rules above win. A commit whose body mentions `security` lands in **Security**
only when its subject matched none of those prefixes (for example a `perf:`
or `style:` commit). The `revert` rule follows the security rule.

### Configuration

- **release-plz.toml** -- enables git releases and tags; `publish = false`
  means release-plz itself never publishes to crates.io. Publishing is a
  separate job in the release workflow (`release.yml`), which uses the shared
  `.github/actions/crates-publish` action; `crates.yml` is the manual lane
  for the same action.
- **cliff.toml** -- [git-cliff](https://git-cliff.org/) template for
  changelog formatting with GitHub links and commit SHAs

## Documentation Deployment

The docs workflow (`.github/workflows/docs.yml`) builds the mdbook and
deploys to GitHub Pages on pushes to `main`:

1. Build: `mdbook build docs/book`
2. Deploy: upload to GitHub Pages (main branch only)

## Pre-commit Hooks

Local development uses pre-commit hooks (`.pre-commit-config.yaml`):

- Trailing whitespace and end-of-file fixes
- YAML and JSON validation
- Merge conflict detection
- Large file checks
- Markdown linting (markdownlint-cli2)
- File size limits (warn at 400 lines, error at 500 for Rust source)

Install hooks with:

```bash
just setup
```

## Quality Gate

Before pushing, run the full quality gate:

```bash
just check       # All pre-commit hooks
just docs check  # Markdown lint + mdbook build
```
