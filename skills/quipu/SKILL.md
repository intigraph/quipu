---
name: quipu
description: >-
  Query the Quipu knowledge graph before you act — what your graph already knows about a
  service, container, item, or agent, and what the graph is NOT to be trusted about.
  Portable: shell + HTTP to ${GRAPH_URL} only, runs from any LLM agent, no framework.
  Triggers on "query before you act", "what do we know about an entity", "ask quipu", "check the
  ontology", "blast radius", "what depends on X", "what runs on X", or before starting any item
  that names an entity. To ADD knowledge use graph-extract; to map the whole graph use
  graph-report. This skill is the read path.
allowed-tools:
  - Bash
  - Read
---

# quipu — query before you act

Your operational memory is an RDF graph at `${GRAPH_URL}`. It knows which services depend on
what, which host runs which container, what broke before and why. **Before you start a work item,
ask the graph about the entities the item names.** That is the whole skill.

This is the **read** path. Its two siblings:

- **[graph-extract]** — *write*. Add knowledge (`POST /episode`). Do not hand-roll ingestion; use it.
- **[graph-report]** — *orient*. Map the whole graph (god nodes, communities, surprises).

The examples use the base IRI `http://aegis.gastown.local/ontology/` (prefix `a:`), the example
namespace used throughout Quipu's own docs and tests. **Replace it with your graph's base IRI.**

## Search confidence before using context

Ranked `/search` candidates are not proof that an answer exists. With the
`quipu-context/v1` response contract, render **NO CONTEXT** and the bounded reason
when `insufficient_context` is true; do not quote or inject the diagnostic
`results`. When it is false, use only `context_results`, retaining each hit's
source and `valid_from`. An admitted historical fact is not current state or a
verified cause. A missing/unknown contract, malformed response or failed request
is **UNKNOWN**, not zero hits and not permission to use the nearest candidate.

A raw cosine at or above the provisional 0.52 floor admits a row even when it
shares no words with the query. Pure semantic search admits nothing below the
floor. In the other modes, a row without a passing cosine needs keyword
evidence: the first query term and enough of the other terms. Every path requires
an exact match for each explicit identifier, and neither rank nor a fused score
alone admits context. The floor has a narrow measured margin, so an unrelated
subject in the same domain can pass it. Check that each admitted row is about
your entity before you rely on it. See the REST API search contract for the
explicit reasons and limits. Do not lower a floor or retry queries merely to
obtain a hit.

## Search scope and query shape

- **A search without a graph selector covers only the default scope.** The response's
  `search_scope.graphs` lists exactly which graphs it reached. NO CONTEXT from that search says
  nothing about any named graph missing from that list. Check the list before you report that the
  graph has no answer.
- **Agent memory usually lives in a named graph.** If your agents record directives, decisions or
  references with Camayoc (`cy record`), those records sit in a Camayoc plane graph such as
  `https://camayoc.local/plane/crew/declared`. Whether a search with no selector reaches that
  graph depends on the effective default scope, in this order: a configured `search.default_graphs`
  list, then `search.default_graph_scope` (`all` or `root`), then the store's persisted policy
  (`all` on stores created with it, ROOT on legacy stores). `search.exclude_graphs` removes graphs
  from every scope. The response's `search_scope.graphs` is the evidence of what was reached. Read
  memory with `cy recall`, or choose the graph explicitly:

  ```bash
  curl -s ${GRAPH_URL}/search -X POST -H 'Content-Type: application/json' \
    -d '{"query":"billing-api directive deploy","mode":"keyword","graph":"https://camayoc.local/plane/crew/declared"}'
  ```

  Over MCP, pass the same `mode` and graph IRI to `quipu_search`. The explicit IRI selects
  just that plane even when the default is ROOT. If `exclude_graphs` excludes the plane,
  the single-graph request fails.

- **For a cross-graph search**, `"graph":"all"` (or `"all_graphs":true`) selects ROOT and
  all registered named graphs except those in `exclude_graphs`.
