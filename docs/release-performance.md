# Release-plz cost and the private 0.x exception

Release-plz keeps conventional-commit versioning, the exact-commit CI correctness
gate, release-window coverage checks and the existing ledger-only push filter.
Its automatic API-break hint is disabled **only for `quipu-ai`**, while that
package is 0.x and Release-plz's own publication is disabled
(`publish = false`). That setting only stops release-plz from publishing.
`quipu-ai` is still published to crates.io by the separate `crates` job in
`release.yml`, so the exception does not mean the crate is unpublished.
This is not a claim that an API change is compatible. Reviewers must still mark
breaking changes correctly in Conventional Commits.

## Sharing API migration after 0.15.0

*Historical (the crate is now at 0.19.x).* This section recorded the
instructions for the 0.16.0 release and is kept as the migration note.

The public, exhaustive sharing structs gained fields after 0.15.0:

- `ShareFiles`: `alignments`.
- `ShareManifest`: `embedding` and `alignments_hash`.

Rust callers constructing these structs with literals must add the new fields,
using `None` when the corresponding data is absent. Serde defaults let older
JSON omit these optional members; they do not make an older Rust struct literal
compile against the new API.

The release containing these additions must be 0.16.0, rather than 0.15.1.
Record this source compatibility break with a `BREAKING CHANGE:` footer and a
breaking Conventional Commit subject, so the normal Release-plz workflow derives
the next version. The migration note also lives in the packaged Rust API docs:
the crate excludes this documentation directory from its release content.
Regenerate the release PR through that workflow, then review its version and
generated changelog. Do not edit the bot's release branch or existing tags.

## Why the cache alone was insufficient

The historical cold check took 1,203 seconds. A dedicated Rust cache and ledger
path filter already existed, but three code-push Release-plz jobs on 2026-10-16
still took 1,321, 1,325 and 1,355 seconds. The first was
[run 38893215505](https://github.com/scbrown/quipu/actions/runs/38893215505): API
compatibility ran from 11:32:00 to 11:52:49Z (1,249 seconds), with a cache miss.
Installing the prebuilt cargo-semver-checks binary was subsecond. The long work
was checking the library, not installing the tool.

The ledger filter works independently: commit 459b598 changes only the two
allowlisted ledger-output locations and has no Release run. Source and normal
CI changes outside those locations still run Release.

## Reversal

**Restore `semver_check = true` (or remove the override) before enabling
Release-plz publication (`publish = true`) or reaching 1.x.** `scripts/check-semver-policy.py` runs in source CI
and before Release-plz, refusing those transitions while the exception remains.
The exception cannot be copied to another package or widened to the workspace.
The `crates` job already publishes `quipu-ai` outside Release-plz, and this
guard cannot observe that, so the exception rests on the reviewers' judgement
of breaking changes rather than on the package being unpublished. Decide
explicitly whether that publication should also end the exception.

A performance rollback simply restores the check; leave CI, publication
credentials, tags, releases and the ledger filter untouched.

## Acceptance is a measured run

After the source change lands through review, measure the next ordinary **code**
main push using the jobs API: Release-plz wall time should be under about five
minutes versus 1,321–1,355 seconds. Record the exact SHA, run and step timings.
Keep the performance item open until that run completes. A fixture or a green
source PR does not prove the hosted timing. CI correctness wait time is a
separate job and is not removed from release safety by this exception.
