# Contributing

See [CONTRIBUTING.md](https://github.com/intigraph/quipu/blob/main/CONTRIBUTING.md)
in the repository root for development setup and guidelines.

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

Quipu is organized as a single Rust crate with four core modules:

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