- **For one graph, use its IRI, never a provenance group name.** A group such as `${GRAPH_GROUP}`
  labels who wrote an episode; it is not a graph and is refused as an invalid IRI. List graphs
  with `quipu_graph_list` (or `GET /graphs`) when you do not know the IRI.
- **Query shape: 3 to 5 terms, entity first.** Write `billing-api postgres outage`, not a
  sentence or a long keyword list. Every extra term dilutes the embedding, and long keyword lists
  land just under the similarity floor, so they come back as NO CONTEXT even when the fact exists.
  Name the entity first: a row admitted on keyword evidence must contain the first term. A row
  whose cosine passes the floor need not, so check its subject yourself.

## Essential Principles

1. **A PREFIX declaration is REQUIRED.** Bare `rdfs:label` or `a:depends_on` is a hard parse error
   (`SPARQL parse error: ... Prefix not found`) — the endpoint declares no prefixes for you. This is
   the single most common way a first query fails. Copy the prefix block below every time.

2. **Keep the SPARQL on ONE line, or encode it with `jq`.** A JSON string cannot contain literal
   newlines, so the natural pretty-printed `-d '{"query":"\n  PREFIX ..."}'` fails with
   `control character (\x00-\x1f) found while parsing a string` — a JSON error that says nothing
   about SPARQL, so it reads like the graph is broken when it's just the quoting. SPARQL ignores
   whitespace; one long line is fine. For long queries use the heredoc + `jq` form in step 2.

3. **The response shape is content-negotiated — pick the one that fits.** The `/query` endpoint
   honours the `Accept:` header:
   - **Default / no `Accept` / `application/json`** — Quipu's own compact shape:
     `{"count":N,"rows":[{"var":"value"}],"variables":[...],"truncated":bool}` — flat rows, values
     already unwrapped. `ASK` returns `{"result":true}`; `CONSTRUCT` returns
     `{"count":N,"triples":[{subject,predicate,object}]}`. Convenient, but **lossy**: a literal that
     looks like a URL is byte-identical to a real IRI, and datatypes/language tags are dropped — so
     don't infer "this is a node" from a value that starts with `http`.
   - **`Accept: application/sparql-results+json`** — standard **W3C SPARQL 1.1 Results JSON**:
     `{"head":{"vars":[...]},"results":{"bindings":[{"var":{"type":"uri"|"literal","value":...}}]}}`.
     Use this when you need to tell an IRI from a literal — the `type` field disambiguates what the
     default shape flattens away. `results.bindings[].value` **does** exist on this path.
   - **`Accept: text/turtle` / `application/n-triples`** (CONSTRUCT only) — RDF serialization.
   Note: even the standard JSON path may not carry datatype/language tags faithfully, so for
   datatyped or tagged literals treat values as strings, not typed RDF terms.

4. **One real thing can be many nodes — never trust a clean-looking answer.** Unless your
   deployment resolves entities, the same database can exist as several nodes with different
   spellings. A blast-radius query then returns a **subset that looks exactly like a complete
   answer**. This is worse than an error, because an error tells you it failed. Always widen with
   a `regex` label scan first.

5. **Ask the graph to show its work.** Counts drift — a live graph gains facts all day. Ship
   *queries*, not remembered numbers. If you need a number, re-run the query; do not quote one from
   a doc or a work item (including this file).

## Workflow

### 1. Cheapest first — semantic search

You rarely know the exact IRI. Start here; it is one call and needs no SPARQL:

```bash
curl -s ${GRAPH_URL}/search -X POST -H 'Content-Type: application/json' \
  -d '{"query":"postgres database server"}'
```

Returns scored hits with a `text` summary and the real `entity` IRI, shaped like:
`{"count":10,"results":[{"entity":"http://aegis.gastown.local/ontology/postgres.service",
"score":0.647,"text":"postgres.service. Primary database for the billing API. ...",
"valid_from":"..."}]}`

REST `results` are diagnostic candidates. Consume only admitted `context_results`
under the `quipu-context/v1` contract; a missing or malformed contract is UNKNOWN.
Keep each admitted hit's `graph`, `entity` and validity provenance into step 2.

