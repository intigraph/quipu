# Standard share artifacts

Status: implementation boundary for `aegis-iv3df7.5`.

Quipu has one portable graph artifact: a **share**. A repository `.pendant` is a
share packaged for release, not a SQLite database. SQLite may be constructed as
an internal cache after verification, but it is never a published interchange
format. Bobbin indexes remain separate binary artifacts.

## Repository content selection

Repository shares are built from the repository checkout, not from a live
homelab database. The release job runs Bobbin's normal knowledge-enabled index
path with `quipu_push_chunks = true` and no remote endpoint, producing the same
replaceable `bobbin-chunks:{repo}` snapshot in an embedded Quipu store. It then
loads the repository's shipped shapes and adds the repository, governing
Directive, and release WorkItem context before sharing.

Bobbin publishes that snapshot into ROOT: its snapshot key is provenance and
replacement identity, not a named graph or `group_id`. Therefore the Quipu
release uses the checked-in
[`queries/repository-share-quipu.rq`](../../queries/repository-share-quipu.rq)
CONSTRUCT selector. The query explicitly permits Bobbin's structural predicates
for Quipu code/document IRIs and unions the repository context nodes. It must
not select every outgoing ROOT fact: other producers enrich the same subjects
with private operational references, and a public share must neither leak those
facts nor depend on the homelab store.

## Wire form and identity

A full share requires `manifest.json`, `export.nt` and `shapes.ttl`.
[Transport](../../src/share_transport.rs) reads the JSON manifest. Optional
members include `queries.ttl`, `alignments.ttl` and the competency pair
`competency.toml` and `commands.ttl`. The producer also writes a derived
`manifest.ttl` and can render `export.ttl` with `--turtle`. Neither view
supplies import data or determines identity.

[Share creation](../../src/share.rs) uses two distinct hashes.

- For a new RDFC-1.0 share, canonicalize the graph, sort the N-Triples
  lines and append LF to each line. The empty graph has zero bytes.
  `graph_hash` covers those bytes. `shapes_hash` covers the exact shape
  text. Optional source files have their own checksums.
- To compute `share_id`, serialize the typed manifest through
  `serde_json::Value`, remove `share_id` and `attestation`, and hash the
  compact JSON without a trailing LF. The written JSON includes the ID
  and ends in LF. Both identities use `sha256:` plus lowercase hex.
  Changing the scope or parent can change the share ID while leaving the
  graph hash unchanged. Repacking the same files does not change either.

The original proposal for a canonical N-Quads dataset and a Turtle manifest
identified by a URN remains an interoperability goal.

## Stored queries (`queries.ttl`)

Status: implemented on the current `export.nt` artifact (aegis-fxpbys.2).

A pendant carries its competency questions: every selected stored query (the
registry `quipu_ask` reads) is described as RDF in `queries.ttl`. Like
`shapes.ttl` it is source text, so its exact UTF-8 bytes are checksummed
(`queries_hash`, and a third `dcat:Distribution` in `manifest.ttl`) and that
checksum takes part in the share identifier. Changing one query's text changes
the share id; a share with no queries omits the member and the field, so its
manifest is byte-identical to one produced before the member existed.

Vocabulary, under the Quipu namespace and governed by
`shapes/stored-queries.ttl` (closed shapes, compiled into the implementation):
`quipu:StoredQuery` with `quipu:queryName`, `quipu:sparqlTemplate`,
`quipu:queryForm` (`SELECT`/`CONSTRUCT`/`ASK`/`DESCRIBE`), `dct:description` and
`quipu:targetsClass` (every constant `rdf:type` object in the template's
patterns); each `{placeholder}` is a `quipu:QueryParameter` blank node with
`quipu:parameterName`, `quipu:parameterIndex`, `quipu:parameterKind`
(`iri`/`text`/`int`), `quipu:required`, optional `quipu:defaultValue` and
`dct:description`. SHACL's `sh:select` was not reused: SHACL pre-binds `$this`
variables, whereas a stored query substitutes `{placeholders}`, and borrowing
the term would mislead SHACL tooling about how to execute it.

**Selection.** A query is *registered against* the shared graph when
`quipu_ask` would answer it from that graph: an unscoped query belongs to a ROOT
share and its group and CONSTRUCT slices; a dataset-scoped query belongs to a
graph share whose graph is a member of that dataset. An explicit `--queries`
list replaces the default. The dataset IRI is producer-local and is dropped.

**Safety.** A carried query is data. The form is decided by parsing the
template with the crate's SPARQL parser, at share time and at import; a SPARQL
Update is refused at both ends. The importer also re-derives the declared form
and targets and refuses a mismatch, and refuses any triple that is not part of a
query description, so the member cannot carry graph data around the import
quarantine. Import evaluates nothing.

