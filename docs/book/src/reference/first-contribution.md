# Your first contribution

This page is for someone outside the project who wants to land a first change in
[intigraph/quipu](https://github.com/intigraph/quipu). It gives the steps, one
piece of starter work, and what the project does not yet provide. The rules are in
[CONTRIBUTING.md](https://github.com/intigraph/quipu/blob/main/CONTRIBUTING.md).

## From fork to pull request

1. **Say what you plan to do.** Open a
   [discussion](https://github.com/intigraph/quipu/discussions) or an
   [issue](https://github.com/intigraph/quipu/issues) before any change to
   behavior. The [docs map](../docs-map.md) lists the design notes; check whether
   one already covers your idea.
2. **Fork the repository and make a branch.** You need Git, a Rust toolchain,
   Python 3, [just](https://github.com/casey/just) and
   [pre-commit](https://pre-commit.com/). Docs also need Node.js, `mdbook` and
   `mdbook-mermaid`. Run `just setup` once.
3. **Make one focused change.** New behavior needs a test. A change that users can
   see needs an update under `docs/book/src/`.
4. **Run the checks for your change:**

   | Change | Run |
   |---|---|
   | Documentation only | `pre-commit run --files <changed files>` and `just docs check` |
   | Code, or a mix | `just check`, `just test` and `just lint` |

5. **Open a pull request against `main`.** Title it `type(scope): description`, for
   example `docs(recipes): load Overture places`. Leave `CHANGELOG.md` alone; it
   is generated. A maintainer reviews the change, and CI must pass.

`AGENTS.md` tells agents to push straight to `main`. That applies to maintainers'
own agents. If you use a coding agent, tell it to work on your fork.

## Starter work: load a small Overture extract

[Overture Maps](https://docs.overturemaps.org/) publishes open map data as
GeoParquet. Quipu has no recipe for it. The goal is a page under
`docs/book/src/recipes/` that loads the places and divisions of one city, with
measured results. It needs no change to Quipu's code.

1. Use [DuckDB](https://docs.overturemaps.org/getting-data/duckdb/) to select a
   small bounding box from one release and write N-Triples. Give each feature a
   type, a label, and its geometry as a `geo:wktLiteral`. Build each IRI from the
   feature's Overture `id`.
2. Load the file into one named graph per release:

   ```bash
   quipu ingest places.nt --db overture.db \
     --graph urn:example:overture:2026-12-16.0 \
     --timestamp 2026-12-16T00:00:00Z \
     --declare-count "$(wc -l < places.nt)" \
     --declare-sha256 "$(sha256sum places.nt | cut -d' ' -f1)"
   ```

3. Count what arrived, and compare it with DuckDB's count:

   ```bash
   quipu read 'SELECT (COUNT(?s) AS ?n) FROM <urn:example:overture:2026-12-16.0>
     WHERE { ?s a <https://example.org/overture/Place> }' --db overture.db
   ```

4. Record the release, bounding box, triple count, load time, database size, Quipu
   version and machine.

These steps were tried with Quipu 0.19.28 on 6,387 places from the 2026-12-16.0
release (19,161 triples). The counts matched and the geometry kept its datatype.
Divisions and a whole city have not been tried.

Two limits to know first:

- **Quipu has no spatial functions or index.** A query that uses
  `geof:sfWithin` fails with `unsupported FILTER function`. Work out "which
  division is this place in" in DuckDB and load the answer as ordinary triples.
- **Licenses differ by theme.** Divisions are ODbL; places carry several licenses
  by source. Read Overture's
  [attribution page](https://docs.overturemaps.org/attribution/), and commit the
  script and the numbers, not the extracted data.

A good second step is to load the next monthly release into its own graph and
report which IDs were added, removed or changed.

## Not starter work: groups for read grants

A [read grant](scoped-reads.md) names one exact principal. Adding group
membership may look like a small change, but Quipu
[has no users, groups or roles](../concepts/security-and-access.md#limiting-what-an-agent-can-read)
and leaves them to an external system. Please don't start a pull request for this.
To limit what an agent can read, give it a store that holds only what it needs.

## What is still missing

As of 2026-12-24, a first-time contributor will run into these gaps:

- `CONTRIBUTING.md` does not describe the fork and pull request steps, or how to
  propose a change. It does not link the design notes or list Rust as a
  prerequisite.
- Its section on re-deriving conformance ledgers is out of date. CI no longer has
  the check it names, and the workflow it runs now needs a release tag. Skip that
  chore; the
  [benchmark README](https://github.com/intigraph/quipu/blob/main/benchmark/public/README.md)
  describes the current process.
- The `good first issue` and `help wanted` labels exist, but no open issue has
  either.
- There are no issue templates, no code of conduct, and no security policy that
  says how to report a vulnerability in private.
