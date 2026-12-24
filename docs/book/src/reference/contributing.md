# Contributing

See [CONTRIBUTING.md](https://github.com/intigraph/quipu/blob/main/CONTRIBUTING.md)
in the repository root for development setup and guidelines. If this is your first
change, start with [Your first contribution](first-contribution.md).

## Quick Start

```bash
git clone https://github.com/intigraph/quipu
cd quipu
just setup    # Install pre-commit hooks
just check    # Run all quality checks
just test     # Run tests
just lint     # Run clippy
```

## Architecture

The root Cargo package `quipu-ai` builds the `quipu` library and several
binary targets, including `quipu`, `quipu-server` and `quipu-docgen`.
Four other packages have their own manifests:

- `bindings/python/` builds the Python binding (`quipu-kg`).
- `crates/quipu-signing/` provides signing primitives (`quipu-signing`).
- `wasm/explorer/` builds the book's browser explorer (`quipu-wasm-explorer`).
- `wasm/harness/` builds the browser test harness (`quipu-wasm-harness`).

Four central modules of the core library are:

- `store` -- SQLite-backed EAVT fact log
- `rdf` -- RDF data model bridge (oxrdf)
- `sparql` -- SPARQL query evaluator (spargebra)
- `types` -- shared data structures

## Python binding release versions

The release proposal runs `scripts/sync-python-binding.py` after the core version
bump. It edits the binding manifest and only the local `quipu-ai` and `quipu-kg`
versions in `bindings/python/Cargo.lock`, without invoking Cargo resolution.
Registry pins and dependency lists belong in separate content commits.
Run `just ci binding-sync` for generated-release and dependency-drift controls.