**Import.** Queries install as `<namespace>/<name>`; the namespace defaults to
one derived from the producer's store identity, so successive shares of a pack
share names. An existing local query is never overwritten silently: a differing
definition is reported as a collision, and a query the share no longer carries
as stale, unless the importer explicitly asks to replace, which replaces and
closes (never deletes). A query targeting a class the receiver's loaded shapes
do not sanction adds the `query_off_vocabulary` blocker, the same unknown-type
quarantine the triples use; a quarantined pack installs none of its queries.

**Deltas** carry the resulting share's complete `queries.ttl` beside its shapes,
sealed by the result manifest, so adding, replacing or removing a query needs no
query-level diff syntax.

## Import by reference

`quipu import <share-dir|archive|URL>` reads the full share and stages
validated content separately from ROOT. HTTP(S) requires the `remote`
feature. URLs and archives default to a transient in-memory store. A local
directory uses the configured database. Pass `--db <path>` explicitly to
retain staging from an archive or URL and use local shapes and trust
bindings. Promotion is a separate `quipu import promote <share-id>` step
against that database. An embedded attestation cannot register its signer.

### Proposed graph discovery

The original graph URL proposal uses the
[SPARQL 1.1 Graph Store HTTP Protocol](https://www.w3.org/TR/sparql11-http-rdf-update/)
and HTTP content negotiation: a manifest distribution may identify a graph with
`dcat:accessURL`, and the importer GETs an RDF representation from that graph
resource. Graph Store Protocol is not stretched into a multi-file packaging
protocol. An LDP container may advertise directory members, but LDP is optional
discovery rather than a required import dependency: GitHub release assets and
ordinary static hosts do not expose LDP containers, while the manifest already
provides a closed, checksum-bound inventory.

## Delta shares

Create a full parent, change the source graph, then export against that
parent. Use fresh output directories.

```sh
quipu share --graph urn:example:catalog --output parent
# After editing the catalog in the same store
quipu share --graph urn:example:catalog --since parent --output delta
quipu import delta parent delta
```

`--since` reads a verifiable full share reference. A bare share ID cannot
supply the parent graph. `--parent-share` declares lineage only.
[Delta creation](../../src/share_delta.rs) compares sets of N-Triples
lines and writes `delta.ru` in the restricted change-set format. Equal
graphs produce an empty update. The JSON manifest binds `parent_share`,
`parent_graph_hash`, the exact update bytes via `delta_hash`, the result
manifest and file names. `delta_id` hashes the manifest with that ID omitted.

[CLI import](../../src/cli_pack.rs) takes one local full parent and one
local delta directory. It verifies the parent and update, materializes and
checks the result, then imports into memory. Automatic ancestor resolution
and persistent application of a chain remain design goals.

LD Patch is not the primary delta syntax: it is a W3C Note rather than the
SPARQL standard Quipu already parses, and its path expressions add an unrelated
execution model. Jena RDF Patch is useful implementation prior art but is not a
W3C interchange standard. Both may be accepted later through media-type
negotiation without changing the manifest or lineage model.

## WASM and interoperability gates

The proposed interoperability target requires native and WASM to use the same parser, canonicalizer, verifier, manifest model,
and delta applier. WASM fetches through the host-provided `fetch` capability and
owns an in-memory store; it never receives SQLite bytes. URL policy and size
limits are supplied explicitly by the host so browser and server behavior cannot
silently diverge.

The feature is not complete until these independent checks pass:

- the official RDFC-1.0 test suite agrees with Quipu's canonical N-Quads and
  digest, including blank-node datasets;
- Apache Jena parses the Turtle/JSON-LD PROV-O + DCAT manifest and independently
  applies `delta.ru`, producing Quipu's declared result digest;
- a Graph Store Protocol test server serves a distribution under negotiated
  N-Quads, and Quipu imports it without bundle-specific server behavior;
- an ordinary static directory and a GitHub-style tar asset import to identical
  in-memory datasets, while checksum, traversal, oversize, cycle, and wrong-parent
  fixtures fail before mutation; and
- native and WASM materialize the same full-plus-delta golden chain and emit the
  same resulting RDFC digest.

## Reconstruction completeness (aegis-9f899e)

The sections above settle the **form**: a `.pendant` is a text share, not a SQLite
blob. This section settles the **content**, and it is a widening: the share
described above carries CURRENT FACTS ONLY, which is not enough to reconstruct
the store it came from.

### The gap, measured

Three ordinary commands — `knot`, `retract`, `knot` — leave a store holding 5
`facts` rows across 3 transactions and 2 entities. `quipu share` of that store
emits **3 triples, 1 entity, 0 transactions**. `export_rdf_subset` calls
`current_facts_in_graph` and serializes `(e, a, v)`; the rest of each row — `g`,
`tx`, `valid_from`, `valid_to`, `op`, `retracted_tx` — and the whole
`transactions` table stop at the boundary.

Three questions the share cannot answer, and the first is why this matters:

1. **Was there ever a `bob`?** No. A retracted entity leaves no trace at all, so
   the share is not merely a lossy view — it is one whose loss falls exactly on
   what somebody decided to remove.
2. **When did `alice` become `principal`?** Unknowable. Both values are current
   (legal multi-value RDF), so the share cannot even order them.
3. **Who wrote any of it?** `transactions` carries timestamp/actor/source per
   transaction and none of it appears.

### Lossless with respect to a DECLARED set

"Losslessly reconstructs the store" cannot mean *every table*, so the manifest
names the set it carries. A consumer then reads what was excluded instead of
inferring it, and adding a table later is a visible format change.

The declared set is not a convenience. For the excluded group below it is a
security requirement, and the manifest saying so is what stops a later
contributor "completing" the format.

| Group | Tables | Disposition |
|---|---|---|
| Content | `facts` (whole row), `transactions`, `terms`, `graphs`, `shapes`, `ontologies`, `queries`, `query_params`, `datasets`, `dataset_members`, `forks`, `proposals`, `term_spaces`, `schema_terms` | serialized |
| Derived | `vectors` | regenerated under a pinned model, never serialized |
| Log | `events` | serialized; `consumers` and `subscriptions` excluded |
| **Excluded** | `attestation_bindings`, `attestation_nonces`, `frozen_packs.path`, `snapshot_uploads`, `snapshot_upload_parts` | never carried |

This table lists the original groups for text reconstruction. The current exclusion inventory
(`share_completeness_tests.rs`) is wider. It also never carries client
changeset grants and master receipts, standalone mini identity and its
proposal-graph write scope, search graph membership and vector cache state, or
participant commit journals, intents and member migration boundaries. Each of
these is either authority or local derived state, and a reconstructed copy
must not inherit it.

For internal backups, use `quipu pack --full --destination internal --out backup.db`
or add `--format text` and give a directory as the output. Binary backups
retain vectors. Text reconstruction omits them and needs a reproducible
embedding recipe to regenerate them. Use `quipu restore` to replace a
store from a full pack. [Graph packs](knowledge-packs.md) and ordinary
shares transfer current facts.

### Why the excluded group is excluded

**`attestation_bindings` is a trust registry, and carrying it would undo
`aegis-tadzdf` by the back door.** It records which producer sessions *this*
store was told to trust. `share_attestation.rs` consults it first and says why in
its own comment: *"A share that carries a binding does NOT get it registered; if
it did, `attested` would mean 'came with a self-signed claim' and a whole-bundle
substitution would swap the key along with the data and still go green … quipu
never self-registers."*

So the format already refuses to let a bundle carry trust in through the front
door. A "lossless" pack that serialized this table would carry it in through the
back one — the same escalation, arriving labelled as completeness. Two rules each
correct alone and wrong together; neither document anticipated the other.

**`attestation_nonces` is replay state and is wrong in both directions.** Carry
spent nonces and a legitimate re-import is refused as a replay; omit them
silently and a replay the origin had already spent is accepted on the copy.
Excluding it deliberately, and saying so, is the only honest option.

`frozen_packs.path` is a producer-local filesystem path; carried verbatim it
points the reconstruction at files that do not exist. `consumers` is a *reader's*
cursor and `subscriptions` holds webhook URLs — reconstructing either would
resume someone else's position or aim a new store at another store's endpoints.

### Store identity

The original design proposed minting a new store ID and using
`parent_share` for lineage. The [current inventory](../../src/share_completeness.rs)
includes `store_identity` as content. Both [restore paths](../../src/pack_restore.rs)
adopt the destination with a fresh log epoch. A follower cannot reuse its
old epoch-bound cursor after restore. Share ancestry and replication
continuity are separate checks.

### Size

Sizes are the measured ones, and they are why the format is text-and-diffable
rather than a single artifact re-added nightly: a lossless text pack is large on
first import and its nightly cost is the git **delta**, not the whole file. The
LFS decision is therefore made against a measured night-2-minus-night-1 diff, not
against the full size. Vectors are excluded from that calculation entirely — they
are regenerated, which is also why the pinned embedding model and config are part
of the declared set rather than an implementation detail.
