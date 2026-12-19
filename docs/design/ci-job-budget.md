# CI job budget candidate

> **Historical (checked against `main`, 2026-12-19).** The 19 → 17 job counts
> below describe the pinned workflow when this candidate was written. They are
> no longer the current topology. `.github/workflows/ci.yml` now starts with a
> `classify` job that reads the change-class map in `ci/change-classes.yml`.
> A pull request or merge-group run executes only the jobs its class requires;
> push to `main`, the nightly schedule and manual dispatch classify `full` and
> run every mapped job. Required status names that a class bypasses report
> through `*-bypass` twin jobs. `Release correctness` gates every mapped job
> with `scripts/ci/change-class.py gate`, so a failed classifier or a failed
> required job refuses. `Extended correctness` runs only on schedule or
> dispatch. Conformance is no longer a standalone path-filtered PR workflow:
> `ci.yml` calls `conformance.yml` as a reusable workflow when the class sets
> `ci_conformance`, and expensive re-derivation runs only on schedule or
> dispatch. Because the job set now depends on the change class, there is no
> single per-PR job count; read the class map for the current fan-out. The text
> below is kept unchanged as the evidence for the original candidate.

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
