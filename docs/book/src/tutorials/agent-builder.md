# The AI Agent Builder

Configure and verify the connection with [Agent Setup](../getting-started/agent-setup.md)
before following this workflow.

> "I want my agents to share structured knowledge."

You're building AI agents that observe the world and need to share what they
learn. One agent monitors deployments, another reads incident reports, a third
answers questions. They need a shared knowledge layer — structured, validated,
and queryable.

Quipu gives agents three things:

1. **Episodes** — structured write path for agent observations
2. **MCP tools** — native integration for LLM tool-use
3. **Temporal queries** — "what did the system look like yesterday?"

## Step 1: Agent Writes an Episode

An agent observes a deployment and records it as an episode — a batch of
nodes and edges with provenance.

Episodes name things rather than spelling out IRIs, so the server mints
every node, type and bare relation IRI under its configured **base
namespace**. Quipu has no default namespace; a server without one refuses
episode writes. The examples on this page assume the server was started
with:

```toml
[quipu]
base_ns = "http://aegis.gastown.local/ontology/"
```

See [Configuration](../getting-started/configuration.md) for where that
file lives. With it in place, `"type": "Deployment"` becomes
`<http://aegis.gastown.local/ontology/Deployment>`.

```bash
curl -s localhost:3030/episode -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "name": "deploy-v2.3",
    "source": "deploy-agent",
    "episode_body": "Deployed v2.3 of the API service to production",
    "group_id": "deployments",
    "nodes": [
      {
        "name": "api-v2.3",
        "type": "Deployment",
        "description": "API service version 2.3",
        "properties": {
          "version": "2.3.0",
          "environment": "production",
          "replicas": 3
        }
      },
      {
        "name": "api-service",
        "type": "Service",
        "description": "Core API service"
      }
    ],
    "edges": [
      {"source": "api-v2.3", "target": "api-service", "relation": "deploys"}
    ]
  }'
```

Response (abridged; `tx_id` depends on the store):

```json
{"tx_id": 14, "count": 19, "episode": "deploy-v2.3", "outcome": "created"}
```

The episode wrote 19 facts in a single transaction. Beside the two entities
(types, labels, descriptions, the three properties and the `deploys` edge),
`count` includes the episode's own provenance: an activity node
`ont:episode_deploy-v2.3` typed `prov:Activity`, with its label, the
`episode_body` as `rdfs:comment`, `prov:wasAssociatedWith "deploy-agent"`,
the `group_id`, a server-assigned `prov:generatedAtTime`, and a content hash,
plus a `prov:wasGeneratedBy` link from each node. The exact count is a
property of this payload, not a constant. `outcome` is `unchanged` when an
identical episode is sent again.

## Step 2: Another Agent Queries It

A Q&A agent needs to answer "what was deployed recently?" It uses the MCP
tool `quipu_query`:

```json
{
  "tool": "quipu_query",
  "input": {
    "query": "PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> SELECT ?name ?desc WHERE { ?d a <http://aegis.gastown.local/ontology/Deployment> . ?d rdfs:label ?name . ?d rdfs:comment ?desc }"
  }
}
```

Response:

```json
{
  "variables": ["name", "desc"],
  "rows": [
    {"name": "api-v2.3", "desc": "API service version 2.3"}
  ],
  "count": 1
}
```

## Step 3: Search by Meaning, Not Just Structure

Agents don't always know the exact IRI to query. The `quipu_search_nodes`
tool does natural language entity search:

```json
{
  "tool": "quipu_search_nodes",
  "input": {
    "query": "API service",
    "max_results": 5
  }
}
```

Response (abridged to one node):

```json
{
  "nodes": [
    {
      "iri": "http://aegis.gastown.local/ontology/api-v2.3",
      "label": "api-v2.3",
      "types": ["http://aegis.gastown.local/ontology/Deployment"],
      "summary": "API service version 2.3",
      "score": 1.0
    }
  ],
  "count": 3,
  "retrieval": {"mode": "lexical", "status": "degraded", "reason": "literal_matching_not_semantic"}
}
```

Ranking by meaning needs an embedding provider. Without one the tool falls
back to literal text matching and says so in `retrieval`: "API service"
matches the deployment, the service and the episode activity, while a
paraphrase such as "API deployment" matches nothing. Check
`retrieval.mode` before treating an empty result as absence.

