# CLI Commands

The `quipu` binary provides a command-line interface for all operations.
The [CLI Command Index](cli-commands.md) lists every command path with its
exact syntax, generated from the parser's catalogue.

## Global Flags

| Flag | Description |
|------|-------------|
| `--db <path>` | Store database path (default: `.bobbin/quipu/quipu.db`) |

## Help and usage errors

`quipu --help` (or `-h`) and command help exit before reading configuration,
credentials or input files, opening a database, or starting a network client.
Nested commands support the same flags and `help` prefix:

```bash
quipu shapes --help
quipu shapes load -h
quipu help shapes remove
quipu import review notify --help
```

Unknown commands, subcommands and `--` options exit with a nonzero usage result
before opening a store. A single-dash token other than `-h` is an operand, not
an option, so `knot -data.ttl` names a file. Option values are consumed
literally: for example, `stats --db --help` names a database file called
`--help`; use `stats --help --db some.db` to request help with an explicit path.
Options use separate tokens (`--db my.db`); only `quipu mcp` also accepts
`--db=PATH`.

`report` scans the whole argument list to select its mode. It
switches to public mode whenever any argument is `--public`, even one consumed
as another option's value, so `report --db --public` is public mode and then
refuses `--db`.

Store commands operate on the **local** database selected by `--db` or
configuration (default `.bobbin/quipu/quipu.db`), not on the running HTTP service.
There is no `--remote` option. `import` can fetch a share URL and
`read --federation` uses configured remotes. `mcp` starts the installed local
stdio companion. Git transport and hook management have their own local file
or configuration effects during normal operation; their help remains pure.

## Build identity

`quipu --version` (also `-V` or `version`) reports build identity without loading
configuration or opening a database:

```text
quipu <version>
git_sha: <build-commit>
git_dirty: <true-or-false>
```

The first line retains the version-only format for existing parsers. The second
line identifies the source commit, or `unknown` when built without Git metadata.
The third reports the build-time working-tree dirty flag. `quipu-server --version`
(and `-V`) exposes the same fields with a `quipu-server` first-line prefix.
Compare known build commits to detect differences between releases; equal version
strings alone do not establish that two binaries contain the same code.

## Commands

### Commands described on other pages

Every other command has its own section below or in
[sharing, import and legacy packs](cli-sharing.md). Options named here are the
ones the linked page leaves out.

