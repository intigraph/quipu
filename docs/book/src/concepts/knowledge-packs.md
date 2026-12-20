# Knowledge Packs

> **Implementation status (2026-08-12):** ✅ **Built.** `src/pack.rs` —
> `Manifest`, `pack`, `pack_turtle`, `unpack`, `verify`, `content_hash` — with
> the `quipu pack` / `quipu pack --verify` / `quipu unpack` CLI, and the
> stored-query registry packs draw from (`src/store/queries.rs`).
> `--space <term-space>` on pack export is built too (2026-08-25). Still open:
> the design's retrieval-policy block (`quipu:defaultDataset` /
> `quipu:recommendsFloor`) — a pack today carries the graph's labels but not
> the fuller policy vocabulary. See `docs/design/knowledge-packs.md`.

By default, `quipu pack` creates a binary graph pack containing one graph's
current facts, plus the shapes, stored queries, and labels that make it usable,
in a single file you can version, hand to another agent or environment, verify,
and import. The artifact format *is* the database format — a pack is an
ordinary Quipu SQLite store with a one-row `pack_manifest` table describing
itself. For a whole-store backup including retractions and transaction
history, use [`quipu pack --full` and `quipu restore`](../reference/cli-sharing.md#quipu-pack---full--quipu-restore--whole-store-packs).

For publication in a git repository, **a pendant is the text share directory**
(named for the khipu's pendant cords, each a self-contained record hanging from
the primary cord; see [Pendants](../sharing/index.md#pendants-what-the-artifact-is-called)).
Legacy `.qpack` names still load. Keep the binary `.pendant.db` internal. A share
is the canonical, line-oriented interchange surface that makes review and
three-way history meaningful:

First [prepare the store's identifier-policy catalogue](../sharing/index.md#prepare-an-outward-share)
and load the shapes governing its data. These outward-share examples assume
both prerequisites are present in the selected store:

```bash
quipu share --output graph-share
quipu share --output project-share --group-id project-a --shapes project-shapes --turtle
```

Every share contains normative, sorted `export.nt` and `manifest.json`, and,
unless it was produced with `--no-shapes`, a non-empty `shapes.ttl`. By default all loaded shape sets are included; repeat
`--shapes` to select a subset. A store with no loaded shapes is refused unless
the producer deliberately requests a shapes-free bundle with `--no-shapes`.
The manifest records the stable store id,
transaction anchor, graph and shapes hashes, scope, and optional parent-share
hash. `--turtle` adds a derived `export.ttl` for people; it is not the graph
identity. Stored queries registered against the scope travel as a sealed
`queries.ttl` (select with `--queries`, omit with `--no-queries`) and install in
the receiver's registry under a pack namespace — see
[Stored queries](../reference/cli-sharing.md#stored-queries-queriesttl). The anchored transaction timestamp—not the wall clock—is used for
`created_at`, so exporting unchanged state with the same options is
byte-identical. Use `--parent-share sha256:...` when continuing a lineage.

Before any bundle is returned or its output directory is published, Quipu
evaluates every block-tier `InternalIdentifierPattern` present in the local
ROOT and named graphs against the exact graph, shapes, and optional Turtle bytes. A hit
refuses the entire share and leaves no partial directory. The gate never
rewrites a match: IRIs are entity identity, so replacing a private-looking IRI
would silently create a different graph. Warning-tier rules do not block.
Rules must be complete within one graph; statements split across graphs are
not combined into a rule. Duplicate rules are checked once. Catalogue location
does not change the selected share payload scope.

An empty block-tier catalogue refuses outward sharing: the CLI exits 2
(cannot verify), distinct from exit 1 for a matched identifier and exit 0 for
a checked, clean share. Load a catalogue before sharing outward. The explicit
`--destination internal` path remains available for internal transfers.

Remote callers can request the identical artifact without access to the server's
filesystem using `POST /share`. The response is
`{"manifest": {...}, "files": {"manifest.json": "...", "export.nt": "...", "shapes.ttl": "..."}}`;
`export.ttl` is also present when `turtle_view` is true. Request fields mirror the
CLI options: `scope`, `shapes`, `no_shapes`, `parent_share`, and `turtle_view`.
An optional `max_bytes` may lower the server's 8 MiB response cap. Every string in
`files` is the exact UTF-8 file content, so consumers reconstruct the directory
without reimplementing manifest canonicalization, hashes, or share IDs.

JSON-LD is deliberately not a share payload in v1. Quipu's JSON-LD endpoint is
an entity-oriented negotiated view, not a canonical RDF-dataset serializer;
adding it would create bytes whose ordering and identity contract are weaker
than the sorted N-Triples producer. `export.nt` remains normative and
`export.ttl` remains the optional human-readable derived view.

## What goes in a pack

- **Facts** — the current facts of the source graph, written through the
  ordinary transaction path so term ids are correct by construction (a raw row
  copy would carry the producer's private id assignment; a pack never does).
- **Shapes** — named explicitly with `--shapes`, since shapes are global and
  carry no graph linkage. The selection is recorded in the manifest.
- **Stored queries** — named with `--queries`, so a domain layer ships the
  competency questions that make it usable on arrival, not just its triples.
- **Labels** — the pack carries freshness, trust, policy and kind. The
  receiving store determines durability.
- **Vectors** (optional, `--with-vectors`) — embeddings re-keyed by IRI.
  Restricted to the built-in SQLite vector backend; a delegated or LanceDB
  backend cannot be enumerated, so the flag is refused rather than silently
  producing a pack with no vectors.
- **The manifest** — pack format, name, producer-declared semver, term space,
  content hash, creation time, source graph, producer identity, and row counts.

## Creating a pack

Omit the graph argument to pack the ROOT default graph, or explicitly use
`urn:quipu:graph:root`. The manifest records that IRI and defaults the name to
`root`. ROOT packs contain only current ROOT facts, excluding named graphs and
materialized inference graphs. `--with-vectors` carries embeddings for terms in
the pack. ROOT uses its own graph-label row, without borrowing labels from an
interned term with the same IRI. Verification and Turtle export use the same scope.
Unpacking defaults to ROOT for these packs; `--into <iri>` selects a named graph.

```bash
quipu pack --out root.pendant.db --with-vectors
```

```bash
quipu pack urn:example:graph --out domain.pendant.db --name "domain" --version 1.0.0
quipu pack urn:example:graph --out domain.pendant.db --shapes s --queries q --with-vectors
```

The output is a single clean file — the build goes through `VACUUM INTO`, so
no `-wal`/`-shm` siblings ride along beside the file you actually copy.

`--format turtle` emits an **interop bundle** instead: a directory of
`graph.ttl`, `shapes.ttl`, `queries.json`, and `manifest.json`, for consumers
that are not Quipu. It is export-only — nothing unpacks it — but it carries
the *same* content hash as the `.pendant.db` form, because the hash is computed
from canonical content, not from the emitted bytes.

## Unpacking

```bash
quipu unpack domain.pendant.db --into urn:local:domain --db my.db
```

`unpack` materializes the pack's facts into a local graph (defaulting to the
pack's own graph IRI) and installs its shapes and stored queries **through the
versioned write paths** — never an overwrite of registries the consumer
already has. The report states what arrived: facts, shapes, queries.

## Verification

```bash
quipu pack --verify domain.pendant.db
```

Verification recomputes the graph pack's SHA-256 content hash and compares
it to the manifest. The input includes sorted, deduplicated N-Triples,
packed shapes, stored queries and graph labels. Sorting makes the hash
independent of local term IDs. Explicitly selected pending fluent manifests
also contribute to the binary pack hash. Two packs with identical triples
can therefore hash differently. Optional vector bytes fall outside this
hash, so matching hashes do not establish identical embeddings.

This makes the hash the pack's citable version reference: pin it in an
environment, promote the same hash-verified file dev → staging → prod, roll
back by re-attaching the prior pack. Never re-pack between environments —
that creates a different artifact and defeats the hash as the promotion
identity. There are no signatures; verification is integrity, not provenance.

## Use cases

- **Shipping a distilled derived layer** — pack a curated or derived graph
  with its shapes and competency queries, and hand consumers a verifiable
  artifact instead of access to the producing store.
- **Small, portable subsets** — cut a wasm-sized slice of a larger graph for
  embedded or edge deployment, where a single self-describing file matters.
- **Environment promotion** — one artifact, one hash, attached identically in
  each environment.

## Built vs designed

Built: `quipu pack`, `quipu unpack`, `quipu pack --verify`, the Turtle interop
bundle, vector export on the SQLite backend, the stored-query registry, and
`--space <term-space>` on export — the pack is built in space 0 and shipped
through the same respace machinery as `quipu db respace`, so a consumer can
attach it as-is without an id collision (`.pendant.db` packs only; a Turtle
bundle carries IRIs, not term ids, so `--space` does not apply there).

Graph packs carry a whole layer. For incremental exchange, use
[`quipu share --since` and `quipu import delta`](../sharing/index.md#what-travels-facts-graphs-whole-repositories)
with a parent share. These commands operate on text shares.

The retrieval-policy block remains a design proposal. A store can already declare
an advisory default dataset and recommended floors locally
(`src/store/labels_advisory.rs`), but a pack does not carry those
declarations, and attaching a pack neither prints nor activates them.
The pack carries the source graph's labels. The receiving store applies its
own `[quipu.labels]` floors, which the pack cannot change.

## Related

- [CLI reference](../reference/cli.md) — the `quipu pack` / `quipu unpack`
  flags in full.
- `docs/design/knowledge-packs.md` — the full design, including the
  retrieval-policy vocabulary and the promotion workflow.
