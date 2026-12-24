# CI job budget candidate

**Status: historical.** The 19-to-17 job count below was a modeled budget for
the workflow as it stood before change-class selection. It no longer describes
`.github/workflows/ci.yml`; the current shape follows, and the original
candidate text is preserved unchanged after it as evidence.

## Current shape (read from the workflows)

Required CI no longer has one fixed pull-request fanout, so a single job count
is not meaningful. The `Classify change` job reads the one declared change-class
map, `ci/change-classes.yml`, through `scripts/ci/change-class.py` and emits a
`ci_<job>` flag per gated job. Each gated job runs only when that flag is true
(and, on a pull request, only when the PR is not a draft). Push to `main`,
`schedule` and `workflow_dispatch` have no diff to classify and run as `full`.

| Class | Paths (first matching rule wins) | Required CI jobs |
| --- | --- | --- |
| `full` | `src/**`, `crates/**`, `bindings/**`, manifests, `shapes/**`, `ontologies/**`, `queries/**`, `.github/**`, `scripts/ci/**`, `ci/**`, Nix files, `justfile`, pre-commit config, anything unmatched | all mapped jobs |
| `test` | `tests/**`, `test-fixtures/**`, `proptest-regressions/**` | fmt, writer ownership, clippy, test, build, pre-commit, source size, SHACL write path, conformance |
| `docs` | `docs/**`, `*.md` | pre-commit, markdown lint, generated docs, source size |
| `changelog` | `CHANGELOG.md` | pre-commit, markdown lint |
| `wasm` | `wasm/**` | pre-commit, source size, wasm, wasm explorer |
| `release` | release-plz head branch that only bumps versions and the changelog | build, test, pre-commit |

A required status context whose job the class bypasses is reported by a twin
job of the same name (`Format`, `Clippy (default|shacl)`, `Test (default)`,
`Build`) that runs only when the real job is bypassed; twins never run for
`full`. `Test (shacl)` has no twin: it is a verdict job over two parallel suites
(see below) and reports the bypass itself. `Release correctness` needs every mapped job and runs
`change-class.py gate`, so a failed or cancelled required job, or a classifier
that did not succeed, refuses. Some jobs are deferred by event: `Wasm (browser
harness)` and `Wasm (browser bundle)` run in the merge queue, on schedule and on
dispatch, not on a pull request; `Markdown lint` runs on a pull request but not
on push or in the merge queue.

Conditional matrices in the current workflow:

- `Writer ownership` — `ubuntu-latest`, `macos-latest`, `windows-latest`, when
  `ci_writer_ownership` is true.
- `Clippy` — `default` (`--no-default-features`) and `shacl`
  (`--no-default-features --features shacl`), when `ci_clippy` is true.
- `Test` — `default` only, when `ci_test` is true.
- `Bundled ONNX runtime` — the same three operating systems, on schedule and
  dispatch only.

The shacl and OWL test configurations are separate jobs on separate runners:
`Shacl test suite` (`cargo test --no-default-features --features shacl`, the
read-profile controls and the pendant merge check) and `OWL test suite` (`cargo
test --features shacl,owl`). They used to run back to back in one `Test (shacl)`
job. On a measured main run that job took 49 minutes: about 20 for shacl, 28 for
OWL and 1 for the pendant check, while the next slowest job took 10.

`Test (shacl)` is now a verdict job that needs both suites. Branch protection
and deployment admission require that context by name, and deployment admission
does not read `Release correctness`, so the verdict keeps an OWL failure blocking
both without a settings change. It runs even when a suite failed, because a
skipped check can be read as a pass; until both suites finish it does not exist
yet, which consumers must treat as not ready. The old job's target directory used
about 6 GB of a 145 GB disk with 79 GB free, so neither suite needs a clean step.

`Source and shape invariants` still runs the file-size checks together with the
shape-invariant self-test and check in one job. `Extended features`, `Build
(full bundle)`, `Mixed load performance ratchet` and `String filter query
performance gate` run on schedule and dispatch only, under `Extended
correctness` and the nightly gate (cron `17 5 * * *`). The query-performance
job that the historical text counted on pull requests is therefore no longer a
pull-request job.

### Conformance eligibility

`.github/workflows/conformance.yml` no longer has a `pull_request` trigger or a
path filter of its own. It runs as a reusable workflow called by the `conformance`
job in CI, which is gated on `ci_conformance`: classes `full` and `test` require
it; `docs`, `changelog`, `wasm` and `release` bypass it (a release-only bump is
rerun on the main push). It is skipped on draft pull requests. Within it:

- `Conformance expectation controls` and `SHACL 1.2 passing-ID ratchet` run
  whenever the workflow is called.
- `Re-derive conformance from the pinned W3C suite` runs only when CI passes
  `rederive: true` (schedule or dispatch) or when the workflow is dispatched
  directly with a `release_tag` to measure and publish.

The Docs workflow keeps its own `pull_request` path filter.

The branch-protection required-context list is repository configuration, not
workflow source, and was not re-read for this status update.

## Historical candidate (preserved as written)

The pinned CI workflow expands to 19 jobs on a pull request. This candidate
expands to 17: the shacl runner also executes the unchanged shacl+owl test
configuration, and the source-size runner executes the unchanged shape invariant
self-test and check. No feature configuration or command is dropped. The six
required branch-protection names remain unchanged. Extended correctness still
requires the combined invariant job. Main retains both invariant checks.

This is a modeled job-count change, not measured hosted runtime reduction. Review
must verify the serialized legs and observe a real post-adoption run. Runtime,
cache cost and queue fairness are not claimed unchanged. Docs and Conformance
already have PR path filters; their unchanged path lists include only their
relevant source/book/build inputs. A source change still needs Conformance. An
untouched docs or conformance path does not trigger that workflow.

Further path filtering inside required CI needs conditional-skip policy and
branch-protection review: skipping a required check must not strand the PR or
turn unknown coverage into green. This prototype deliberately does not remove a
required check. Publication follows the designated serial order and current source review, CI
and merge-helper gates.

The installed CD manifest was also checked: its four required names (`Build`,
`Test (shacl)`, `Test (default)`, `Pre-commit checks`) remain unchanged. The shape
and size checks are combined, never path-skipped; a failing component keeps the
combined job red. This candidate awaits review and observed
hosted fanout after adoption.

Hosted before snapshot for the current workflow-configuration PR485 materializes
16 CI jobs, plus one Docs, one Changelog scrub and three Conformance jobs (21
total). This is an in-progress snapshot: downstream aggregate jobs are not yet
materialized, so it is not a final workflow fanout count. The pinned YAML model
originally counted 18 CI jobs before and 16 after, including both aggregate jobs. Current main adds the query-performance job, yielding 19 before and 17 after.
The hosted after measurement must wait for publication and a completed natural run. The
snapshot and model must not be conflated.
