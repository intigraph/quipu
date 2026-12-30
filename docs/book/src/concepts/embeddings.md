# Embeddings and Semantic Search

Fresh CLI and server stores support keyword search without a model. The default
`[quipu.search] mode = "auto"` selects hybrid search for text queries when an
embedding provider or query embedding is available and the enabled keyword index
is complete. This includes lexical matches that have no vector, without requiring
a ranking override. With hybrid disabled or the keyword index unavailable, auto
uses semantic search when embeddings are available, and keyword otherwise.
Embedding-only requests use semantic search. Explicit modes never fall back.
`quipu doctor search` reports
provider readiness, keyword index completion, and remediation. Existing stores
need explicit `[quipu.search] keyword = true` opt-in and bounded keyword backfill
before keyword search can return results. Opening an existing unindexed store
with the setting omitted creates no keyword tables or write triggers.

Quipu answers two different kinds of question. **Lexical** retrieval (SPARQL,
`CONTAINS`, exact match) needs nothing but the fact log. **Semantic** retrieval
(`/context`, `quipu_hybrid_search`, `/search` with `mode: "semantic"`) needs vectors, and vectors need
an embedding provider. The release installer sets up a pinned default model, and
`quipu model install` does the same for other installations.
With a fresh unindexed local store,
plain-text `quipu_search` and `quipu_hybrid_search` instead return bounded lexical
matches. No Bobbin service or model download is required for that fallback.

Fallback responses report `retrieval.mode = "lexical"`, `status = "degraded"`,
the current embedding count, candidate ceiling and time budget. Partial indexes
can return `mode = "mixed"`: admitted vector hits plus unindexed lexical matches.
Lexical rows carry `evidence_mode = "lexical"` and have no cosine similarity.
Their `quipu-lexical-results/v1` contract is separate from semantic context
admission; semantic-only clients must treat an unsupported contract as UNKNOWN.
Explicit vector, mode, anchored and structured requests retain their own gates.
`quipu_search_nodes` and `quipu_search_facts` report lexical mode too. Literal
matching happens before the candidate limit, avoiding empty results caused by
sampling unrelated early records. Lexical work has a one-second ceiling, also
respecting a shorter existing request deadline; timeout remains an error, never
an empty successful answer. The response's candidate ceiling is not a claim of
complete corpus or embedding coverage.