| Command | Purpose | Page |
|---------|---------|------|
| `competency` | Check a pendant's competency questions without a store | [Competency questions](competency.md) |
| `store` | Create a store, report or adopt its ownership, restore a copy | [Per-graph stores](../recipes/per-graph-stores.md), [ownership](cli-sharing.md#store-ownership-after-a-database-copy) |
| `version` | Print the build identity, like `--version` | [Build identity](#build-identity) |
| `install-alias` | Install the `qp` alias; `--bin-dir <dir>` defaults to the directory of the running binary | [Installation](../getting-started/installation.md) |
| `rule-query` | Answer a typed request with its supporting facts | [Rule answers](../concepts/rule-answers.md) |
| `explain` | Trace how one fact was derived; `--depth <N>` defaults to 5 (`owl` feature) | [Reasoner](reasoner.md) |
| `databook` | Export or import one graph as a DataBook; `--id <IRI>` defaults to a hash of the exported data | [DataBooks](databooks.md) |
| `prime` | Print the agent primer and a summary of the store | [Agent primer](../getting-started/agent-primer.md) |
| `search-index` | Report, fill or drop a derived text index | [Substring search](substring-search.md) |
| `compose` | Compose packs into one store or one repository; `--actor <id>` is recorded as provenance | [Pack composition](../concepts/pack-composition.md) |
| `changes` | Page through the change feed | [Change feed](../architecture/change-feed.md) |
| `follow` | Keep this database a read-only follower of a primary | [Configuration](../getting-started/configuration.md#keeping-a-follower-current-quipu-follow) |
| `asof-rdf` | Convert a retained cut to RDF chunks offline | [As-of RDF chunks](../recipes/asof-rdf-chunks.md) |
| `acquire` | Copy a bounded scope for a local working store | [Acquisition](acquisition.md) |
| `align` | Propose, decide, apply or export identity mappings | [Alignment](../sharing/align.md); `--set-id <id>` defaults to `urn:quipu:align:cli` |
| `attest` | Register, list and restrict producer sessions; `allow-v1` and `deny-write` undo `require-v2` and `allow-write` | [Registering a producer](cli-sharing.md#registering-a-producer-out-of-band) |
| `git-merge`, `git-mergetool`, `merge-driver`, `pendant-resolve`, `pendant-check` | Merge packs in Git; `pendant-check --history` replays old merges and skips an `export.nt` that never declared a pack | [Git transport](cli-sharing.md#git-transport-driver-decisions-and-ci) |
| `databook-merge-driver`, `databook-check` | Merge DataBooks in Git | [Merge declared DataBooks](cli-sharing.md#merge-declared-databooks-in-git) |

### `quipu namespaces` and `quipu entity-ref`

`quipu namespaces list` (the default) shows the namespace registry and
`quipu namespaces apply` applies the configured one. `quipu namespaces remove
<request.json>` and `quipu namespaces apply-if <request.json>` change it only
when the registry still matches the request.

`quipu entity-ref mint <request.json>` mints a stable entity identity,
`quipu entity-ref resolve <request.json>` resolves a reference and
`quipu entity-ref verify <request.json>` checks one. See
[entity namespaces](namespaces.md) for the request JSON.

### `quipu knot <file.ttl>`

Load RDF facts from one file. The extension selects the format: `.nt` and
`.ntriples` are N-Triples, `.rdf` and `.xml` are RDF/XML, anything else is Turtle.

```bash
quipu knot data.ttl --db my.db
quipu knot data.ttl --shapes schema.ttl --db my.db  # With SHACL validation
quipu knot data.ttl --timestamp 2026-03-15T00:00:00Z --db my.db  # Source-true valid-time
```

| Flag | Description |
|------|-------------|
| `--shapes <file>` | SHACL shapes file for write-time validation |
| `--graph <iri>` | Load into this named graph, created when missing (default: ROOT) |
| `--timestamp <ISO-8601>` | `valid_from` for the facts (default: now). Supply the source event time when ingesting history |
| `--blank-node-scope <id>` | Identity of this document's blank nodes (default: the destination graph). Loading the same bytes with the same `<id>` reuses the nodes, also in another graph; a different `<id>` creates new ones |

Alias: `load`. Given a share directory, `load` runs the
[project graph loader](cli-sharing.md#the-project-graph-quipu-share---project-and-quipu-load) instead.

### `quipu ingest <file>`

Load a large RDF file as a stream, in chunks, into one named graph. Each chunk
is its own transaction, so you declare the size and digest of the input first:

```bash
quipu ingest data.nt --graph https://example.org/graphs/data \
  --timestamp 2026-03-15T00:00:00Z --declare-count "$(wc -l < data.nt)" \
  --declare-sha256 "$(sha256sum data.nt | cut -d' ' -f1)" --db my.db
```

If the input does not match its declaration the command exits 1. The chunks
already written stay in the graph, without a completion marker.

| Flag | Description |
|------|-------------|
| `--graph <iri>` | Destination graph (required) |
| `--timestamp <ISO-8601>` | Time recorded on every chunk (required; there is no default, so that two runs give the same store) |
| `--declare-count <N>` | Number of triples in the file (required) |
| `--declare-sha256 <hex>` | SHA-256 of the file, 64 hex characters (required) |
| `--format <fmt>` | `nt` (default), `ttl` or `nq` |
| `--chunk <N>` | Triples per transaction (default: 50000) |
| `--base-iri <iri>` | Base for relative IRIs |
| `--actor <id>` / `--source <id>` | Provenance recorded on each transaction |
| `--blank-node-scope <id>` | As for [`quipu knot`](#quipu-knot-filettl) |

### `quipu read "<sparql>"`

Execute a SPARQL query.

```bash
quipu read "SELECT ?s ?p ?o WHERE { ?s ?p ?o } LIMIT 10" --db my.db
quipu read "SELECT ?s WHERE { ?s a <http://ex.org/Person> }" --valid-at "2026-03-01"
```

| Flag | Description |
|------|-------------|
| `--valid-at <date>` | Time-travel: query as of this ISO-8601 timestamp |
| `--tx <N>` | Time-travel: query as of this transaction ID. `N` must be a non-negative decimal integer; any other value (text, a sign, empty, out of range) exits 2 with usage and reads nothing |
| `--fork <name>` | Scope the default graph to a named fork (see `quipu fork`); unknown or dropped forks are refused |
| `--entailment <regime>` | `rdf` or `rdfs`: write the entailed triples to the graph's companion inferred graph, then query both. Default: no entailment |
| `--federation` | Let `SERVICE` clauses use the remotes in `[quipu.federation]`. Off by default |

Alias: `query`

### `quipu cord`

List entities, optionally filtered by type.

```bash
quipu cord --db my.db
quipu cord --type "http://example.org/Person" --limit 50 --db my.db
```

| Flag | Description |
|------|-------------|
| `--type <IRI>` | Filter by rdf:type |
| `--limit <N>` | Maximum results (default: 100) |

### `quipu unravel`

Time-travel query: view facts at a past point.

```bash
quipu unravel --tx 5 --db my.db
quipu unravel --valid-at "2026-03-15T00:00:00Z" --db my.db
```

Requires at least one of `--tx` or `--valid-at`. Given both, a fact must
satisfy both to appear.

`--tx` must be a plain non-negative decimal transaction number. An empty,
signed, non-numeric or out-of-range value, or `--tx` with no value, is a
usage error: the command exits 2, names the value on stderr, prints nothing
on stdout and does not open the store. This holds with or without
`--valid-at`; a malformed `--tx` is never silently ignored.

### `quipu episode <file.json>`

Ingest a structured episode from a JSON file.

```bash
quipu episode deploy.json --db my.db
echo '{"name": "test", "nodes": []}' | quipu episode - --db my.db  # stdin
quipu episode deploy.json --base-ns "https://example.org/ontology#" --db my.db
quipu episode deploy.json --timestamp 2026-03-15T00:00:00Z --db my.db
```

| Flag | Description |
|------|-------------|
| `--base-ns <IRI>` | Namespace to mint entity IRIs in: an absolute IRI ending in `/` or `#`. Overrides `[quipu] base_ns`; with neither set the write is refused, because Quipu has no default namespace |
| `--timestamp <ISO-8601>` | `valid_from` for the facts (default: now) |

### `quipu retract <entity-IRI>`

Retract facts for an entity.

```bash
quipu retract "http://example.org/old-service" --db my.db
quipu retract "http://example.org/alice" --predicate "http://example.org/email" --db my.db
```

| Flag | Description |
|------|-------------|
| `--predicate <IRI>` | Only retract facts with this predicate |
| `--timestamp <ISO-8601>` | Transaction valid-time for the retraction (default: now) |

### `quipu shapes`

Manage persistent SHACL shapes.

```bash
quipu shapes load person-shape schema/person.ttl --db my.db
quipu shapes list --db my.db
quipu shapes remove person-shape --db my.db
```

Loaded shapes automatically validate all future writes.

A shape file may also hold Datalog rules. `load` refuses a file with a rule that
cannot run and leaves the stored sets as they were. Loading a rule derives from
the facts already in the store, and `remove` withdraws what only the removed
rules derived; both print the counts. See the
[reasoner reference](reasoner.md).

### `quipu validate`

Dry-run SHACL validation without writing.

```bash
quipu validate --shapes schema.ttl --data test-data.ttl
quipu validate --shapes schema.ttl --data test-data.ttl --format json
```

`--format json` prints one JSON object with `conforms`, `violations`,
`warnings` and every result (severity, focus node, component, path, value,
source shape, message), in the order the engine reported them and without
deduplication. The text form prints only the counts on a conforming run and
omits the shape, component and value. The exit status is the same in both
forms: 0 when the data conforms, 1 otherwise or on an error.

### `quipu export`

Export deterministic RDF from ROOT or one explicit scope.
To export one graph as a self-describing DataBook instead, with frontmatter,
provenance and per-block digests, see [`quipu databook`](databooks.md).

```bash
quipu export --db my.db                        # N-Triples (default)
quipu export --format turtle --db my.db        # Turtle
quipu export --group-id project-a --db my.db   # provenance group
quipu export --construct 'CONSTRUCT { ?s ?p ?o } WHERE { ?s ?p ?o }' --db my.db
```

| Flag | Description |
|------|-------------|
| `--format <fmt>` | Output format: `ntriples` (default) or `turtle` |
| `--graph <iri>` | Export one named graph |
| `--group-id <id>` | Export entities attributed to one episode group |
| `--construct <query>` | Export a SPARQL CONSTRUCT or DESCRIBE graph |
| `--read-only` | Export a [cold snapshot without writes](cli-sharing.md#export-a-cold-snapshot-without-writes) |

The three scope flags are mutually exclusive. Omit all three for ROOT.

### `quipu share`

Write a deterministic directory intended for git storage and interchange.
First [load an identifier-policy catalogue](../sharing/index.md#prepare-an-outward-share)
and your data's shapes into the same store. The examples below assume that setup.
Outward shares refuse with exit 2 when no block-tier catalogue is available,
exit 1 when a rule matches, and exit 0 when the checked payload is clean.

```bash
quipu share --output knowledge-share --db my.db
quipu share --output project-share --group-id project-a --shapes project-shapes --turtle
quipu share --output next-share --parent-share sha256:abc123 --db my.db
```

| Flag | Description |
|------|-------------|
| `--output <dir>` | New destination directory (required; an existing path is refused). A sibling `<dir>.building` is deleted and used for staging; see [staging](cli-sharing.md#where-a-share-is-staged-and-what-it-deletes) |
| `--graph <iri>` | Share one named graph |
| `--group-id <id>` | Share entities attributed to one episode group |
| `--construct <query>` | Share a SPARQL CONSTRUCT or DESCRIBE result |
| `--shapes <name>` | Include one loaded shape set; repeatable |
| `--no-shapes` | Explicitly create a shapes-free share |
| `--parent-share <id>` | Record the prior `share_id` in this lineage |
| `--turtle` | Add the derived, human-readable `export.ttl` view |

These are the common options. The [sharing page](cli-sharing.md#quipu-share--produce-a-share)
lists all of them.

The three scope flags are mutually exclusive and default to ROOT. By default,
the share includes every loaded shape set. An explicit `--shapes` selection
narrows that set. If no shapes are loaded, the command refuses to produce a
silent empty bundle unless `--no-shapes` is supplied. Required
payloads are `export.nt`, `shapes.ttl`, and `manifest.json`. The graph payload
is sorted and duplicate-free; the manifest hashes the exact payload bytes and
uses the anchored transaction timestamp, so unchanged state produces
byte-identical output.

### `quipu status` and `quipu merge`

Compare an incoming share with local ROOT using the snapshot named by its
`parent_share`, then reconnect the two histories with an RDF-aware three-way
merge:

```bash
quipu status shares/alice-next --db my.db
quipu merge shares/alice-next --actor reviewer --db my.db
```

The base snapshot must exist exactly once beneath the incoming share's parent
directory. Missing or ambiguous lineage is refused. `status` reports additions,
removals, divergence, and the same structured `DecisionRecord` conflicts that
`merge` would encounter.

Unconstrained multi-valued predicates use set union. A predicate governed by
`sh:maxCount` becomes a conflict when the merged cardinality exceeds its bound;
a delete racing a replacement on `sh:maxCount 1` is also a conflict. Conflicted
slots are held at their base values and `merge` exits 2 without writing ROOT.
A clean merge applies assertions and retractions atomically, with both the local
graph hash and incoming `share_id` recorded as provenance parents.

### `quipu stats`

Show store statistics.

```bash
quipu stats --db my.db
```

Output: fact count, entity count, predicate count.

### `quipu reason`

Run the Datalog reasoner to derive facts from rules.

```bash
quipu reason --db my.db
quipu reason --rules custom-rules.ttl --db my.db
# --reactive is an explicit runtime opt-in; the feature is in the default build:
quipu reason --reactive --db my.db
```

| Flag | Default | Description |
|------|---------|-------------|
| `--rules <file>` | `shapes/aegis-rules.ttl` | Turtle file containing rules |
| `--reactive` | off | Register reactive observer after evaluation. Off unless you pass the flag. Requires the `reactive-reasoner` Cargo feature, which the default build includes through `full`. A build without it (for example `--no-default-features` without `--features reactive-reasoner`) refuses `quipu reason --reactive` with a non-zero exit rather than silently doing nothing. |

The observer lives only in this `quipu reason` process and is dropped when the
command returns, so `--reactive` establishes no ongoing maintenance for later
commands or other processes. Run `quipu reason` again after writes, or use a
long-running process that registers its own observer.

Output is one summary line (rule and strata counts, total asserted and
retracted) followed by one contribution count per rule. Derived facts are written
with `source = "reasoner:<rule-id>"` provenance.

See [Reasoner Reference](reasoner.md) for full details on rule syntax and
the evaluation model.

### `quipu demotions`

List unsupported Datalog demotions in a premise graph's companion:

```bash
quipu demotions --db my.db
quipu demotions --graph urn:example:premises --db my.db
```

The JSON rows identify the retained record, subject, predicate, object, premise
graph, deriver source, promotion transaction and invalidation transaction.
`--graph` defaults to ROOT. The command installs the shipped
`unsupported_demotions` stored query if missing; a fresh store returns no rows.
After the companion is initialized, HTTP clients can call
`POST /ask` with `{"name":"unsupported_demotions"}`; for a named companion, add
`"params":{"graph":"urn:example:premises#inferred"}`.

Support loss removes the original triple from first-class standing and retains
one `quipu:DemotedDerivation` reification record. Datalog, OWL and RDFS
materializers exclude plane bookkeeping from premises. Ordinary graph queries
can still inspect the record; it does not assert the reified triple. Restored
support marks it `resolved` and recreates the derivation only in the companion.
Resolved records remain available through graph queries but leave this list.
This is truth maintenance, not a promotion or automatic-promotion API.
Load the product evidence schema alongside the application's other shapes:

```bash
quipu shapes load demoted-derivations shapes/demoted-derivation.ttl --db my.db
```

Demotion does not load shapes automatically: installing the first shape set
would activate the vocabulary gate for unrelated writes in an ungoverned store.

### `quipu search "<query>"`

Search entities by text and print the JSON that `POST /search` returns.

```bash
quipu search "backup failure" --limit 5 --db my.db
quipu search "backup failure" --mode keyword --graph urn:example:jobs --db my.db
```

| Flag | Description |
|------|-------------|
| `--mode <mode>` | `keyword`, `semantic` or `hybrid`. Default: `[quipu.search] mode`, which is `auto` |
| `--limit <N>` | Maximum results (default 10, at most 1000; both configurable) |
| `--valid-at <ISO-8601>` | Search the facts valid at this time |
| `--type <IRI>` / `--group <id>` | Only entities of this type, or from this provenance group |
| `--graph <iri>` / `--graphs <iri,iri>` / `--all-graphs` | Graphs to search. Default: `[quipu.search] default_graphs` or `default_graph_scope` |
| `--alpha <0-1>` | Semantic weight in hybrid mode (default 0.5) |
| `--fusion <name>` / `--rrf-k <N>` | `rrf` (default) or `weighted`; the RRF constant (default 60) |
| `--structured-query <expr>` / `--filters <json>` | Boolean filter as text or as JSON. Give one, not both; needs `[quipu.search] structured = true` |
| `--anchor <entity>` | Rank by distance from one entity; needs `[quipu.search] anchored = true` |
| `--anchor-mode <mode>` | `decay` (default), `sort` or `filter` |
| `--decay <N>` / `--max-hops <N>` | Score factor per hop (default 0.5); radius (default 3, at most 4) |
| `--direction <dir>` / `--via <iri,iri>` | `both` (default), `in` or `out`; follow only these predicates |
| `--explain` | Add the ranking detail to each result |

See [`POST /search`](rest-api.md#post-search) for how ranking and anchors work.

### `quipu impact <entity-IRI>`

Bounded BFS over entity edges: what is downstream of this entity? With
`--remove`, speculatively retracts the entity's current facts inside a SQLite
savepoint that is always rolled back, and walks the result: "what would break
if I removed this?". The retraction fires whatever observers this process has
registered; `quipu impact` registers none, so it does not re-run the reasoner.
An entity with no current facts is walked as is, without a speculative write.

```bash
quipu impact http://example.org/traefik --hops 3 --db my.db
quipu impact http://example.org/traefik --remove --db my.db
```

| Flag | Description |
|------|-------------|
| `--remove` | Counterfactual: impact of removing the entity |
| `--hops <N>` | Walk depth (default: 5) |
| `--predicate <IRI>` | Restrict to these predicates (repeatable) |

### `quipu project`

Run graph algorithms over the projected knowledge graph: `stats`, `in_degree`,
`pagerank`/`ppr`, `components`, `louvain`, `shortest_path`.

```bash
quipu project --algorithm pagerank --limit 10 --db my.db
quipu project --algorithm pagerank --seed http://example.org/alice --db my.db  # PPR
quipu project --algorithm shortest_path --from <IRI> --to <IRI> --db my.db
```

| Flag | Description |
|------|-------------|
| `--algorithm <name>` | Algorithm to run (default: `stats`) |
| `--type <IRI>` / `--predicate <IRI>` | Restrict the projection |
| `--graph <IRI>` | Project one named graph's own facts instead of ROOT |
| `--seed <IRI>` | PPR seed (repeatable; switches pagerank to personalized). Seeds that do not resolve to a known term are skipped; when none resolve, the run is ordinary unpersonalized PageRank, even with `ppr` |
| `--damping` / `--max-iters` / `--tolerance` | PageRank parameters |
| `--limit <N>` | Max results for `in_degree` and `pagerank`/`ppr` (default: 20). `components` always returns every component |
| `--from` / `--to` | Endpoints for `shortest_path` |

### `quipu render`

Options: `--dest`, `--graph`, `--valid-at`, `--server`, `--query`, `--template`,
`--layout`, `--path` and `--dry-run`.

Render markdown and byte-addressed includes from a stored specification or an
ad-hoc query into an owned destination. Supports single-file and per-entity
hierarchies, `--valid-at`, a no-write destination dry-run and local/remote reads.
See [the render reference](render.md) for the command, manifest and refusal
contract. A remote server prepares bytes; only the client publishes files.

### `quipu report`

Graph health report: hub entities (god-nodes), surprising connections, and
suggested competency questions.

```bash
quipu report --hubs 10 --surprises 5 --db my.db
```

| Flag | Description |
|------|-------------|
| `--hubs` / `--surprises` / `--questions` | How many of each to return (defaults: 10, 10 and 8) |
| `--type <IRI>` / `--predicate <IRI>` | Restrict the underlying projection |

`quipu report --public` instead reads operational history from Prometheus without
opening the graph or loading its configuration. It requires the `remote` feature.
Configure `QUIPU_REPORT_PROMETHEUS_URL` (or `--prometheus <URL>`), then run:

```bash
quipu report --public
quipu report --public --days 30 --end 2026-11-10T00:00:00Z
```

The JSON table covers complete UTC days, with observed scrape and independent
query/search probe success ratios and sample counts, per-endpoint histogram
p50/p95/p99 estimates, and reset-aware completed requests by client excluding
`/metrics`. Missing samples are unknown, not uptime; absent or idle latency is
null. Expected sample counts assume one 60-second scrape and one 30-second probe
per endpoint. Compare them with observations before making availability claims.
The eight bounded reads use retained raw history, so new recording rules need
not backfill old days. Retention gaps remain visible. Histogram quantiles are
computed from the daily bucket increments once, not averaged from percentiles.

Credentials stay in files: use `PROMETHEUS_BEARER_TOKEN_FILE`, or
`PROMETHEUS_USERNAME` with `PROMETHEUS_PASSWORD_FILE`. Redirects are refused and
errors omit URLs and response bodies. Output contains no graph entities,
hostnames, query text, agent, task or session labels. Client labels and
nonstandard endpoint labels are fresh random identifiers per report; their maps
are discarded. This hides names, not statistical inference from traffic patterns.
Known endpoint names such as `/query` remain readable. Public mode cannot be
combined with graph-report options. `--days` is bounded to 1-90 (default 30).
`--end` defaults to the most recent UTC midnight; an explicit value must be a
past UTC midnight with at least `--days` days before it.

### `quipu mcp`

Serve MCP over stdio by starting the `quipu-server` binary installed beside
`quipu`. It creates the directory of the `--db` file when that is missing. See
[agent setup](../getting-started/agent-setup.md#local-stdio-mcp) for client
configuration.

| Flag | Description |
|------|-------------|
| `--mcp-token-file <path>` | Private file (mode 0600 or 0400) with the token for protected writes |
| `--read-only` | Serve as a read-only follower; needs a primary URL |
| `--primary-url <url>` | Primary to report for refused writes. Default: `[quipu.server.replica] primary_url` |
| `--embed-backfill` | Embed all entities before serving; the start fails when that is not possible |
| `--bind <addr>` | Accepted because the server shares its arguments; stdio opens no listener |

### `quipu repl`

Interactive SPARQL prompt.

```bash
quipu repl --db my.db
```

Type SPARQL queries at the prompt. Use `:quit` or `:q` to exit.

### `quipu audit <trace.jsonl>`

Check an enforcement trace against the constraint specification in the store —
SARC's `T ⊨ Σ`.

```bash
quipu audit ~/.local/state/yupana/metrics.jsonl --db my.db
quipu audit trace.jsonl --json --db my.db
```

| Flag | Default | Description |
|------|---------|-------------|
| `--json` | off | Emit the full report as one JSON object instead of readable lines |

**Exit code `1` when the trace contradicts the spec, `0` otherwise** — so a CI
job can gate on it without parsing anything.

All `quipu audit` commands except [`quipu audit tree`](#quipu-audit-tree-tracejsonl)
require a usable `[quipu] base_ns` in the configuration and exit `2` without one.
The `tree` command reads only the trace file. The audit commands take no
`--base-ns` flag, even though the refusal message suggests one.

With a valid namespace, `quipu audit <trace.jsonl>` also exits `1` for a missing
trace argument, an unreadable trace file or a store error. Read the summary or
stderr to distinguish a contradiction from a failed run.

Four passes run over every record: **coverage** (is every constraint the trace
cites actually in Σ, and does every refusal name one), **placement** (was each
constraint evaluated at a point its class can be enforced at, does the record
agree with Σ about its class, and does the layer that actually evaluated it match
the `aegis:hostedAtLayer` the policy claims — SARC I6), **outcome** (does the
response taken match the one declared, at the recorded mode), and
**attribution** (does the record say who is answerable). Every pass is a
comparison between two declared values; none of them calls a model.

The I6 check is one-directional. A policy claiming `"tool"` while a hook in the
agent's own loop evaluated it is a violation — it reads as enforced somewhere an
agent cannot route around while being enforced somewhere an agent can. A policy
claiming `"orchestration"` while something stronger enforced it is silent:
understating your own robustness misleads nobody in a direction that costs them.

Findings come in two severities and only one of them fails the gate:

- **violation** — the trace *contradicts* Σ. A soft constraint that blocked, a
  declared `deny` that only warned under `enforce`, a record whose declared
  principal chain disagrees with the process that ran.
- **incompleteness** — the trace does not say *enough* to decide. No principal
  chain, no declared class, a constraint Σ declares that this window never
  exercised.

Incompleteness never changes the exit code. A checker that failed the build over
a missing `planner` would be switched off within a week, and then the violations
would stop being caught too.

Two limits worth stating before reading a `T ⊨ Σ` result as reassurance. Coverage
is checked in the direction quipu can decide — nothing is cited that Σ does not
define — because the other direction, *was every constraint that applied
evaluated*, means re-running the selector against the file as it stood, and quipu
has neither by default. The opt-in Git and Yupana passes below supply that
evidence. The report counts lines it could not
read rather than skipping them, so `N line(s) unreadable` is always part of the
summary: conformance over a window that was only partly read is not conformance.

#### Git path-policy backstop

```bash
quipu audit trace.jsonl --repo . --from BASE --to HEAD --json --db my.db
```

All three Git flags are required together. `BASE` is exclusive; `HEAD` is
inclusive. Both resolve to full immutable commit ids before enumeration. The
base must be an ancestor. Shallow repositories and ancestry grafts are refused;
replacement objects are ignored. The `git`
object reports those ids, commits and changed paths checked, path-policy count,
and unresolved coverage. An empty policy catalogue is unproven, not a clean scan.

The additional **git-coverage** pass reads ROOT's **current** action policies
with `appliesTo` path globs. Globs use the same `glob::Pattern` matching as
Yupana tripwires. It checks each commit, not just the window's net diff: a
crossing followed by a revert is still visible. Renames check both old and new
paths. The window includes side-branch commits. A merge only contributes paths
whose committed state differs from **every** parent (including mode changes
and deletions): inherited content is audited where it was introduced, while
new merge content still needs its own evaluation. This also handles octopus
merges; comparing against just one parent would either duplicate evidence or
miss a new merge change.
Policy scope is the supplied repository; use a store containing the policies
intended for that repository. Policies introduced after the audited commits
also apply: this is a current-policy retrospective audit, not historical policy
reconstruction.

A changed matching path needs a conclusive evaluation with the exact policy id,
repository-relative `path`, and full `git_commit` id in the trace record.
Missing evidence produces a **bypassed enforcement** violation. A path-only
`deny` crossing produces a violation even with a recorded evaluation: a claim
that it was blocked cannot excuse the committed crossing. The report includes
the commit author and declared `Co-Authored-By`, `Claude-Session`, and
`SHANTY_AGENT` metadata for investigation.

Existing pre-edit spools do **not** emit `git_commit`; they remain valid for the
trace-only checker but do not establish Git coverage. A trusted producer must
bind an evaluation to its actual commit; do not backfill every old path record
with the current tip. This reader does not authenticate such bindings.

Git mode exits **1** for a violation, **2** when Git coverage cannot be verified
(including malformed trace lines, invalid refs/globs, no path policies, or
unsupported selector replay without another violation), and **0** otherwise.
Trace-only incompleteness retains its original semantics. Without `--yupana`,
selector/predicate policies with matching `appliesTo` are unresolved and
selectors without path scope remain outside the path-only pass.

#### Replay tree-sitter policies at each commit

```bash
quipu audit trace.jsonl --repo . --from BASE --to HEAD --db my.db \
  --yupana /trusted/path/to/yupana --json
```

The explicit executable must provide Yupana's `audit-rule` JSON interface,
schema version 1. Quipu loads each policy's current selector and predicate
from ROOT and supplies the exact regular-file blob from each commit to that
parser. It never reads the working tree's contents or follows committed
symlinks. Unscoped structural policies are included in this mode; Yupana's
own path-to-language classifier decides language applicability. `appliesTo`
still narrows a policy when present.

A replayed unsatisfied claim is a violation even if its trace claims success.
Successful replay does not erase a missing enforcement record. The `git`
object reports `selectors_checked` separately from paths and commits. Deleted
paths, non-UTF-8 or oversized blobs, malformed/ambiguous selector definitions,
unsupported grammars, invalid syntax, a missing executable, and protocol or
process failures are unresolved. A pure path policy still covers deletions.
Source blobs are limited to 8 MiB; each evaluator invocation has a 10-second
limit and a 1-MiB output limit. Only `tree-sitter` selector definitions with
regex predicates are supported; entity-grounding and other selector tiers
remain unresolved.

This is an agent-invoked audit library/CLI, not an installed scheduler or forge
gate. Select and pin a trusted Yupana build: invoking a caller-selected executable
does not authenticate that executable or the response it produces.

This catches only changes reaching the selected Git window. Uncommitted edits,
ignored files and writes outside the repository remain invisible. Authors,
trailers and trace evidence can be forged: this is an audit backstop, not a
server-side enforcement boundary. Human edits are audited too, because an
absent agent trailer does not prove a human author. Signed exception verdicts
and a required forge check are not implemented by this command.

### `quipu audit inventory`

Check the **dispatch graph** rather than a trace — SARC I7, enforcement
completeness.

```bash
quipu knot shapes/dispatch-inventory.ttl --db my.db   # load the shipped seed first
quipu audit inventory --db my.db
```

I7 is a property of the dispatch graph, not of any one constraint: a harness
exposes N classes of tool call, and completeness is the question of whether every
class that can change state passes through a point where a constraint could stop
it. `aegis:ToolClass` declares each class, whether it is `executable`, and which
`governedAt` points it traverses.

Findings, in the same two severities:

- **violation** — an executable class that traverses no enforcement point and has
  no `aegis:ungovernedReason`. An unknown hole.
- **incompleteness** — an executable class that traverses nothing but says
  *why*: an **acknowledged bypass surface**. Reported on every run, because a
  bypass surface an operator has stopped seeing is one they have stopped
  weighing. Also: a class that does not declare `aegis:executable`, since whether
  it needs a point is then undecidable.
- **violation**, the other direction — a constraint in Σ placed at a point no
  declared executable class traverses. It reads as governance in the catalog and
  can never fire in the deployment.
- **incompleteness**, the zero-trust boundary — a class declaring
  `aegis:importsUntrustedState` brings content into the agent's context that has
  not been through this deployment's constraints (a sub-agent's response, an MCP
  server's output, retrieved documents). Reported whether or not the class is
  governed: `governedAt` says its own *actions* traverse a point and says nothing
  about what it *returned*. No trust predicate evaluates imported content today,
  so this is an open boundary reported on every run rather than a closed gap. A
  class that imports and declares no `aegis:untrustedOrigin` is a **violation** —
  an import channel nobody can describe is one nobody can weigh.

An empty inventory is reported as an incompleteness, never as a pass: an unwritten
dispatch graph is not an empty one.

`shapes/dispatch-inventory.ttl` ships the seed for this stack — the edit path and
quipu's own write gate as governed, reads as non-executable, and Bash, `Task`, CI
pipelines, cron, remote shells, a sibling session's VCS index and a hostile agent
as acknowledged surfaces with where each is enforced instead. Nothing derives it
from the harness's actual tool registry, so it can drift from reality the way a
prose list does; the difference is that a drifted declaration is a wrong answer
to a question something asks rather than a paragraph nobody re-reads.

### `quipu audit namespace`

List the base-namespace predicates **episode ingest minted** that no loaded shape
mentions — namespace drift, in the same shape as `quipu audit inventory`.

```bash
quipu audit namespace --db my.db
quipu audit namespace --graph urn:example:tenant --json --db my.db
```

Exits `0` whatever it finds, and refuses nothing. Every key in an episode node's
`properties` map becomes a predicate in the base namespace via
`sanitize_iri_local`, with no shape governing which keys are admissible, so
agents writing free-form properties mint predicates indefinitely and nothing
reported the drift. A *gate* here would reject writes every deployment is already
making — the ontology in the store today was grown by exactly this path — so it
would be switched off within a day and the drift would go back to being
invisible. A report an operator reads beats a gate nobody leaves on.

Per ungoverned predicate: the IRI, how many current facts use it, how many
distinct episode-written subjects carry it, and the window it has been in use.

```text
namespace: 2 ungoverned predicate(s), 1 governed, minted by episode ingest over
2 episode-written subject(s) in urn:quipu:graph:root against 1 loaded shape(s)

UNGOVERNED http://aegis.gastown.local/ontology/rackUnit: 1 fact(s) on 1 subject(s),
in use 2026-01-01T00:00:00Z .. 2026-01-01T00:00:00Z
```

**What counts as minted here.** A predicate is reported when its subject carries
`prov:wasGeneratedBy` pointing at a `{base}episode_…` activity, the predicate is
in the configured base namespace, and the object is a **literal**. That last
condition is what separates the `properties` map from the edge path: edge
relations resolve to node references and already pass through
`resolve_edge_predicate`, which is a fence. The two predicates episode ingest
emits structurally — `aegis:groupId` and `aegis:contentHash` — are excluded by
name, because the writer's own vocabulary reported as agent drift would put a
permanent floor under every report.

**What "no shape mentions it" means.** A predicate is treated as governed if its
IRI appears *anywhere* in any loaded shape's graph — as an `sh:path`, a target,
or any other position. That is the widest reading of "mentions", chosen
deliberately: this is a report an operator acts on, and a false alarm costs more
here than a missed one.

**What the seen window honestly is.** `first_seen` / `last_seen` are the earliest
and latest `valid_from` among the facts using the predicate. The store keeps no
separate mint timestamp, so this answers "since when has this predicate been in
use", not "when was this IRI first interned" — and a fact re-asserted with an
older valid time genuinely moves `first_seen` backwards.

Scans the ROOT graph by default; `--graph <iri>` scans one named graph instead. A
graph IRI that names no graph is an error, not an empty result — "no drift in the
graph you named" and "there is no such graph" are different answers and only one
should let an operator stop looking.

### `quipu audit replay <trace.jsonl>`

Re-check a recorded window against the **current** Σ and report what promoting
each rule from `advise` to `enforce` would do.

```bash
quipu audit replay ~/.local/state/yupana/metrics.jsonl --db my.db
quipu audit replay trace.jsonl --json --db my.db
```

Once the configuration, trace and store are usable, it exits `0` whatever it
finds; a setup or read failure still exits nonzero (see the exit codes above).
Replay reports *readiness*, and readiness is a
judgement an operator makes: failing a build because a rule has not yet fired
would turn "we have not measured this" into "this is broken", which are different
states needing different responses.

Per rule, five gates — each a reason not to promote:

| gate | what it asks | why it blocks promotion |
|---|---|---|
| liveness | did it ever fire? | a rule promoted without firing has been tested by nothing |
| both outcomes | did it record `satisfied` *and* `unsatisfied`? | a one-sided check is vacuous or universal, and neither is distinguishable from broken |
| in spec | is it in Σ at all? | a rule enforcing outside the specification has nothing to be promoted *to* |
| recoverability | after a refusal, did work on that target ever succeed? | a rule nobody has got past is an outage with a reason attached |
| new blocks | how many more actions would `enforce` refuse? | not a gate — the number the operator is actually deciding about |

Nothing is re-evaluated. The predicate needed the file as it stood and that file
is gone, so this is deterministic arithmetic over records rather than a
simulation.

**Three limits, printed with every summary rather than kept in a footnote.** It
measures only traffic that happened, so a rule that would block a kind of edit
nobody attempted shows zero new blocks and is not therefore safe. It counts
false-positive *candidates* and never false positives — a block is wrong only if
the action was legitimate, and no record carries that judgement. And it bounds no
false negatives at all: actions a rule let through without firing look exactly
like actions it correctly approved.

### `quipu audit replay <verdict>`

Re-derive one recorded gate decision against the store as of its
transaction. The argument selects the form: an existing regular file is read
as a trace (the form above), and anything else, including a trace path that does
not exist, is treated as a verdict IRI (or its local `verdict_…` name). A
mistyped trace path therefore reports an unknown verdict rather than a missing
file.

```bash
quipu audit replay verdict_3f9a… --db my.db
quipu audit replay verdict_3f9a… --delta attempt.json --json --db my.db
```

A refused write replays from its quarantine entry: the store is rebuilt as
of the refusal in memory, the attempt applied, and the gate re-run. It
**re-derives** when the write is refused again with the same outcome, the
same rule-set digest and the same post-state digest. Under digest-only
retention, present the attempt with `--delta` (a `quipu-refused-delta/v1`
JSON document); a delta whose canonical hash matches no quarantined attempt
is refused as not the delta the gate judged. A verdict whose write committed
replays from that write's transaction.

Among completed replays, exit `1` means the replay **contradicts** the record:
a different outcome, rule set or post-state, or a broken seal. A `--delta` file
that cannot be read or parsed, and other input or store errors, also exit
`1`. "Attestation only"
(content purged, or digest-only with nothing presented) exits `0`: it is
incomplete evidence, not contrary evidence.

### `quipu audit quarantine`

```bash
quipu audit quarantine --db my.db                          # list entries
quipu audit quarantine list --verdict <iri> --json --db my.db
quipu audit quarantine purge --graph urn:quipu:graph:root --db my.db
quipu audit quarantine purge --older-than 90 --db my.db
quipu audit quarantine purge --all --json --db my.db
```

`purge` erases the sealed attempts matching `--graph`, `--before <ts>` or
`--older-than <days>` (or `--all`, which must be named) and keeps each
entry's digests and seal, and the verdict facts untouched. If both
`--before` and `--older-than` are given, `--before` wins. With `--json` it
prints `{"purged": <n>, "purged_at": <ts>, "graph": …, "before": …, "all":
<bool>, "kept": ["verdict", "digests", "seal"]}`, where `before` is the
resolved cutoff (an `--older-than` age becomes a timestamp). The unscoped
refusal and every other error stay on stderr with exit `1` in either format.

### `quipu audit tree <trace.jsonl>`

Reassemble the dispatch forest from the principal chains a trace carries.

```bash
quipu audit tree trace.jsonl
quipu audit tree trace.jsonl --json
```

Needs no store — the tree is a property of the trace alone — and exits `0`
always once the trace is read. It never opens `--db` and does not require a
base namespace, so an absent or unopenable store does not affect it. An
unreadable trace file exits `1`; a missing trace argument or an unknown option
(including the Git flags) is a usage error and exits `2`. A shape is not a verdict; the findings that *are* verdicts (a laundered
chain, a partial attribution tuple) belong to `quipu audit <trace>`.

SARC §9.5's **attribution dilution** is what this addresses: an orchestrator
dispatches, a worker acts, and a flat record cannot say which link was
answerable. The trace this stack emits is a **sequence**, so the tree here is
*reconstructed* rather than structural, and the output says so in three places:

- **Unattributed records are not placed.** A record with no chain is counted and
  left out. Attaching it to whichever root happened to be first would invent an
  answer to the question the tree exists to answer.
- **Implied dispatch nodes are flagged.** A chain `[orchestrator, worker]` proves
  an orchestrator exists; it does not prove the orchestrator's own actions are in
  this window. "This agent did nothing" and "this agent's actions were not
  recorded" are different facts and only one is good news.
- **Collapsed nodes get a note.** Two separate dispatches of the same worker by
  the same caller produce the same chain and land on one node. Not an error — one
  agent legitimately does many things — but the reader must not be told the tree
  is unambiguous when it is not.

### `quipu audit inheritance <trace.jsonl>`

Check whether a constraint declared `aegis:inheritedByDelegates` stopped applying
under delegation — SARC §9.5's **constraint laundering**.

```bash
quipu audit inheritance trace.jsonl --db my.db
```

Exits `1` on a violation, like `quipu audit <trace>`.

An orchestrator is bound by a constraint, dispatches a sub-agent, and the
constraint is not re-applied at the deeper layer. Nobody decided to drop it; it
simply was not carried, and the record looks exactly like a constraint that
legitimately did not apply.

Two findings at deliberately different severities, because one has evidence and
the other has a question:

- **Violation.** Constraint *C* decided on target *T* under chain
  `[orchestrator]`, and a deeper action on the **same target** under
  `[orchestrator, worker]` did not evaluate it. *C* proved it could decide for
  *T*, so its absence deeper is a drop.
- **Incompleteness.** *C* was evaluated at a dispatch node and never anywhere in
  its subtree. That might be laundering and might be a selector that legitimately
  matched nothing deeper; deciding needs the files as they stood, which quipu
  does not have.

Reporting both as violations would make the strong one unfindable.

`aegis:onUndecidable` admits only `"escalate"` — the same shape as
`aegis:onTimeout` admitting only `"deny"`. That is the **decidability rescue**:
evaluate at the deepest layer where the constraint still decides, or hand it to a
human. A constraint that silently stops applying where it cannot be checked is
one an agent escapes by dispatching into a context where the evidence is absent.

A Σ where no constraint declares `inheritedByDelegates` reports an
incompleteness, never a clean pass: "nothing is inherited" and "nothing has said
whether anything is inherited" are different states.

### `quipu propose`

Schema-change proposal queue: submit a shapes/ontology change for review
rather than applying it directly.

```bash
quipu propose list --status pending --db my.db
quipu propose submit shape ex:PersonShape new-shape.ttl --proposer agent-1 --rationale "tighten cardinality" --db my.db
quipu propose plan 3 --db my.db
quipu propose accept 3 --note "LGTM" --decided-by reviewer-1 --db my.db
quipu propose reject 4 --note "breaks existing data" --decided-by reviewer-1 --db my.db
```

`accept` and `reject` record who decided. `--decided-by <id>` names that
identity; without it the CLI records `cli:<QUIPU_AGENT>`, else `cli:<USER>`, and
refuses when neither variable is set. Pass the flag and its value as separate
tokens.

| Subcommand | Description |
|------------|-------------|
| `list [--status pending]` | List proposals |
| `submit <kind> <target> <file.ttl> --proposer <id> [--rationale <text>] [--trigger <ref>]` | Queue a change |
| `plan <id> [--format text\|json] [--risk-threshold <0-100>]` | Blast radius and 0-100 risk score, no write; exit 0 pass, 1 fail, 2 not determined ([details](../concepts/schema-evolution.md#blast-radius-plan-and-risk-gate)) |
| `accept <id> [--note <text>] [--decided-by <id>] [--risk-threshold <0-100>] [--accept-risk --reason <why>]` | Apply and record the decision; refused when the plan fails unless the risk is accepted |
| `reject <id> --note <reason> [--decided-by <id>]` | Reject with a reason |

### `quipu policy`

Policy by example: draft a placement-aimed advisory policy from an exemplar,
then replay it over recorded history *before* anything is created. The ordering
is the point — draft, backtest, read the hit list, and only then `quipu knot`
the file, at which point the definition-time placement check still runs and can
still refuse. Both subcommands need a configured `[quipu] base_ns`, which names
the drafted policy and its `aegis:` vocabulary; without one they refuse.

```bash
quipu policy draft --exemplar http://example.org/verdict/17 --name no-bare-secrets \
  --label "never commit a bare secret again" \
  --targets http://example.org/CodeEdit \
  --claim 'ASK { FILTER NOT EXISTS { $target <http://example.org/containsSecret> true } }' \
  --out draft.ttl
quipu policy backtest draft.ttl --last-txs 500 --db my.db
quipu knot draft.ttl --db my.db
```

| Subcommand | Description |
|------------|-------------|
| `draft --exemplar <iri> --name <slug> --label <sentence> --targets <type-iri> --claim <ask>` | Emit advisory Turtle for one policy. Never writes to the store |
| `backtest <candidate.ttl>` | Replay the candidate over the store's transaction log |

`draft` flags:

| Flag | Description |
|------|-------------|
| `--exemplar <iri>` | The Verdict / `DecisionRequest` / edit record that motivated the rule (required) |
| `--name <slug>` | Local name for the policy IRI: letters, digits, `_` and `-` only. Any other character is refused, not rewritten (required) |
| `--label <sentence>` | The intent sentence, kept verbatim as `rdfs:label` (required) |
| `--targets <type-iri>` | Target entity type, `aegis:targets` (required) |
| `--claim <ask>` | The compliant condition: a SPARQL ASK over `$target` (required) |
| `--class soft\|hard` | `aegis:constraintClass` (default: `soft`) |
| `--point <point>` | `aegis:verificationPoint` (default: derived from the class — soft→PAA, hard→PAG) |
| `--layer <layer>` | `aegis:hostedAtLayer` (default: `tool`) |
| `--authority <who>` | `aegis:authority` on the parent Directive |
| `--out <file.ttl>` | Write the Turtle to a file instead of stdout |

A drafted policy is **born advisory** — `aegis:effect "warn"` is a constant, not
a flag. Promotion to enforcement goes through the existing advisory→enforcing
gates over recorded traffic.

`backtest` flags:

| Flag | Description |
|------|-------------|
| `--last-txs <N>` | Window the replay to the last N transactions (default: the whole log) |
| `--from-tx <A> --to-tx <B>` | Explicit transaction window; both must be given together |

Output is one line per hit (`tx <id> (<timestamp>): would have fired on
<target>`) followed by a summary. The summary distinguishes "0 hits" from
"cannot evaluate", and the command **exits 1 when nothing could be measured**
so a script that knots on success cannot read an unevaluable candidate as
clean.

### `quipu gate shadow`

Judge a **candidate policy set** over recorded history before any of it is
created, and report which committed writes it would refuse that the governing
set admitted (and the reverse). Never writes.

```bash
sqlite3 live.db ".backup copy.db"      # a quiescent copy, never the live store
quipu gate shadow --rules candidate.ttl --db copy.db --since 7d
quipu gate shadow --rules candidate.ttl --db copy.db --from-tx 1000 --to-tx 2000 --json
```

| Flag | Description |
|------|-------------|
| `--rules <file.ttl>` | Candidate policies: action-boundary `aegis:Policy` nodes with `aegis:targets` and `aegis:claim` (required) |
| `--db <copy.db>` | A quiescent copy of the store (required; see refusals below) |
| `--since <dur>` | Window: transactions stamped within `90m`, `24h`, `7d`, … |
| `--from-tx <A> --to-tx <B>` | Explicit window; both together |
| `--last-txs <N>` | The last N transactions (default: the whole log) |
| `--max-txs <N>` | Stop after judging N; the report says where it stopped |
| `--mode add\|replace` | `add` (default) layers the candidate over the governing set, same IRI replacing; `replace` makes the candidate the whole set |
| `--json` | Machine-readable report |

Each transaction is judged by the **write gate's own evaluator** against the
post-state it saw, with the router read as of that transaction's time. The
baseline is the policy set **in force at that transaction**, so a policy change
inside the window is reported as a boundary and never attributed to the
candidate.

**Refusals, not advice.** The command refuses the configured live store and any
path with a `-wal`, `-shm` or `-journal` sidecar (an open connection, or a copy
taken mid-write): it reads with SQLite `immutable=1`, which ignores locks and
the WAL and could see torn state on a live file.

**Limits it reports rather than hides:** refused writes are rolled back and
cannot be replayed, so they are counted, not judged; recorded verdicts are
joined by `aegis:gatedTx` when present and otherwise by the next-transaction
convention, with the match rate printed (and `UNMEASURED` when nothing joined);
and a baseline that would refuse a committed write is counted as the fidelity
signal (enforcement off then, an approval, or a reconstruction gap).

### `quipu path`

Golden-path analysis over recorded trajectories: the provenance cone, the
backtest, and a grammar draft. All three are reads; `draft` prints Turtle for a
human to review and load. Every subcommand needs a configured `[quipu] base_ns`
and exits `2` without one. See the
[golden paths design](https://github.com/intigraph/quipu/blob/main/docs/design/golden-paths-blessing.md).

```bash
quipu path cone http://example.org/traj/42 --via http://example.org/derivedFrom --hops 6 --db my.db
quipu path backtest http://example.org/traj/42 --omit http://example.org/step/3 --json --db my.db
quipu path draft http://example.org/traj/42 --name fast-review --label "the short path" \
  --via http://example.org/derivedFrom \
  --omit http://example.org/step/3 --by http://example.org/decision/9 --db my.db
```

The trajectory IRI is the first positional argument to every subcommand.

| Subcommand | Description |
|------------|-------------|
| `cone <trajectory-IRI>` | Which steps did the falsifier-gated verified result depend on? |
| `backtest <trajectory-IRI>` | Replay a pruned candidate over past trajectories sharing a work-item topic |
| `draft <trajectory-IRI>` | Emit `gp-grammar/1` Turtle for the blessed path |

| Flag | Subcommands | Description |
|------|-------------|-------------|
| `--via <predicate-IRI>` | `cone`, `draft` | Derivation predicate to walk, in addition to `verifiedBy` (always followed). Repeatable |
| `--hops <N>` | `cone` | Depth bound for the derivation walk (default: 8) |
| `--omit <step-IRI>` | `backtest`, `draft` | Step the candidate omits. Repeatable |
| `--by <decision-IRI>` | `draft` | The human Decision authorising the paired `--omit`. Repeatable |
| `--dead-end <step-IRI>` | `draft` | Mark a step a dead end in the drafted grammar. Repeatable |
| `--name <local-name>` | `draft` | Local name for the drafted grammar (required) |
| `--label <text>` | `draft` | Human label for the drafted grammar (required) |
| `--json` | `cone`, `backtest`, `draft` | Emit the report as JSON instead of the text table (or, for `draft`, the bare Turtle) |

`cone` verdicts are `IN-CONE` (load-bearing; pruning needs a human Decision),
`OUT-OF-CONE` (mechanically prunable) or `CANNOT-EVALUATE` (no derivation edges
recorded — never silently prunable). `draft` refuses when the count of `--omit`
flags does not match the count of `--by` flags: a human cut without its Decision
is a silent edit of history.

`draft --json` prints one object: `trajectory`, `golden_path` (the drafted
IRI), `name`, `label`, `omissions` (each with `index`, `step`, `authority` —
`cone-analysis` or `human-decision` — and the `ruling` Decision of a human
cut), `dead_ends`, `written: false` (a draft never writes the store) and
`turtle`, the exact Turtle the text form prints. Errors stay on stderr with
exit `1` in either format.

### `quipu ontology`

Manage stored OWL ontologies (versioned: re-loading a name closes the prior
version). Requires the `owl` feature.

```bash
quipu ontology load my-domain domain.ttl --db my.db
quipu ontology list --db my.db
quipu ontology remove my-domain --db my.db
```

### `quipu model install` and `quipu model backfill`

`quipu model install` explicitly downloads and verifies the pinned default ONNX
model and tokenizer. It never runs during an ordinary search or open. See
[embeddings](../concepts/embeddings.md) for the cache, hashes, feature
requirements and default discovery contract.

What else it does depends on the selected database, which is `--db` or, without
it, the configured store path:

- **The database file does not exist:** installation is asset-only. No graph is
  opened or created, and `preparation` is `null`.
- **The database file exists:** after installing the assets, the command opens
  that store and prepares missing vectors for ROOT subjects: at most 32 passes
  of 32 subjects, so up to 1,024 subjects. It writes embeddings into that
  store. Existing vectors are kept. Named-graph-only subjects are not visited.
  Preparation needs a loaded provider (a build with `onnx`) and an unattached
  SQLite store. If either is missing the command exits non-zero after the
  assets are installed. Rerunning is safe because verified assets are reused.

The JSON output reports `preparation` (`next_cursor`, `complete`, `embedded`,
`stale_skipped`) and a `next` hint:

- `complete: false`: the store has more ROOT subjects. Continue from
  `next_cursor` with `quipu model backfill`.
- `stale_skipped` above zero: those subjects changed concurrently between
  inference and commit and were skipped. Restart from cursor `0` (or rerun
  `quipu model install`) to revisit them. The `next` hint names this case only
  once the pass is complete; an incomplete pass still has skips to revisit.

```bash
quipu model install --db my.db
quipu model backfill --batch-size 32 --after <next_cursor> --db my.db
```

Backfill handles one bounded batch (`--batch-size` 1–256, default 32) of missing
vectors for ROOT subjects. Repeat with the returned `progress.next_cursor` as
`--after` until `progress.complete` is true. It preserves existing vectors and
requires an unattached SQLite store and a loaded provider.

### `quipu doctor search`

Reports keyword index readiness and progress, embedding-provider readiness,
and whether this binary includes ONNX support. The JSON output gives a remedy
for each unavailable backend. No model is downloaded.

```bash
quipu doctor search --db my.db
```

### `quipu doctor labels`

Recompute every graph's freshness, trust and policy label from the meta-graph
facts and report where the cached `graphs` table disagrees. The facts are
authoritative, so the command reports drift rather than repairing it, and exits
`1` when any drift is found. It is not an inventory of declared and undeclared
graphs; for that, use `quipu graph list --json`. Before the drift report it
also prints any producer-recommended floors, which are advisory and not
enforced.

```bash
quipu doctor labels --db my.db
```

### `quipu pack` / `quipu unpack`

Knowledge packs: export one named graph as a self-describing, attachable
`.pendant.db` artifact (facts, manifest, shapes, stored queries, optionally
vectors), verify one, or import one into a local graph.

```bash
quipu pack urn:example:graph --out domain.pendant.db --name "domain" --version 1.0.0
quipu pack urn:example:graph --out domain.pendant.db --shapes s.ttl --queries q.json --with-vectors
quipu pack urn:example:graph --out domain.pendant.db --space 7
quipu pack --verify domain.pendant.db
quipu pack urn:example:repo --out repo.pendant.db --repo scbrown/example --repo-sha "$BASE_SHA" --model-id all-MiniLM-L6-v2 --model-version 1
quipu unpack repo.pendant.db --expect-repo scbrown/example --head-sha "$(git rev-parse HEAD)" --into urn:local:domain --db my.db
```

| Flag | Description |
|------|-------------|
| `--out <file>` | Output pack path (required for pack) |
| `--name` / `--version` | Manifest metadata |
| `--space <N>` | Ship the pack in term space N so it attaches to a consumer without id collisions (same machinery as `quipu db respace`; the content hash is unchanged — a space moves ids, not content). Not applicable to `--format turtle` |
| `--shapes <S>` / `--queries <Q>` | Ship shape sets / stored queries (repeatable) |
| `--with-vectors` | Include embeddings (refused unless the SQLite vector backend is active) |
| `--format turtle` | Also embed a Turtle serialization |
| `--full` | A LOSSLESS whole-store pack for internal backup, read by `quipu restore`. Carries every carried table with its full history, so it refuses an outward destination |
| `--full --format text` | The same whole-store pack **as text** — a git-friendly directory rather than a SQLite file. Does not transport derived data (`vectors`); the manifest carries the recipe to rebuild it |
| `--verify <file>` | Recompute and check the pack's content hash |
| `--into <graph-iri>` | Unpack target graph (default: the pack's own graph IRI) |
| `--repo` / `--repo-sha` / `--model-id` / `--model-version` | All-or-none provenance for a repository pack. The manifest also carries the Quipu version, build SHA, and pack schema version. |
| `--expect-repo` / `--head-sha` | Verify repository identity while loading and report the incremental ingestion range from the pack SHA to checkout HEAD. Exact pack content already loaded returns `unchanged` without duplicate facts. |

Repository packs should be attached to a GitHub release, not committed to the
repository, once they exceed 10 MiB. A loader must download to a temporary
path, run `quipu pack --verify`, and delete a failed download before opening the
destination. `quipu unpack` repeats verification before every load. After a
successful load, ingest repository changes over `repository_sha..head_sha`;
future setup runs are incremental because the destination records the verified
content hash and returns `unchanged` for the same asset.

### `quipu pack --full --format text`

A lossless whole-store pack rendered as **text**. `--full` on its own is
lossless but binary (a `VACUUM INTO` copy); `quipu share` is text but carries
only current facts. This is the artifact that is both: git-friendly *and*
reconstructing.

```bash
quipu pack --full --format text --destination internal --out store-pack/ --db my.db
quipu restore store-pack/ --db restored.db
```

It writes a directory, not a file:

```text
store-pack/
  manifest.json     what the pack claims, including its content hash
  schema.sql        DDL for every object, applied before any row
  data/<table>.sql  canonical INSERTs, one file per table
```

Rows are emitted as one `INSERT` each, ordered by the row text itself. That
ordering is what makes the format git-friendly: a row moving on disk produces no
diff, so a pack committed to a repository only changes when its *contents* do.

`restore` accepts either form. For a text pack it rebuilds the store, checks
referential integrity, and then **refuses unless the reconstruction hashes
identically to what the manifest claims** — nothing is written to the
destination until that holds. A dump missing a file, a table, or a single row is
rejected rather than installed as a quietly smaller store.

A text pack does not carry derived data (`vectors`), because hex-encoded
embeddings would make it gigabytes. It records the row count and the embedding
recipe instead, and `restore` prints a `REGENERATE:` line so an incomplete store
cannot be mistaken for a complete one. At pack time, omitted vector rows with a
missing model name or SHA-256 digest make packing refuse with exit code 1 before
writing the destination. To explicitly accept a backup without reproducible
vectors, pass `--allow-missing-embedding-recipe`; this succeeds with a `WARNING:`
on stderr and preserves the incomplete recipe honestly.
Set `[quipu.embedding] model_path` to the original readable model file and repack
to record its name, digest, and configured dimension. A recorded recipe identifies
the configured model; it does not verify that this model produced the source vectors.
An empty vector table needs no warning. Binary `pack --full` retains vectors and
does not require a regeneration recipe.

Like `--full`, this refuses an outward destination: it carries the event log and
every operational table, and publishing one is the operator's decision.

### `quipu fluent append` and `quipu fluent current`

HTTP-only client for the fluent routes
([`POST /fluent/observations` and `GET /fluent/current`](rest-api.md#fluents)).
There is no local database path: the commands never open a store.

```bash
quipu fluent append observation.json --server https://quipu.example.org
quipu fluent current --server https://quipu.example.org \
  --graph urn:example:graph --fluent urn:example:count
```

| Flag | Description |
|------|-------------|
| `--server <origin>` | Required. An `http` or `https` origin with no credentials, path, query or fragment |
| `--graph <IRI>` | `current` only, required. The graph that holds the fluent |
| `--fluent <IRI>` | `current` only, required. The fluent to read |

- **Build feature.** The commands need the `remote` Cargo feature, which the
  default build includes (through `server`). A build without it refuses with
  `requires the remote feature; no local database write path exists`.
- **No `--db`.** `--db` is refused. `--server`, `--graph` and `--fluent` may
  each be given once.
- **`append`** reads the JSON file (at most 64 KiB), checks it against the
  closed append contract before sending, and always sends a bearer:
  `QUIPU_AUTH_TOKEN`, else the file named by `QUIPU_AUTH_TOKEN_FILE` (at most
  16 KiB). With neither, it refuses with `named bearer credential required`.
  The CLI never accepts credentials as arguments.
  The server also requires that bearer to carry an authenticated writer IRI.
- **`current`** sends a bearer only when `QUIPU_AUTH_TOKEN` or
  `QUIPU_AUTH_TOKEN_FILE` is set, so it works against an open-read server
  and against one with `read_auth = "bearer"` when a credential is supplied.
  The scoped-reads profile refuses this route.
- **Limits.** Redirects are not followed, the transport timeout is 30 seconds,
  and a response larger than 1 MiB is refused. The response body is printed as
  received. A server refusal prints only `server refused fluent request: HTTP
  <status>`, not the server's reason; a transport failure reports the outcome as indeterminate, so
  retry an append with the same event and bytes. Every failure exits with
  status 1.

### `quipu graph`

The graph-registry commands: offline import, and the deep-freeze lifecycle
(see [Graph Kinds & Deep Freeze](../concepts/graph-kinds.md)).

| Subcommand | Description |
|------------|-------------|
| `create <iri>`, `label <iri>` | [Create and label named graphs](#quipu-graph-create-and-quipu-graph-label) |
| `list` | List graphs; filter with `--kind`, `--frozen` or `--graph` |
| `import <db> --as <iri>` | [Import another store](#quipu-graph-import-db) |
| `freeze <iri> [--out <dir>] [--actor <id>]` | Archive a graph; `--out` defaults to the directory of the store |
| `thaw <iri> [--actor <id>]` | Restore an archived graph |
| `overlay-create`, `overlay-write`, `overlay-compose` | Overlay graphs, from `--input <json>` |
| `writer-instance <iri>`, `writer-grant <grant.json>` | [Enroll a scoped writer](scoped-writers.md#enrollment) |

```bash
quipu graph import other.db --as urn:app:imported --db my.db
quipu graph freeze urn:app:runs/2026-07 --out /var/quipu/archive --db my.db
quipu graph thaw urn:app:runs/2026-07 --db my.db
quipu graph list --kind operational --db my.db
quipu graph list --frozen --db my.db
```

`freeze` exports the graph's full history to a `.pendant.db` archive, verifies
it by content hash, deletes the local rows and re-attaches the pack
read-only; the graph stays queryable at the same IRI and refuses writes
until `thaw`. `list` prints `iri  class  kind  lifecycle  source` per graph, or
JSON with `--json`. `list --graph <IRI>` reads one graph through the metadata
reader and always prints JSON.

While a graph is frozen, `quipu export --graph`, `POST /export` with a graph
selector and `GET` or `HEAD /rdf-graph-store` refuse the request, including
compact RDF. Use a SPARQL query to read the archive or run
`quipu graph thaw <IRI>` before exporting.

Keyword searches across graphs skip frozen packs because the packs have no
keyword index. When the scope includes one, the response lists its IRI in
`search_scope.frozen_graphs` and sets `complete` to `false`. Naming a frozen
graph explicitly, requiring complete results or selecting only frozen graphs
returns an error with thaw instructions.

### `quipu import`

Stage a git-native share directory without touching ROOT:

```bash
quipu import ./share --source https://example.org/alice --db my.db
quipu import promote sha256:0123... --actor reviewer --db my.db
```

The first command reads `manifest.json`, `export.nt`, and `shapes.ttl`, verifies
their hashes, resolves exact local identities, surfaces fuzzy review candidates,
and quarantines facts that fail local vocabulary or SHACL checks. The second is
the separate, explicit ROOT-admission step and only accepts eligible staged
shares. Both print the same JSON fields as the REST endpoints.

### `quipu mini`

The owner-bound mini lifecycle adapter provides `register`, `materialize`,
`status`, `refresh`, `list`, `recover`, `hold`,
`plan`, `merge`, `receipt` and `retire`. Each command requires an opaque
`--owner KEY` and prints one versioned JSON object; every verb except `list`
also requires `--name NAME`, and `list` refuses `--name`. It accepts no database
path, endpoint, bearer or actor override. Other per-verb requirements:
`register`, `materialize`, `plan`, `merge`, `refresh` and `retire` need an
RFC 3339 `--timestamp`; `register` and `materialize` need `--writable`;
`hold` needs `--lease-token`; and `receipt` takes exactly one of `--merge-id` or `--incoming`.
For a bound owner, `plan` and `merge --decisions` do open the owner's home store:
they preview the merge and, for `merge`, apply it with the decisions.

For `retire`, use `--reason final-merge` after a local merge or
`--reason abandoned` to discard proposals explicitly. With the `remote` feature,
use `--reason promoted` on the bound local owner to
[retire after verified archive promotion](../sharing/mini.md#retire-after-remote-promotion).

Use `quipu mini promote --owner KEY --name NAME` with a remote owner to
[submit a frozen signed head](../sharing/mini.md#promote-a-frozen-head)
and verify the receipt. `bind` and `release` are reserved.

All three verbs parse but refuse without writing on local minis. A
catalog-bound mini returns `unsupported-mini-operation` (exit 64).
A standalone proposal mini returns `catalog-unbound` (exit 47), even if
catalog fields were later added to its owner configuration. See the
[command index](cli-commands.md#qp-mini) and the
[CLI contract](https://github.com/intigraph/quipu/blob/main/docs/design/mini-quipu-cli.md) for argv, wire objects,
owner configuration, refusal codes and reconciliation.

For registration graph selection, configurable row bounds and the exact
transaction-visible counting basis, see [mini bases](../sharing/mini.md#select-members-and-bound-the-base).

### `quipu pilot`

File-level operator verbs for the per-graph ingest pilot: `fence`,
`export-slice`, `import-slice`, `cutover`, `catalog`, `set-prepare`,
`set-reverse`, `set-retire`, `set-activate`, `set-write`, `set-status`, `set-recover`, `set-cutover`,
`set-cutover-status`, `set-admit`, `set-move`, `read-policy`, `enroll`, `reverse` and
`retire`. They are **feature-gated**: compiled only on Unix with the
`ownership-witness-s3` cargo feature, which the default and `full` feature
sets include. A build without it lists every `pilot` path in help, the man
pages and the [command index](cli-commands.md#qp-pilot), marks it gated, and
refuses to run it with a usage error (exit 2).

Write verbs are a read-only dry run unless `--execute` is given, and each verb
prints one JSON receipt with the target file's identity before and after. No
verb contacts a server or reads an environment variable, and a secret flag on
argv refuses before any file opens. `set-status` takes an optional
`--graph-set PLAN` and refuses when the recorded set no longer matches it.
`quipu pilot <verb> --help` prints the catalogue's help, as for every other
command, without reading configuration or opening a file. See
[graph-set preparation](../recipes/graph-set-preparation.md) for an operator
walk-through.

`set-move` runs `set-admit` and `set-cutover` in one process under both writer
leases. It takes the flags of `set-admit` plus `--publish-catalog`, reads each
file in full once, and proves with SQLite's change counters that the file did
not change afterwards; if it did, it reads the file again. The two separate
commands stay available, and each way can finish an interrupted run of the
other. With `--compact-vectors`, `set-admit` and `set-move` refuse, before any
fence, an owner file without the mirror that `search.compact_vectors` needs. See [move the set in one
stop](../recipes/graph-set-preparation.md#move-the-set-in-one-stop).

### `quipu fork`

Persistent named forks (quipu-gp5): fork ROOT as of any transaction into an
independent committed-class named graph (`urn:quipu:fork:<name>`), read it
exactly like the main line, diff it, then drop it or promote it. Promotion
re-enters through the SHACL + policy write gates — a refused promotion writes
nothing and the fork stays open. Fork ergonomics are never a gate bypass.

```bash
quipu fork 42 --name experiment --db my.db     # fork ROOT as of tx 42
quipu fork list --db my.db
quipu read "SELECT ?s ?p ?o WHERE { ?s ?p ?o }" --fork experiment --db my.db
quipu fork diff main experiment --db my.db     # each side: a fork name, or 'main'
quipu fork promote experiment --db my.db       # delta re-enters via the gates
quipu fork drop experiment --db my.db          # terminal; the name is not reusable
```

| Subcommand | Description |
|------------|-------------|
| `<tx> [--name <n>] [--timestamp <t>]` | Create: materialize ROOT-as-of-`<tx>` into a new fork (default name `fork-<tx>`, default time now) |
| `list` | Name, fork-tx, status, created-at for every fork |
| `diff <a> <b>` | Present-state triple diff between two forks (or `main`) |
| `promote <name> [--timestamp <t>]` | Three-way merge the fork into ROOT through the write gates; a conflict or SHACL refusal leaves ROOT untouched |
| `promote <name> --emit-decisions <f> [--propose]` | Write the promotion's conflicts as a decisions file; nothing is promoted |
| `promote <name> --decisions <f> --reviewer <who> [--actor <id>] [--dry-run]` | Promote with every conflict decided, in one transaction that records the reviewer and the file's hash |
| `drop <name>` | Close the fork; its facts remain as history, the name is not reusable |

A promotion that stops on conflicts is finished the same way as a share
merge: emit the decisions, show them (`quipu merge show <f>`), record each
choice (`quipu merge resolve <f> <row> --choose <choice> --by <who>`), then
promote with `--decisions`. The file binds each conflicting slot on both
sides, so a change to either after it was emitted refuses the apply. The
same file applied twice reports `already-applied` and writes nothing.

Reads: `--fork <name>` on `quipu read`, or the `fork` field on
`POST /query` / `quipu_query`. Unknown and dropped forks are refused
loudly — never a silent fall-through to ROOT.

### `quipu db attach --list`

List the databases mounted alongside this store — the `[[quipu.attachments]]`
layers (see [Configuration](../getting-started/configuration.md#attachments))
and deep freeze's archives, which no config declares.

```bash
quipu db attach --list --db my.db
```

Output is `alias`, `path`, and mount mode (always `ro`), tab-separated. A
declared layer that could not be mounted refuses the open instead of appearing
here, so everything listed is genuinely composed.

### `quipu db respace`

Move a store into a fresh term space so it can be attached to another store
without id collisions. Reads the source read-only; writes a new file.

```bash
quipu db respace --into 7 --out respace.db --db my.db
```

`--into` takes an integer term space and `--out` is required.

### `quipu db migrate-inferred`

Move the facts that the reasoner or OWL materialization derived out of their
premise graphs into the companion inferred graphs. Run it once on a store
written before those graphs existed. It takes no options and records the move as
ordinary transactions, so history is kept.

### `quipu events refusals`

Count refused writes by the `gate` each `write.refused` event recorded (for
example `shacl`, `policy`, `authority`, `owl` or `placement`; an event without
one counts as `?`) — the incident-rate denominator. The output is an aggregate
table with a total, not a list of events. Reads the `write.refused` events
the write gates record; the raw events are served by
`GET /events?types=write.refused`. See the REST API reference for what a
refusal event records (metadata only, never the refused bodies) and the
speculate exclusion.

The counts cover the retained event log only. Event retention (default 30
days, `[quipu.events] retention_days`) prunes older events, so the output
ends with the timestamp of the oldest retained event the counts start from.
That line is omitted when no refusals are recorded (the command then prints
`no refused writes recorded`) or when the timestamp cannot be read.

```bash
quipu events refusals --db my.db
```

### `quipu graph import <db>`

Import another quipu database's ROOT graph as a named graph in this store.

```bash
quipu graph import other.db --as urn:import:other --db my.db
```

### `quipu migrate-vectors`

Migrate stored embeddings from the SQLite vector table to LanceDB, the only
supported direction (`--from sqlite --to lancedb`, also the defaults). Requires
the `lancedb` feature. `--dry-run` still opens the store; it reports how many
vectors would be migrated without writing the LanceDB table.

```bash
quipu migrate-vectors --from sqlite --to lancedb --dry-run --db my.db
```

### `quipu hook session-capture` and `quipu hooks`

quipu ships one agent hook: a Stop hook that asks the agent, once per session,
whether the session produced durable knowledge worth writing as an episode.
The agent may act or reply `skip`; the hook never blocks a second stop.

```bash
quipu hooks bundle                      # print the hook bundle (schema st.hook-bundle/1)
quipu hooks install --harness claude    # merge into ~/.claude/settings.json
quipu hooks install --harness codex     # merge into $CODEX_HOME/config.toml (default ~/.codex)
quipu hooks status                      # exit 1 unless every harness has the hook
quipu hooks uninstall                   # remove only quipu's hook
```

With no `--harness`, both harnesses are written. `--project` writes
`./.claude/settings.json` or `./.codex/config.toml` instead. Install is
idempotent, leaves every other hook in place, and keeps the previous file as
`<file>.bak-quipu`. When a shantytown registry answers (`st ops hooks list`),
install and uninstall register the bundle with `st` instead, which renders it
into every role's settings; pass `--no-st` to write the harness config directly.
Registry install and uninstall ignore `--harness`: the registry renders the
bundle for both harnesses. Registry `status` prints the registry's configured,
live and firing counts, but its exit code depends only on every item being
configured, not on whether the hook is live or has fired.

The hook asks; it does not write. The authentication steps in its message are
instructions for the agent, not requests the hook performs.

The hook itself, `quipu hook session-capture`, reads the Stop-hook JSON on
stdin and prints at most one response. It always exits 0, and every failure is
silence rather than a malformed response. Its guards, in order:

1. **Scope.** The crew comes from `GT_CREW`, else from a `.../crew/<name>/...`
   working directory. An unidentified crew is never interrupted.
   `QUIPU_HOOK_CREWS` (space-separated, default `*`) narrows the scope.
2. **Loop guard.** `stop_hook_active: true` means the hook already fired this
   turn, so it stays silent.
3. **Once per session.** A `solicited-<session_id>` marker in the state
   directory. Markers older than two days are reaped.
4. **Durable denominator.** Each solicitation appends
   `{ts, session_id, crew}` to `solicit-log.jsonl` before it is sent. If that
   append fails the hook stays silent, so the log can never undercount.

| Variable | Default | Meaning |
|---|---|---|
| `QUIPU_SERVER` | `http://127.0.0.1:3030` | Server URL named in the message |
| `QUIPU_HOOK_GROUP` | `default` | Episode `group_id` named in the message |
| `QUIPU_HOOK_CREWS` | `*` | Crews the hook may interrupt |
| `QUIPU_HOOK_STATE_DIR` | `~/.quipu-hook` | Markers and `solicit-log.jsonl` |
| `GT_CREW` | (unset) | The crew name, when the cwd does not carry it |

The message prefers authenticated Quipu MCP tools or the deployment's gated
graph-extract helper. For HTTP fallback, `/search` stays open, but `/shapes`
vocabulary reads require a bearer just like `/episode` and `/propose`.
The agent resolves a non-empty `QUIPU_AUTH_TOKEN`, then
`QUIPU_AUTH_TOKEN_FILE` or the configured client token file. A missing
credential stops the request before HTTP; it is not a reason to send an
unauthenticated probe. Credentials stay server-side where possible and must
never be printed. Requests carry `X-Quipu-Client: session-capture`. The gated writer
also derives the structured agent, harness, model, session and host headers from
the deployment's environment-based formatter. A client label and free-text source
alone do not supply these fields. Never type or guess missing values: keep capture
pending and report the gap before HTTP. These declarations describe provenance;
they do not authenticate the caller. The act rate is
`episodes whose source carries the session id / lines in solicit-log.jsonl`.

### `quipu graph create` and `quipu graph label`

```sh
quipu graph create urn:example:jobs --actor urn:example:agent --db tutorial.db
quipu graph label urn:example:jobs --label '{"kind":"operational","freshness":"fresh"}' --db tutorial.db
quipu graph list --json --db tutorial.db
```

Both verbs call the same handlers as MCP/REST. `--timestamp <RFC3339>` pins the
creation/declaration time; otherwise current UTC is used. `--actor` is declared
provenance, not authorization. Create is idempotent and preserves the original
provenance. Label fields match `quipu_graph_label`, including trust, policy,
durability and validity bounds. JSON listing exposes creation and all labels;
the existing tab-separated listing remains the default.

`graph overlay-create`, `graph overlay-write`, and `graph overlay-compose`
accept `--input '<JSON object>'` using the corresponding MCP tool input fields.
For the complete new-class write recipe, see
[named graphs through MCP](../recipes/named-graph-mcp.md).

### `quipu signer` — local operator registration

`enroll` records a public WebAuthn signer with its own HTTPS origin, relying
party, human identity, expiry and explicit graph allowlist. Repeat `--graph`
for each allowed graph. It never enables writes or protects a graph.
The global `--db` option may precede or follow the signer subcommand. Option
values are consumed literally: an actor named `--db` does not select a store.

```bash
quipu signer enroll --credential-id B64URL --cose-key B64URL --scheme webauthn-eddsa --origin https://signer.example.org --rp-id signer.example.org --actor operator@example.org --graph https://example.org/answers --expires-at EPOCH --db store.db
quipu signer status --db store.db
quipu signer gateway-grant packet.json --db store.db
quipu signer gateway-status grant-id --db store.db
quipu signer revoke B64URL --db store.db
quipu signer enable --db store.db
quipu signer disable --db store.db
quipu signer protect-graph https://example.org/answers --db store.db
```

Compare the displayed fingerprint with the enrolling device. `status` returns
JSON including the store switch, each signer's scope, expiry, revocation,
counter and fingerprint. It does not export keys. Revoked IDs cannot be reused;
rotation enrolls a new ID. `protect-graph` is permanent: ordinary writes to that
graph are refused afterward. It is an explicit operator action, independent
of enrollment and the store switch. The HTTP transport also requires its own
`attest_http` switch. No command enrolls through HTTP or activates a browser;
store-file access remains the operator authority. Existing domain-specific
registries are retained separately during migration.

`gateway-grant` applies an operator packet containing a one-shot transport grant
and a complete representative proposal, then reads the retained policy back. The
packet must be a bounded regular Unix file owned by the invoker or root,
without symbolic links, hard links or group/other write permission. Malformed
packets refuse before opening a store. Active grants require an enrolled
signer and exact graph-instance observations. Their lifetime is at most
15 minutes by default, configurable with `attest_gateway_max_lifetime_secs` in `[quipu.server]`
up to seven days. Pattern grants also cannot
outlive their request manifest. A higher revoked revision withdraws the grant live, including after
expiry. The command grants no ordinary graph write authority and changes
neither signer enrollment nor the signing switch. See the
[attestation gateway contract](rest-api.md#dedicated-attestation-gateway-credentials).
After an uncertain apply result, use `gateway-status` to inspect that exact
retained grant before any retry. A status read never repeats the apply.

### `quipu trust-root`

Enroll the first human signing key of a store. See
[security and access](../concepts/security-and-access.md) for what that key protects.

| Subcommand | Description |
|------------|-------------|
| `challenge --verifier <name> --public-key <hex>` | Print the exact bytes to sign |
| `bootstrap --verifier <name> --public-key <hex> --pop-signature <hex> [--attests <policy>]` | Enroll the key; `--attests` is repeatable. Refused once a human key was ever enrolled |
| `status` | List the enrolled keys and the registrations without an endorsement |

The options in square brackets are optional; the others are required.

### `quipu deck`

Configure the Decision Deck, where an enrolled person signs a decision with
WebAuthn. These commands act on the store file and have no HTTP route. The
[deck routes](rest-api.md#decision-deck-post-deckpresent-post-deckattest-post-deckreceipt)
also need `[quipu.server] deck_http = true`.

| Subcommand | Description |
|------------|-------------|
| `configure --origin <url> --rp-id <host> --actor <who> --author <curator>` | Install the one scope of this store. It cannot be changed later and starts disabled |
| `enroll --credential-id <b64url> --cose-key <b64url> --scheme <scheme> --expires-at <epoch>` | Record a public credential and print its fingerprint; `<scheme>` is `webauthn-es256` or `webauthn-eddsa` |
| `enable` / `disable` | Turn the deck on or off in this store |
| `revoke <credential-id>` | Revoke one credential |
| `status` | Show the scope, the switch and each credential |

All the options shown are required.

### Required recipient profile for project bundles

A producer can declare an exact, reviewed recipient profile when sharing:

```bash
quipu share --project --require-profile seeds-v0.22.1@30e17964 --require-profile-sha256 "sha256:<64-lowercase-hex>"
```

The optional `manifest.json` member `required_profile` contains `reference`
(the exact recipient shapes registry name, including the released version/ref)
and `digest` (`sha256:` of the exact reviewed Turtle file bytes). The declaration
is sealed by `share_id`. It is a prerequisite, not authority to install policy.
The same optional declaration is available to share API/library producers.

Before staging an import, Quipu requires exactly one current local shape set
with that name and byte digest. Missing, different, malformed or ambiguous
profiles refuse without staging graph data or a review record. The error names
the explicit setup step: verify the released profile file's SHA256, then run
`quipu shapes load <reference> <verified-profile.ttl> --db <recipient-db>`
through the recipient's governed shapes path. Then retry the ordinary
`quipu load .quipu/graph --db <recipient-db>`. No profile is downloaded,
installed, trusted or promoted automatically; there is no bypass flag.

Without the declaration, existing import/quarantine behavior is unchanged.
An off-vocabulary bundle still quarantines; its carried shapes never become
recipient policy merely because they arrived with data.
