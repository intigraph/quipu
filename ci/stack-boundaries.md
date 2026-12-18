# Checking repository boundaries

Quipu owns generic storage, query and validation. Its boundary row permits
no dependency on another stack repository. Tool-specific ingress, shapes,
queries and recipes belong in the ingress pack or the producer repository.

CI checks added lines and new file names under `src/`, `scripts/`, `queries/`,
`shapes/` and `docs/book/src/recipes/`. Existing lines remain grandfathered
until edited. The scan skips names and contents under `tests/` and `fixtures/`,
plus `tests.rs`, `*_test.rs`, `*_tests.rs`, `test_*.py`, `test-*.py` and
`*_test.ttl`. Comments and inline Rust `#[cfg(test)]` modules still count.
An additions-only patch can omit the enclosing module declaration.

CI runs synthetic tests with `python3 ci/test_stack_boundary.py`
and reads the policy from the Actions configuration variable
`STACK_BOUNDARY_POLICY`. Keep the inventory, exceptions and historical
replay cases in the external policy owner's CI.

## Supplying the policy

Export the reviewed boundary map as JSON in `STACK_BOUNDARY_POLICY`.
Use the same value for local checks and CI. For example, this synthetic
policy detects a client and its command alias.

```json
{
  "repositories": ["quipu", "example-tool"],
  "may_depend_on": [],
  "additional_names": [],
  "aliases": {"example-tool": ["xt"]},
  "whole_words": [],
  "allow": [
    {
      "path": "src/demo.rs",
      "token": "xt",
      "literal": "format-xt",
      "reason": "Quipu storage row permits this unrelated format"
    }
  ]
}
```

List registered names in `repositories` and permitted dependencies in
`may_depend_on`. Use `additional_names` for pending registrations.
Aliases follow their owner's permissions. Names match case-insensitively
inside identifiers unless listed in `whole_words` or at most two characters
long. Each exception requires an exact path, lowercase token, case-sensitive
literal and a reason citing the relevant map row. Use one entry per reviewed
literal, even when two citations share a path and token. Other matches on the same line still count.

## Enforcement and replay

Run `python3 ci/stack_boundary.py origin/main HEAD` for strict checks.
CI runs the same strict check against the event base, falling back to
`HEAD^` when the base is empty or all 40 digits are zero. Findings exit 1.
Missing policy exits 2.

To roll back to warnings, change only the scanner command in the
`Check repository boundaries` step of `.github/workflows/ci.yml` to
`python3 ci/stack_boundary.py --advise "$BASE" HEAD`. The tests still
run and findings warn with exit 0. Only in advisory mode can you remove
`STACK_BOUNDARY_POLICY` to skip the scan with a warning. Invalid JSON
and Git errors still fail.

The external policy owner should check the projection against the governed
map after each update and replay known violations from a full checkout
with `python3 ci/stack_boundary.py "$commit^" "$commit"`. Require exit 1
and the expected paths in the output. Line zero denotes a new filename,
including an empty or binary file.