For relationship search, use `quipu_search_facts`:

```json
{
  "tool": "quipu_search_facts",
  "input": {
    "query": "deploys",
    "max_results": 10
  }
}
```

## Step 4: Temporal Queries — What Changed?

An incident-response agent needs to see what the graph looked like before
a problem started. Add `valid_at` to any query:

```json
{
  "tool": "quipu_query",
  "input": {
    "query": "PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> SELECT ?name WHERE { ?d a <http://aegis.gastown.local/ontology/Deployment> . ?d rdfs:label ?name }",
    "valid_at": "2026-04-03"
  }
}
```

This returns only deployments whose valid time had begun by April 3. An
episode's facts become valid at the moment the server accepted the write,
so a deployment recorded on April 4 is absent here even if the agent knew
about it earlier. The agent can diff the two result sets to see what
changed. To ask what the store had *recorded* by an earlier point instead,
pass `tx` (the highest transaction to include) rather than `valid_at`.

## Step 5: Validate Agent Output

Agents make mistakes. SHACL shapes catch them before they pollute the graph.

Define what a valid Deployment looks like:

```turtle
@prefix sh:  <http://www.w3.org/ns/shacl#> .
@prefix ont: <http://aegis.gastown.local/ontology/> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

ont:DeploymentShape a sh:NodeShape ;
    sh:targetClass ont:Deployment ;
    sh:property [
        sh:path <http://www.w3.org/2000/01/rdf-schema#label> ;
        sh:minCount 1 ;
        sh:datatype xsd:string ;
    ] ;
    sh:property [
        sh:path <http://www.w3.org/2000/01/rdf-schema#comment> ;
        sh:minCount 1 ;
    ] .
```

Load the shapes, then include them in episode ingestion:

Save the shape above as `deployment.shapes.ttl` and send it inline with an
episode. `jq` encodes the multi-line Turtle as a JSON string:

```bash
jq -n --rawfile shapes deployment.shapes.ttl \
    '{name: "bad-deploy",
      nodes: [{name: "oops", type: "Deployment"}],
      edges: [],
      shapes: $shapes}' |
  curl -s localhost:3030/episode -X POST \
    -H "Content-Type: application/json" \
    -d @-
```

`oops` has a label (every episode node gets one) but no description, so it
has no `rdfs:comment` and the write is rejected with HTTP 400 and nothing is
stored:

```json
{
  "error": "SHACL validation failed: 1 violation(s)",
  "violations": ["Violation: MinCount(1) not satisfied (http://aegis.gastown.local/ontology/oops)"],
  "violations_truncated": false
}
```

Inline shapes add to the shapes already loaded in the store; they cannot
relax them.

## MCP Tool Reference

| Tool | Purpose |
|------|---------|
| `quipu_query` | Run SPARQL queries (SELECT, ASK, CONSTRUCT, DESCRIBE) |
| `quipu_knot` | Assert Turtle facts with optional SHACL validation |
| `quipu_cord` | List entities, optionally filtered by type |
| `quipu_unravel` | Time-travel query (by transaction or valid time) |
| `quipu_episode` | Ingest a structured episode |
| `quipu_search` | Vector similarity search |
| `quipu_hybrid_search` | Combined SPARQL filter + vector search |
| `quipu_search_nodes` | Natural language entity search |
| `quipu_search_facts` | Natural language relationship search |
| `quipu_validate` | Dry-run SHACL validation |
| `quipu_shapes` | Load, list, or remove SHACL shapes |
| `quipu_retract` | Retract facts about an entity |

See [MCP Tools Reference](../reference/mcp-tools.md) for full parameter details.

## Patterns for Multi-Agent Systems

### Shared ontology, independent episodes

Each agent writes episodes with its own `source` and `group_id`. The shared
ontology (types, relationships) is defined once via SHACL shapes. Any agent
can query the full graph.

### Agent as knowledge gardener

One agent periodically validates the graph against shapes, finds violations,
and either fixes them or files issues. See [The Knowledge Gardener](knowledge-gardener.md).

### Provenance tracking

Every episode records which agent wrote it. Query provenance:

```sparql
PREFIX prov: <http://www.w3.org/ns/prov#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>

SELECT ?entity ?episode
WHERE {
  ?entity prov:wasGeneratedBy ?ep .
  ?ep rdfs:label ?episode .
}
```

## Step 6: Derived Knowledge with the Reasoner

Agents write raw facts — "traefik runs on webproxy", "webproxy runs on
korimako". But other agents need to query *derived* facts — "traefik runs
on korimako" (transitively). Instead of making every consuming agent write
property path queries, use the reasoner to materialise derived facts that
every agent can query directly.

### Rules as Shared Infrastructure

Define rules once, and every agent benefits:

```turtle
@prefix rule: <http://quipu.local/rule#> .
@prefix ex:   <http://aegis.gastown.local/rules/> .

ex:agent_rules a rule:RuleSet ;
    rule:defaultPrefix "http://aegis.gastown.local/ontology/" .

# If A depends on B and B depends on C, then A depends on C
ex:depends_on_transitive a rule:Rule ;
    rule:id "depends_on_transitive" ;
    rule:head "dependsOn(?a, ?c)" ;
    rule:body "dependsOn(?a, ?b), dependsOn(?b, ?c)" .
```

### Reactive: Derive on Write

Reactive evaluation requires the `reactive-reasoner` feature, included in
the `full` build.

Agents write through the server, and the server is where reactive
evaluation lives. At startup `quipu-server` registers a reactive reasoner
over the rules stored in the shapes table, and loading rules through
`/shapes` swaps them in live. Store the rule file once:

```bash
quipu shapes load agent-rules agent-rules.ttl --db knowledge.db
```

Now when the deploy agent writes a new `dependsOn` edge through the server,
the transitive closure is re-derived as part of that write. The Q&A agent's
next query sees the full dependency chain without property paths, provided
it reads the companion inferred graph where derivations live (see below).

`quipu reason --reactive --rules agent-rules.ttl --db knowledge.db` is not a
substitute: it registers the observer in its own short-lived CLI process,
which exits straight away, so writes from any other process are not
re-derived.

### Pre-Flight Checks with Speculate

Before a deploy agent pushes a change, it can ask "what would this break?"
without actually modifying the graph:

```rust
// `store` has a ReactiveReasoner observer registered (see the Rule Builder),
// so the hypothetical removal re-derives inside the savepoint. The closure
// receives a read-only &Store: it queries, it does not evaluate.
let remaining = store.speculate(&removal_datums, timestamp, |s| {
    Ok(quipu::sparql_query(s, dependents_query)?.rows().len())
})?;

if remaining < current {
    println!("WARNING: removing the old version would drop {} dependents", current - remaining);
    // Agent can decide to proceed or alert a human
}
// Store is unchanged — safe to inspect before committing
```

The [Rule Builder](rule-builder.md#step-7-ask-what-if-with-speculate) has
the complete, tested version.

This is especially powerful in multi-agent systems: one agent proposes a
change, the reasoner evaluates the impact, and a separate agent decides
whether to approve it.

### Provenance for Derived Facts

Derived facts carry source tags like `reasoner:depends_on_transitive`, and
they live in a different graph from raw observations: the ROOT graph's
companion inferred graph, `<urn:quipu:graph:root#inferred>`. A plain query
over the default graph returns only direct dependencies. Compose both graphs
to get direct and transitively-derived dependencies together:

```sparql
PREFIX ont: <http://aegis.gastown.local/ontology/>

SELECT ?a ?b
FROM <urn:quipu:graph:root>
FROM <urn:quipu:graph:root#inferred>
WHERE {
  ?a ont:dependsOn ?b .
}
```

To tell them apart, query the graphs separately: `FROM
<urn:quipu:graph:root#inferred>` alone returns only derived edges. The
per-rule `source` tag is transaction metadata rather than a triple, so it is
not visible to SPARQL; [`quipu explain`](../reference/cli-commands.md#qp-explain)
names the rule that derived a given fact.

## What's Next

- [The Rule Builder](rule-builder.md) — write custom rules step by step
- [MCP Tools Reference](../reference/mcp-tools.md) — full tool docs
- [Knowledge Ingestion Recipe](../recipes/knowledge-ingestion.md) — batch patterns
- [REST API Reference](../reference/rest-api.md) — all HTTP endpoints