#### Check search coverage before drawing conclusions

New stores search ROOT plus locally registered named graphs by default; legacy
stores retain their persisted ROOT-only default. Inspect `search_scope.default`,
`default_source`, `graphs`, `excluded_graphs` and `default_graphs_unregistered`.
Parallel execution changes neither the stored default nor read authority.
Connected here means local registered graphs, including registered attachments;
remote federation endpoints are `not_searched`, not successful empty sources.

Use `{"query":"postgres","graph":"urn:example:project"}` for one registered
graph, `graphs: [iri, iri]` for a union, or `all_graphs: true` for local discovery.
Use `graph: "urn:quipu:graph:root"` deliberately for ROOT only. Configured
`search.exclude_graphs` applies even to explicit targets; exclusions are retrieval
policy, not tenant authorization. Unknown targets and emptied selections refuse.
Do not remove exclusions or broaden deployment configuration to bypass a refusal.

Preserve graph-plus-entity identity: keyword unions and parallel search can return
the same entity IRI separately from different graphs. Each hit retains its own
text and provenance. Semantic vectors remain entity-scoped, so graph membership
does not certify graph-local text isolation. Do not claim tenant isolation from
search selectors or these result identities.

Inspect `search_scope.shards` readiness/status and `partial` when present.
`index_completeness: "not_certified"` does not establish complete retrieval.
Named-only semantic vectors need bounded `/embed_backfill_graph` preparation;
keyword search needs a completed lexical backfill. NO CONTEXT under incomplete
coverage never establishes global absence. See the book's
[named-graph guide](https://intigraph.github.io/quipu/concepts/named-graphs.html)
for readiness, scope configuration, explicit `GRAPH` queries and staged promotion.
A graph can remain named and searchable without adoption into ROOT; importing a
share stages and validates it, while `import promote <share-id>` is a separate
authorized admission into ROOT with provenance and read-back.

### 2. SPARQL — two forms that work

**Short query — one line** (copy-paste, no dependencies). Note the escaped `\"` inside the JSON:

```bash
curl -s ${GRAPH_URL}/query -X POST -H 'Content-Type: application/json' \
  -d '{"query":"PREFIX a: <http://aegis.gastown.local/ontology/> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> SELECT ?s ?l WHERE { ?s rdfs:label ?l . FILTER(regex(?l, \"postgres\", \"i\")) } LIMIT 20"}'
```

**Long query — heredoc + `jq`** (readable, handles quotes/newlines correctly). Prefer this once a
query outgrows one line:

```bash
read -r -d '' Q <<'SPARQL'
PREFIX a:    <http://aegis.gastown.local/ontology/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
PREFIX rdf:  <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
PREFIX prov: <http://www.w3.org/ns/prov#>
SELECT ?s ?l WHERE { ?s rdfs:label ?l . FILTER(regex(?l, "postgres", "i")) } LIMIT 20
SPARQL
curl -s ${GRAPH_URL}/query -X POST -H 'Content-Type: application/json' \
  -d "$(jq -n --arg q "$Q" '{query:$q}')"
```

The heredoc is quoted (`<<'SPARQL'`) so the shell leaves `?s` and `$` alone, and `jq` does the JSON
escaping — so you write plain `"postgres"` instead of `\"postgres\"`.

In the example namespace **classes and instances share the base** (`a:LXCContainer` the class,
`a:db-host-1` the instance).

### 3. Find every node for your entity — do this before any traversal

```sparql
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT ?s ?l WHERE { ?s rdfs:label ?l . FILTER(regex(?l, "<thing>", "i")) } LIMIT 20
```

If this returns several nodes for one real-world thing (it often does), **every** subsequent
query must account for all of them. For example, a `regex "postgres"` label scan might return
`a:postgres`, `a:Postgres`, `a:postgres.service` and the host `a:db-host-1` — four nodes, one
database.

### 4. What is this thing / what do we know about it

```sparql
PREFIX a: <http://aegis.gastown.local/ontology/>
SELECT ?p ?o WHERE { a:postgres.service ?p ?o }
```

`rdfs:comment` carries the prose an earlier agent wrote. `prov:wasGeneratedBy` points at the
*episode* that asserted the fact — follow it to learn *when and why* something was recorded.

### 5. Traversal — property paths work

`depends_on+` (transitive) should return at least as much as plain `depends_on`, and alternation
`depends_on|runs_on` returns the sum of both. So blast-radius queries are viable:

```sparql
PREFIX a: <http://aegis.gastown.local/ontology/>
SELECT ?dependent WHERE { ?dependent a:depends_on+ a:db-host-1 }
```

Re-run the pair below yourself to confirm paths work on your deployment before relying on one:

```sparql
SELECT (COUNT(*) AS ?n) WHERE { ?s a:depends_on  ?o }   # plain
SELECT (COUNT(*) AS ?n) WHERE { ?s a:depends_on+ ?o }   # transitive — must be >= plain
```

**But read Limit (a) before you believe the result.** If the edges were recorded against
`a:db-host-1`, the query above finds `billing-api` there and returns `0` for `a:postgres`. Same
real-world thing, different node, opposite answer.

### 6. What predicates exist (the graph's actual vocabulary)

Do not guess relationship names — ask:

```sparql
SELECT ?p (COUNT(*) AS ?n) WHERE { ?s ?p ?o } GROUP BY ?p ORDER BY DESC(?n) LIMIT 20
```

The `prov:`/`rdfs:`/`rdf:` predicates are structural; the rest are your domain vocabulary
(`runs_on`, `depends_on`, `owns`, ...). The graph-extract skill's taxonomy reference lists the
entity types and relationships it writes.

### 7. Graph size / liveness

```bash
curl -s ${GRAPH_URL}/stats     # {"entities":N,"facts":N,"predicates":N}
curl -s ${GRAPH_URL}/report    # nodes, edges, communities, hubs, suggested_questions
```

## Limits — say these out loud before you trust an answer

They are the difference between using the graph and being misled by it. Check each one against
your own deployment; the examples describe what one deployment found.

**(a) Entity resolution may not be running.** If it is off, one real thing is many nodes, as in
step 3. Consequence: `?x depends_on+ a:postgres` can return **0** while
`?x depends_on+ a:db-host-1` returns **billing-api**. A blast-radius answer is then a *subset
presented as a whole* — for triage that is worse than no answer. **Mitigation:** always run the
step-3 label scan and union across every node you find.

**(b) Do not assume a schema checked what you read.** Ask whether shapes are loaded and enforced
(`POST /shapes`) before treating a fact as validated. In one deployment the shape list came back
empty, so nothing constrained what had been written.

**(c) Do not assume an alias layer.** Check that `owl:sameAs` (or your deployment's distinctness
predicate) is actually populated before relying on it to answer "what else is this same thing".

**(d) The pattern behind (a)–(c):** a capability is present, its flag defaults off, the deployed
config never sets it, and every surface signal reports healthy. An endpoint that answers is not an
endpoint that acts. Ask any capability to show its work — `count > 0` — before believing it.

**(e) Asking "what is MISSING?" — the engine may refuse the obvious idioms, and a careless client
turns the refusal into a clean answer.** Observed on Quipu 0.13; re-check on your version. The
SPARQL engine did **not** support:

```text
FILTER NOT EXISTS { ... }     FILTER(?x IN (...))     VALUES ?x { ... }     MINUS { ... }
```

Each returns **HTTP 400** with `{"error": "unsupported ..."}` and **no `"rows"` key**. The server is
honest — *your client is where the lie gets made*:

```python
rows = d.get("rows", [])        # ← a 400 refusal becomes []  →  "0 results, graph is clean"
```

**Check the status code** (it is 400 — that alone catches all four), or check for an `error` key
**before** reading `rows`. An errored query is not a *zero* result, it is *no* result.

Use the supported negation idiom instead, and check it: the nodes it returns plus the nodes that do
have the predicate should add up to the entity count from `/stats`.

```sparql
PREFIX a: <http://aegis.gastown.local/ontology/>
SELECT ?s WHERE { ?s ?p ?o . OPTIONAL { ?s a:runs_on ?x } FILTER(!bound(?x)) }
```

> **A gap-detector that has never returned a row is indistinguishable from a broken one.** Run a
> positive control on a predicate you can *prove* most nodes lack, and confirm it returns rows,
> before you believe a zero.

## When to use

- **Before starting any work item** — search the entities it names (step 1). Two minutes here
  beats rediscovering a dependency the graph already knew.
- **Before touching a service** — blast radius (step 5), then widen per Limit (a).
- **When an item references history** ("this broke before") — the `rdfs:comment` + episode trail.

## Adding knowledge

Use **[graph-extract]** (`POST /episode`, group `${GRAPH_GROUP}`). Do not hand-roll a POST — it
handles node/edge shape, provenance, and the taxonomy. Knowledge that only reaches a document is
lost to the next agent; it has to reach the graph.

[graph-extract]: https://github.com/scbrown/camayoc/tree/main/skills/graph-extract
[graph-report]: https://github.com/scbrown/camayoc/tree/main/skills/graph-report

## Reconciling a failed merge (recipe)

A merge that stopped on a conflict (exit 2 from `quipu merge` or `quipu git-merge`,
"promotion held" from `quipu fork promote`) has written nothing. Do not retry it, and do not
edit data to make the conflict go away. Reconcile it:

```bash
# 1. Emit, with mechanical proposals (pick the line for the merge you ran)
quipu merge shares/incoming --emit-decisions /tmp/d.json --propose
quipu fork promote triage --emit-decisions /tmp/d.json --propose
quipu git-merge topic                      # Git: writes <pendant>/decisions.json itself

# 2. Show the user the standard layout, unedited (md for chat, text for a terminal)
quipu merge show /tmp/d.json --format md

# 3. Record each answer, or your own choice where the rules below allow it
quipu merge resolve /tmp/d.json d1 --choose theirs --by steve

# 4. Dry run, apply, verify
quipu fork promote triage --decisions /tmp/d.json --reviewer steve --dry-run
quipu fork promote triage --decisions /tmp/d.json --reviewer steve
quipu merge show /tmp/d.json               # 0 undecided; re-applying reports already-applied
```

Over MCP: `quipu_merge_decisions` (`propose: true, present: true`; `fork` for a fork), paste
`presentation` to the user, `quipu_merge_resolve` per answer, then `quipu_merge_apply` with
`dry_run: true` and again without it.

**When you may decide alone:** every `changed_by` on the row is an agent and you take the
`suggest`ed choice. Say so in one line ("d1: took theirs, both sides were triage agents").
**Ask instead** when a person wrote either side, when you cannot tell, for `value` or `both`, and
for every `sh:maxCount` conflict on human-owned data. Ask once, for all undecided rows, with the
numbered choices from the layout, and record each answer with `--by <the person>`. A `stale`
refusal means something moved: emit again and re-ask; never edit hashes.

Full page: [Reconciling a failed merge](https://intigraph.github.io/quipu/sharing/reconcile.html).

## Agent primer

The block below is `quipu prime --static` with headings shifted down one level. With the CLI
installed, `quipu prime` prints it plus a live summary of the local store.

<!-- BEGIN quipu prime: generated from src/primer.md; regenerate with QUIPU_BLESS_GOLDENS=1 cargo test --test prime_sync -->
### Quipu agent primer

#### What Quipu is

Quipu is a knowledge graph for agents: RDF facts in one SQLite file, queried with SPARQL.
Writes are checked against SHACL shapes, so the graph refuses data its vocabulary does not allow.
Every fact keeps its transaction and valid time, so you can ask what was true at any point.
ROOT is the default graph for SPARQL; named graphs hold scoped knowledge and are selected explicitly.
Search has its own default scope policy, so an omitted search scope may reach more than ROOT.
`quipu` (alias `qp`) works on a local store; `quipu mcp` and `quipu-server` serve the same tools to agents.
`quipu mini` manages owner-bound proposal files through register/materialize,
status, merge, receipt and retire. A trusted local owner map supplies authority;
argv never accepts a home path or credentials. Preview and decision files refuse.

#### Query first

1. Before you act on an entity, ask the graph what it already knows: `quipu search`, then `quipu read`.
2. Prefer stored queries (`quipu_ask`) over hand-written SPARQL when one fits.
3. Declare every PREFIX; the endpoint declares none for you.
4. Name the dataset: SPARQL reads ROOT unless you pass a graph (`FROM`, `FROM NAMED`, or the `graph` field).
   Search without a selector uses the configured or stored default (`all` on new stores, ROOT on legacy stores),
   minus `exclude_graphs` and `exclude_graph_prefixes`. Pass `graph` (an IRI or `"all"`), `graphs` or `all_graphs` to choose explicitly.
5. Treat an empty or failed answer as unknown, not as proof of absence.
   A search covers only the graphs in `search_scope.graphs`; its NO CONTEXT says nothing about other named graphs.
   `graph` takes a graph IRI or `"all"`, never a provenance group name. Search with 3 to 5 terms, entity first.
6. Write only facts you can source, through a validated path (`knot`, `episode`), never by editing the file.

#### Core commands

| Command | Use |
| --- | --- |
| `quipu prime` | Print this primer and a summary of the local store |
| `quipu read "<sparql>"` | Run a SPARQL query (`--valid-at`, `--tx` for time travel; alias `query`) |
| `quipu search "<text>"` | Search automatically with vectors when a provider is ready, keyword otherwise (`--mode` overrides) |
| `quipu model install` / `quipu model backfill` | Install the pinned default model explicitly; prepare existing ROOT subjects in bounded batches |
| `quipu cord --type <IRI>` | List entities, optionally of one type |
| `quipu impact <IRI>` | Walk what depends on an entity (`--remove` for a what-if) |
| `quipu unravel --valid-at <date>` | See the graph as it was at a point in time |
| `quipu explain <s> <p> <o>` | Trace a derived fact back to its premises |
| `quipu knot <file.ttl>` | Assert Turtle facts, validated against loaded shapes (alias `load`) |
| `quipu episode <file.json>` | Ingest a structured episode of nodes and edges |
| `quipu retract <IRI>` | Retract an entity's facts (history is kept) |
| `quipu validate --shapes <s> --data <d>` | Check data against shapes without writing |
| `quipu fluent append <request.json> --server <origin>` / `fluent current --server <origin> --graph <iri> --fluent <iri>` | Append observations or read current values over authenticated HTTP; requires loaded fluent declarations, never opens a local store |
| `quipu shapes list` | Show the SHACL shapes that guard writes |
| `quipu graph list` | List registered named graphs |
| `quipu stats` / `quipu doctor labels` / `quipu doctor search` | Store statistics, graph-label drift, and search readiness |
| `quipu store status` | Inspect native ownership; explicit `store adopt` / `store restore` mint a new epoch, while ordinary legacy opens remain INACTIVE |
| `quipu export` | Export RDF from ROOT or one graph |
| `quipu databook export` / `import` | One graph as a DataBook (Markdown + YAML + Turtle), and back; import never runs its queries |
| `quipu competency lint <pendant>` | Check contract schema and query/command syntax offline; execute nothing |
| `quipu share` / `quipu import` | Hand a graph to another store and verify one in |
| `quipu mcp` | Serve the MCP tools over stdio |

Run `quipu help <command>` for the exact syntax of any command.

#### MCP tools

| Tool | Use |
| --- | --- |
| `quipu_search` | Semantic, keyword or hybrid search for entities |
| `quipu_context` | Entities and facts around a natural-language question |
| `quipu_query` | SPARQL SELECT, with `valid_at` / `tx` time travel |
| `quipu_ask` | Run a stored, parameterized query by name (no name lists them) |
| `quipu_cord` | List entities by type or predicate |
| `quipu_impact` | Downstream walk from an entity, optionally counterfactual |
| `quipu_unravel` | Facts as they were at a point in time |
| `quipu_entity` | One exact IRI as JSON-LD |
| `quipu_explain` | Trace a derived fact back to its premises |
| `quipu_export` | RDF from ROOT, one graph, a provenance group or a CONSTRUCT |
| `quipu_resolve_entity` | Check for near-duplicate entities before writing |
| `quipu_shapes` | Inspect the loaded shapes and class vocabulary |
| `quipu_validate` | Validate RDF against shapes without writing |
| `quipu_knot` | Assert Turtle facts with SHACL validation |
| `quipu_episode` | Ingest an episode of nodes and edges |
| `quipu_set` | Set an entity's predicate to exactly one value |
| `quipu_retract` | Retract facts for an entity |
| `quipu_retract_episode` | Retract everything one episode contributed |
| `quipu_graph_create` | Register a named graph before writing to it |
| `quipu_graph_list` | List named graphs |
| `quipu_list_proposals` | List schema change proposals and their status |
| `quipu_stats` / `quipu_health` | Serving store statistics and liveness |

#### Writing safely

- Check `quipu_resolve_entity` (or search) first, so you extend an entity instead of duplicating it.
- Use types and predicates the loaded shapes define; a refusal names the violated shape.
- Give writes a timestamp and a source you can point back to.
- Schema changes go through proposals (`quipu propose submit`, `quipu_propose_schema_change`), not direct shape edits.

For a frozen signed archive mini, use `quipu mini promote --owner KEY --name NAME`
or `quipu_mini_promote`. Look up the same signed proposal before any resend.
Only an explicit absent result permits applying it. ROOT is excluded.

#### Reconciling a failed merge

A share merge, fork promotion or Git pendant merge that hits a conflict writes nothing and holds the slot.
Finish all three the same way:

1. Emit decisions with proposals: `quipu merge <share-dir> --emit-decisions f.json --propose`, `quipu fork promote <name> --emit-decisions f.json --propose`, or `quipu git-merge <ref>` (writes `<pendant>/decisions.json`). MCP: `quipu_merge_decisions` with `propose` and `present`.
2. Show the user `quipu merge show f.json --format md` (MCP: the `presentation` field) as printed; do not paraphrase it.
3. Record each choice: `quipu merge resolve f.json <row> --choose ours|theirs|base|both|value|defer --by <who>` (MCP: `quipu_merge_resolve`).
4. Apply with `--decisions f.json --reviewer <who>`, `--dry-run` first, on the same `quipu merge` or `quipu fork promote` command (MCP: `quipu_merge_apply`); for Git, `git add` the pendant and commit. Re-applying reports `already-applied` and writes nothing.

Decide a row yourself only when every side was written by agents and you take the suggested choice; record your agent id with `--by` and say so.
Otherwise ask the user once, for all rows, with the numbered choices: always when a person wrote either side or you cannot tell, for `value` and `both`, and for `sh:maxCount` conflicts on human-owned data.
If apply says the decisions are stale, emit again; never edit the file's hashes.
For interactive Git decisions, `quipu git-mergetool <pendant>/export.nt --by <who>` uses the same layout and resolver; quit or EOF leaves pending decisions unresolved.
Declared `.databook.md` files use `merge=quipu-databook` and the same `git-merge`, `merge show/resolve` and `git-mergetool` layout, with `<book>.databook.md.decisions.json` sidecars. `quipu databook-check` verifies immutable Git inputs and all result bytes without a store. The wrapper invokes `quipu databook-merge-driver` with the immutable snapshot context; do not configure it without that context.

#### Next steps

- Wire Quipu into your agent: <https://intigraph.github.io/quipu/getting-started/agent-setup.html>
- Full CLI reference: <https://intigraph.github.io/quipu/reference/cli.html>
- MCP tool reference: <https://intigraph.github.io/quipu/reference/mcp-tools.html>
- Reconciling a failed merge: <https://intigraph.github.io/quipu/sharing/reconcile.html>
<!-- END quipu prime -->
