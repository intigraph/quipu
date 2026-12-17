# Deployment skip prefix proof

`deploy-skip-prefixes.json` is the single prefix list for deployment consumers.
It currently names only `benchmark/census/agent/`. A passing proof does not
activate skipping: the deployment consumer must separately adopt the merged list
and retain its immutable base/target input census and fail-to-deploy behavior.

Run `just deploy-skip test` and `just deploy-skip check`. CI runs both on every
pull request and main push, including commits that change only source. Release
correctness requires this job to succeed. This prevents an earlier source commit
from introducing a file dependency that a later data-only commit would hide.

The checker inventories tracked `src/`, `build/`, `build.rs` and `Cargo.toml`
inputs. It conservatively rejects even comments mentioning the listed directory's
root and requires a real include macro as a positive control. Missing inventory,
nonregular source, malformed paths and missing prefix contents refuse proof.
This is a literal-reference proof, not a general analysis of computed filesystem
access; deployment must continue refusing unknown inputs.

`docs/` is deliberately absent: current build/source inputs reference it.
Runtime source, shapes and Cargo/build metadata cannot be prefix entries.
New prefixes require the same standing proof before consumer adoption; there is
no second deployment-maintained prefix list to drift from this one.

## Deploy-skip prefix census

The **Deploy-skip prefix census** is a separate standing check for the
directories a deployment consumer may want to skip without rebuilding:
`docs/design/`, `docs/book/` and `tests/`. It runs as the step named
`Deploy-skip prefix census` in the `Deployment skip prefix proof` job of
`.github/workflows/ci.yml` (job id `ci:deploy-skip-proof`, required by Release
correctness), right after its self-test step. Run it locally with
`just deploy-skip census` and `just deploy-skip census-test`.

`scripts/deploy-skip-census.py` fails when anything that ships in a binary
resolves under one of those prefixes:

- an `include_str!`, `include_bytes!` or `include!` argument, including
  `concat!(env!("CARGO_MANIFEST_DIR"), ...)`, anywhere in the module tree of
  the `[lib]` or a `[[bin]]` target, following `mod` and `#[path]`
  declarations;
- a `#[path]` module file of those targets;
- `build.rs` and its modules: an include argument, or any string literal that
  names a `docs/` or `tests/` root at all, because a build script can join
  paths;
- `Cargo.toml`: `package.build`, `[lib]` and `[[bin]]` paths, package
  `include` and `exclude` entries, and every `path = ...` value in any other
  table, including `[patch.*]` and `[replace]`. Shipping path crates of
  `[dependencies]`, `[build-dependencies]` (including target-specific tables),
  `[patch.*]` and `[replace]` are censused recursively;
- `[patch]` path entries in the repository's `.cargo/config.toml`.

Code under `#[cfg(test)]` or `#[cfg(all(test, ...))]`, `[dev-dependencies]` and
Cargo `[[test]]`, `[[bench]]` and `[[example]]` targets never ship, so
integration tests under `tests/` and unit tests that embed `tests/fixtures/`
stay allowed. Comments and ordinary runtime strings that mention a design
document are not embeds. An include argument the census cannot resolve, a
module file it cannot find, a path escaping the repository, or a run that finds
no include macro at all fails closed.

The self-test (`scripts/test-deploy-skip-census.py`) is the negative control:
it copies the repository's real build inputs to a temporary directory, plants
`include_str!("../docs/design/x.md")` into `src/lib.rs`, and proves the census
exits nonzero. It also plants each other reference kind in a fixture crate.
Like the prefix proof above, this is a literal census, not an analysis of
runtime filesystem access.

The census proves that ordinary source cannot accidentally embed or build from
those prefixes. It is not a sandbox against deliberately obfuscated Rust:
renaming a builtin include macro through `use`, for example, is a non-goal.
