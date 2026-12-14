# Checking repository boundaries

Quipu owns generic storage, query and validation. Its boundary row permits
no dependency on another stack repository. Tool-specific ingress, shapes,
queries and recipes belong in the ingress pack or the producer repository.

CI checks added lines and new file names under `src/`, `scripts/`, `queries/`,
`shapes/` and `docs/book/src/recipes/`. Existing lines remain grandfathered
until edited. Run the strict check from a full checkout with
`python3 ci/stack_boundary.py origin/main HEAD`. A finding exits 1.
CI passes `--advise` during calibration. Remove that flag to enforce.
Git errors and replay failures already fail CI. Run
`python3 ci/test_stack_boundary.py` to replay the original change from #1642.

## Updating the offline map

Use the governed boundary map's default dataset. Bind the prefix `map:`
to the deployment's ontology namespace and export the following rows.

```sparql
SELECT ?repo ?dep WHERE {
  ?repo map:stackBoundaryOwns ?owns
  OPTIONAL { map:repo_quipu map:stackMayDependOn ?dep }
} ORDER BY ?repo
```

In `stack-boundaries.json`, use distinct repository names after the
`repo_` prefix for `repositories` and bound dependency names for
`may_depend_on`. Review the projection with each map change. CI needs
no access to a live store. Keep proposed names without a map row in
`additional_names` until registered. Record alternate spellings and
command names under `aliases`. For a verified unrelated use, add an
exact path, lowercase token, case-sensitive literal and reason to
`allow`. Other matches on the same line still count.

## Calibration

The initial source, scripts, shapes and queries sweep classified 281
distinct file and tool pairs for the seven requested names. Of these,
76 warranted migration and 205 were acceptable uses (73% of flags).
The latter include graph seeds, fixtures and attribution. This is the
share of reviewed flags marked keep, not a rate for all lines or the
additional aliases. Review short command names and generic terms
before enforcement. The historical replay must fail in strict mode.
