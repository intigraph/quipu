# Release-plz cost and the 0.x semver-check exception

The [Release-plz configuration](../release-plz.toml) keeps conventional-commit
versioning. The automatic API-break hint is disabled **only for `quipu-ai`**, while that
package is 0.x and Release-plz's own publication is disabled
(`publish = false`). That setting only stops release-plz from publishing.
The separate [crates job](RELEASING.md#how-cratesio-publication-works) can
publish to crates.io after a push creates a release and its asset jobs pass.
Verify each version at the registry.
This is not a claim that an API change is compatible. Reviewers must still mark
breaking changes correctly in Conventional Commits.

## Sharing API migration after 0.15.0

This migration note records the 0.16.0 release window. For the current
package version see [Cargo.toml](../Cargo.toml).

The public, exhaustive sharing structs gained fields after 0.15.0:

- `ShareFiles`: `alignments`.
- `ShareManifest`: `embedding` and `alignments_hash`.

Rust callers constructing these structs with literals must add the new fields,
using `None` when the corresponding data is absent. Serde defaults let older
JSON omit these optional members; they do not make an older Rust struct literal
compile against the new API.

The release instructions called for 0.16.0 instead of 0.15.1, using a
`BREAKING CHANGE:` footer and a breaking Conventional Commit subject. They
called for regenerating the proposal through Release-plz and reviewing the
version and changelog. The packaged Rust API docs also carry the migration
note because the crate excludes this documentation directory.

## Why the cache alone was insufficient

The historical cold check took 1,203 seconds. A dedicated Rust cache and ledger
path filter already existed, but three code-push Release-plz jobs on 2026-10-16
still took 1,321, 1,325 and 1,355 seconds. The original repository recorded the first as
[run 38893215505](https://github.com/scbrown/quipu/actions/runs/38893215505): API
compatibility ran from 11:32:00 to 11:52:49Z (1,249 seconds), with a cache miss.
Installing the prebuilt cargo-semver-checks binary was subsecond. The long work
was checking the library, not installing the tool.

The historical ledger-only control was commit 459b598 with no Release run.
Today [Release](../.github/workflows/release.yml) ignores main pushes confined
to `benchmark/public/results/**` and `docs/book/src/benchmarks/conformance.md`.
A push touching another path is eligible. Check hosted run history for actual
execution. The exact-commit CI and release-window checks remain in place.

## Reversal

**Restore `semver_check = true` (or remove the override) before enabling
Release-plz publication (`publish = true`) or reaching 1.x.** `scripts/check-semver-policy.py` runs in source CI
and before Release-plz, refusing those transitions while the exception remains.
The exception cannot be copied to another package or widened to the workspace.
The [policy check](../scripts/check-semver-policy.py) reads the manifest and
Release-plz configuration. It cannot detect publication by the separate
`crates` job. If the policy goal is to cover every publicly distributed
crate, restore the check now. Changing `publish` would change the publisher.

A performance rollback simply restores the check; leave CI, publication
credentials, tags, releases and the ledger filter untouched.

## Acceptance is a measured run

To repeat the measurement, select an ordinary code push to main where the
Release-plz job actually ran. Record the exact SHA, run and step timings
from the jobs API. The original target was under about five minutes versus
1,321–1,355 seconds. A green PR alone cannot establish hosted timing.
Measure the separate CI correctness wait independently.