Automatic embedding is enabled by default when a provider is configured.
The [release installer](../getting-started/installation.md#release-installer)
downloads the default model during installation unless you set
`QUIPU_INSTALL_MODEL=0`. It never opens your database. Quipu itself never
downloads a model when it opens a store or runs a search. If you skipped that
step, extracted an archive yourself or used Cargo, install the model with:

```bash
quipu model install --db graph.db
quipu doctor search --db graph.db
```

The command pins `sentence-transformers/all-MiniLM-L6-v2` at revision
`1110a243fdf4706b3f48f1d95db1a4f5529b4d41`, verifies the exact ONNX and tokenizer
SHA-256 digests, and publishes verified files atomically. The files occupy about
91 MB under `$XDG_DATA_HOME/quipu/models` (or `~/.local/share/quipu/models`;
Windows also supports `LOCALAPPDATA`).
An existing corrupt cache is refused and preserved. New CLI/server opens discover
the installed default when both explicit model paths are unset; explicit paths
remain authoritative. `auto_embed = false` disables automatic vector writes,
including with a discovered model, while explicit semantic queries still work.
The command needs a build with `remote`; inference needs `onnx` and its runtime.
A full build includes both features. Release archives whose `FEATURES.txt` lists
`bundled-onnx` include the CPU runtime. Older archives need an external one. See
[runtime and model by release](../getting-started/installation.md#runtime-and-model-by-release).

If `graph.db` already exists, `quipu model install` also prepares up to 1,024 ROOT
subjects in at most 32 passes of 32. The JSON `preparation` field reports
completion, embedded count, concurrent skips, and a resume cursor. The command
does not create a database when the selected path does not exist; it then
installs assets only. Preparation writes vectors into the existing store and
needs a loaded provider and an unattached SQLite store; without them the
command fails after installing the assets. Ordinary opens
do not download assets or prepare existing facts. Existing vectors remain intact.
For a larger store, continue with the reported cursor:

```bash
quipu model backfill --after <next_cursor> --batch-size 32 --db graph.db
```

Backfill visits at most the requested number of ROOT subjects per call, with
inference batches capped at 32. Resume using `--after` with `progress.next_cursor`
until `progress.complete` is true. Existing vectors are preserved. Concurrent
changes are skipped; restart from cursor zero to revisit skips and earlier new
subjects. This command supports unattached SQLite stores. Named-only vectors use
the separate graph backfill mechanism and retain the named-graph readiness gate.
 Without model and tokenizer paths,
lexical graph operations still work and the loader reports that semantic
indexing is unavailable. Set `auto_embed = false` to disable automatic vector
writes. This does not disable model initialization, explicit semantic queries,
or existing import identity resolution, which may also use the provider.

CLI commands that initialize automatic embedding refuse with a nonzero exit and
the canonical `no embedding provider configured` reason when `auto_embed = true`
is explicitly configured but neither a configured nor an installed model is available. This refusal happens
before writing facts. Use explicit `auto_embed = false` for graph-only writes;
the omitted default remains quiet, and pure graph reads continue to work
without initializing a provider.

## Writes and staged imports

Native CLI writes (`knot`, `ingest`, episodes) and server writes use the configured
provider. A share import indexes eligible, uniquely owned entities in its
**staging graph**. It does not adopt the graph into ROOT or turn on named-graph
semantic search. Explicit search scope and search policy still apply.

Import responses include `embedding.state`, candidate/indexed counts, the local
provider recipe when available, and an explanatory message. `ready` certifies
indexing for eligible staged entities; `partial` preserves entities already
owned by ROOT or another graph. `pending`, `unavailable`, `failed`, `disabled`,
`external`, and `quarantined` must not be described as searchable completion.
Vector-index inference uses bounded batches outside the server's global writer
lock. Existing import identity resolution remains a separate admission step;
this indexing status does not certify that step's lock latency.

A share may declare `manifest.embedding` with an ONNX basename,
`model_sha256`, `tokenizer_sha256` (lowercase SHA-256), and `dimension`. These
fields participate in the share identity. The native provider hashes its actual
files and validates the model output dimension. Import with an
available mismatched provider refuses **before staging**. Legacy shares without
this recipe remain importable; local indexing does not attest which model the
publisher intended. Re-importing with a real provider recomputes eligible
vectors instead of treating matching text as proof of model identity.

For the explicitly installed default model, the native loader also checks the
model and tokenizer buffers against the installation's compiled pins before
runtime initialization. A cache verification followed by a changed file is
refused. Ordinary commands still do not download model assets, and explicit
custom model paths keep their own recipe and the selected runtime bootstrap.

Existing graph data can still use the explicit startup `--embed-backfill` or
bounded `POST /embed_backfill_graph` operations when needed.

When the text builder itself changes, vectors that already exist can be stale
without any fact having changed. `POST /embed_refresh` re-embeds only those
whose stored text differs from the rebuilt text, or whose current entity keyword
document needs rebuilding. Both are refreshed for the selected entities, a bounded page per call with
a resumable cursor, and dry-run by default so the affected count can be read
before anything is written. See the REST reference for its body and response.

## Entity description text

Native entity text starts with a structured prefix:
`label | type: type labels | located in: location labels`. Missing fields are
omitted. Type and location labels are sorted and deduplicated. Compound
alphanumeric type names up to 128 characters keep their exact spelling and
include their component words, for example `LXCContainer (LXC Container)`.
This lets a search for `container` match the type.

Comments precede other literal values. When this prose exceeds 128 Unicode
characters, a nonblank label of at most 64 characters appears again at the
start of the description to give the name more weight. Location and type
fields follow that label when they fit within the same 64 characters.
The entire description,
including any repeated label, fits within 512 Unicode characters.

The description includes distinct `rdfs:comment` values from
its newest comment transaction, in stable lexical order, within that bound. Several comments
asserted together contribute evidence together. A later comment transaction
replaces that description cohort for embedding, even when older assertions
remain active; old transaction history is not concatenated into current text.
Graph scope, predicate exclusions and deferred stale-text checks still apply.

Current entity keyword documents use this same text builder, in each graph's
own scope. They supplement the full assertion index, which retains full literal
bodies, language/datatype metadata, and historical search. This allows a keyword
query to match a label, type, and one-hop location together. Keyword ranking gives
labels a BM25 weight of 16, types and locations 8, and prose 1. When the entity
document covers the query, current search uses it in preference to individual
plain assertion rows; full-body and literal metadata matches remain available. Entity writes rebuild
their current document; changes to referenced type/location labels require
refreshing the referring entities, just as vectors do. Startup and keyword index
initialization preserve existing assertion indexes without installing entity
tables or triggers. Only explicit bounded lexical backfill activates entity
documents, without requiring an embedding provider. Its first batch resets the
assertion cursor so completed older indexes are revisited in bounded ranges.
Schema, triggers, documents and progress for that batch commit together; a
failure rolls them back together. No search request builds an index.

Before this activation, stores remain compatible with binaries that predate
entity documents. After activation, those binaries can refuse the new derived
table during graph-fence inventory. Before downgrading, use the current binary's
`quipu search-index drop --kind keyword --db store.db` to remove the derived
keyword index and its triggers. Facts remain intact; rebuild the keyword index
with the chosen binary's bounded backfill command when needed.

A write can also change the text of a node that it does not name. When an
ontology declares a domain or range, a new edge adds a type to its subject or
target. Both the keyword document and the vector of that node are rebuilt with
the write. Earlier versions dropped the keyword document and could leave the
node without a vector, so search saw only its label.

Type text uses the type's display label when available, falling back to its IRI
local name. References through `runs_on` and `hosted_on` in the configured base
namespace add their object display labels as location text. Label reads retain
the entity text's graph scope and predicate exclusions. This is a single hop:
host comments, other properties and further location edges are not included.
Changing a referenced label does not automatically refresh its dependents;
existing vectors require a separately admitted bounded refresh.

This text-construction rule applies when a vector is created or refreshed. It
does not rewrite existing vectors or change search confidence thresholds.
Existing indexed text needs a separately admitted bounded refresh before it
can demonstrate this behavior; a source update alone is not search acceptance.

### Repair nodes that have only a label as text

Nodes damaged by an earlier version stay that way until something writes to
them. Count them first. This query only reads. It makes one pass over the
current-fact index and one key lookup per node, and it also counts nodes that
have no text of their own:

```sql
SELECT count(*) FROM
  (SELECT DISTINCT e, g FROM facts WHERE op = 1 AND valid_to IS NULL) n
WHERE NOT EXISTS (SELECT 1 FROM entity_lexical_documents d
                  WHERE d.entity_id = n.e AND d.graph_id = n.g);
```

To repair a node, send one of its current facts again with `/knot`, to the same
graph. An unchanged `/set` writes nothing, so it does not repair. Each node costs:

- reads: the node's own text facts, with one seek per predicate and per distinct
  value, plus the labels of its types and locations;
- writes: one transaction row, at most one fact row, one keyword document with
  its key row, and one vector if the vector is missing or stale;
- one embedding, if a vector is written.

One request can carry many nodes and then writes one transaction row for all of
them. Keep requests small, because the index rows are written under the writer
lock. `POST /embed_refresh` repairs only nodes that still have a vector.
`POST /embed_backfill` adds missing vectors but embeds every ROOT entity again,
and it does not rebuild keyword documents.

## Browser explorer boundary

The explorer uses its separate JavaScript ONNX adapter and self-hosted model
assets. It loads the runtime on the first semantic query and rebuilds its
in-memory vectors when the ROOT label/comment snapshot changes. It does not
copy staged named graphs into that index. Native import readiness does not
certify browser indexing or browser model-byte identity; the current browser
adapter does not validate `manifest.embedding` against its JavaScript model.
A loaded pendant alone must not be presented as browser semantic readiness.

## Configuring a provider

Two things are required, and having one without the other is the common
failure:

1. **The runtime.** Build with `--features bundled-onnx` to include the CPU
   runtime, or with `--features onnx` to load an external one. Neither supplies
   a model, so a build with the feature on is not yet a build that can embed.
2. **A model on disk.** The installed default needs no configuration. For a
   custom model, set the paths to it in `.bobbin/config.toml`:

```toml
[quipu.embedding]
auto_embed = true
model_path = "models/all-MiniLM-L6-v2/onnx/model.onnx"
tokenizer_path = "models/all-MiniLM-L6-v2/tokenizer.json"
dimension = 384
```

Custom model files are fetched separately (for example from the
`sentence-transformers/all-MiniLM-L6-v2` repository on Hugging Face). Sandboxed
environments may not have network access to a model host, in which case the
files have to be provisioned into the image or volume ahead of time.

`dimension` must match the model. For a custom model, set both `model_path`
and `tokenizer_path`. Setting only one is a partial configuration and an
error, as is an invalid one. Omitting both uses the installed default model
if one is installed (see above). Otherwise it produces a visible
unavailable status. The same setup is used by native CLI loaders and
the server.

## Telling whether it worked

Three signals, in the order you will meet them.

**At startup**, a loaded provider announces itself:

```text
embedding provider ready (dim=384, auto_embed=true)
```

**`--embed-backfill` is fatal when it cannot run.** The flag is an explicit
request for a capability, so a server that cannot honour it exits non-zero
rather than starting up without it. The error names the configuration it
needs. Drop the flag if you deliberately want to serve without embeddings.

**Every retrieval response carries its own status.** `/context` and
`quipu_unified_search` report it inside `summary`; `quipu_hybrid_search` puts
the same `embeddings` object at the top level beside its `results`:

```json
{
  "entities": [],
  "summary": {
    "total_entities": 0,
    "direct_hits": 0,
    "embeddings": { "configured": false, "embedded_entities": 0 }
  }
}
```

Read it as:

| `configured` | `embedded_entities` | Meaning |
|--------------|---------------------|---------|
| `false` | `0` | No provider. Configure `[quipu.embedding]`. |
| `true` | `0` | Check for a counting error or an empty index before backfilling. |
| `true` | `> 0` | The store has embeddings. Coverage of this query's scope is unknown. |

Entities written before the provider loaded may still lack embeddings.
Check the retrieval mode and graph scope before interpreting an empty
result. Even a positive count cannot establish that every eligible entity
was searched.

## What degrades without a provider

Only the semantic half. Everything lexical keeps working:

- **Works:** SPARQL (including exact-match grounding), `/query`, `/knot`,
  `/context` text search, link expansion, SHACL, the reasoner.
- **Empty or refused:** vector similarity in `/search` and
  `quipu_hybrid_search`, the `Semantic` relevance hits inside `/context`.

What a request without a provider gets depends on whether it is eligible for
the lexical fallback described at the top of this page:

- **Eligible plain text.** A `query` string with none of `embedding`,
  `anchor`, `structured_query`, `filters` or `mode` set, sent to
  `quipu_search` or `quipu_hybrid_search`. With no provider, or no stored
  vectors, it returns bounded lexical matches marked
  `retrieval.mode = "lexical"`, `status = "degraded"`. The fallback uses the
  keyword index when ready and an unindexed lexical scan otherwise.
- **Explicit requests.** A request that sets any of those fields keeps its
  own gate. A semantic request that needs a query embedding fails with an
  error naming the missing configuration, rather than an empty result set.

You can also bypass the provider entirely by passing a pre-computed
`embedding` array.

The embedding count in a degraded response is the current inventory only. A
positive count does not certify that every entity is embedded or that a
"no match" is complete.
