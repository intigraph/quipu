# Knowledge Ingestion

Recipes for loading data into Quipu — from single triples to batch imports.

## Turtle Files (Bulk Load)

The fastest way to load structured data:

```bash
quipu knot infrastructure.ttl --db knowledge.db
```

With SHACL validation:

```bash
quipu knot infrastructure.ttl --db knowledge.db --shapes shapes/infra.shapes.ttl
```

With a specific timestamp (for valid-time):

```bash
quipu knot infrastructure.ttl --db knowledge.db --timestamp 2026-04-01
```

Via REST:

```bash
curl -s localhost:3030/knot -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "turtle": "@prefix hw: <http://example.org/homelab/> .\nhw:korimako a hw:Host ; hw:hostname \"korimako.example\" .",
    "timestamp": "2026-04-01",
    "actor": "bulk-import"
  }'
```

## Episodes (Agent Observations)

Episode node names, types and relations are minted into IRIs under the
server's `[quipu] base_ns`, which has no default: set it to an absolute IRI
ending in `/` or `#` (see [Configuration](../getting-started/configuration.md)),
or the episode is refused. When a vocabulary is loaded, the types and
relations must also be governed terms.

Episodes are the structured write path for agents. Each episode is a
transaction with nodes, edges, and provenance:

```bash
curl -s localhost:3030/episode -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "name": "discovery-run-42",
    "source": "prometheus-sd",
    "group_id": "monitoring",
    "episode_body": "Periodic service discovery sweep",
    "nodes": [
      {"name": "redis", "type": "Service", "description": "Cache layer"},
      {"name": "memcached", "type": "Service"}
    ],
    "edges": [
      {"source": "redis", "target": "korimako", "relation": "runsOn"},
      {"source": "memcached", "target": "palau", "relation": "runsOn"}
    ]
  }'
```

### Episode Fields

| Field | Required | Description |
|-------|----------|-------------|
| `name` | Yes | Episode identifier (becomes rdfs:label) |
| `nodes` | No | Array of entities to create (default: empty) |
| `edges` | No | Array of relationships (default: empty) |
| `source` | No | Agent/system that produced this |
| `group_id` | No | Logical grouping (e.g., "monitoring") |
| `episode_body` | No | Human-readable description |
| `shapes` | No | Inline SHACL shapes for validation |
| `replace_snapshot` | No | Atomically replace prior facts from this episode name; use for complete inventories |

### Node Fields

| Field | Required | Description |
|-------|----------|-------------|
| `name` | Yes | Entity name (used to generate IRI) |
| `type` | No | RDF type (e.g., "Service", "Host") |
| `description` | No | Human-readable description (rdfs:comment) |
| `properties` | No | Key-value map of additional properties |

### Edge Fields

| Field | Required | Description |
|-------|----------|-------------|
| `source` | Yes | Source entity name |
| `target` | Yes | Target entity name |
| `relation` | Yes | Predicate: a bare name lands in `aegis:` (e.g. `"runsOn"`); a declared prefix (`owl:sameAs`, `rdfs:seeAlso`, `rdf:`, `skos:`, `prov:`, `quipu:`, `xsd:`, `sh:`) or a full `<http://…>` IRI is emitted verbatim; anything else is a **400**, never a silent rewrite. See [REST API → edge `relation`](../reference/rest-api.md#post-episode). |

**Aliases / entity dedup.** `owl:sameAs` is the convention, and it is writable from
`/episode`. Reuse existing node names byte-for-byte, and check retrievability with
the reader's own query rather than trusting `count > 0`; the full recipe is in the
[REST API reference](../reference/rest-api.md#post-episode).

## Graphiti-Compatible Ingestion

For systems already using the Graphiti API format:

```bash
curl -s localhost:3030/episodes/complete -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "name": "flat-episode",
    "episode_body": "Ingested via Graphiti compat endpoint",
    "entity_nodes": [
      {"name": "svc-1", "entity_type": "Service", "summary": "A service"}
    ],
    "episodic_edges": [
      {"source_node_name": "svc-1", "target_node_name": "host-1", "relation_type": "runsOn"}
    ]
  }'
```

## Batch Patterns

### Multiple Turtle files

```bash
for f in data/*.ttl; do
  echo "Loading $f..."
  quipu knot "$f" --db knowledge.db
done
```

### Episodes from a JSON array

```bash
# episodes.json contains an array of episode objects
cat episodes.json | jq -c '.[]' | while read -r episode; do
  curl -s localhost:3030/episode -X POST \
    -H "Content-Type: application/json" \
    -d "$episode"
done
```

### Idempotent ingestion

The entity IRI is derived from the node name and the base namespace, so the
same name always addresses the same entity and repeated ingestion does not
create duplicate entities. Reusing a name does not by itself overwrite an
entity's earlier facts, though:

- An ordinary (additive) episode adds its facts. A different value for a
  multi-valued property is added alongside the old one, not substituted for
  it.
- Re-ingesting an episode with identical content is recognised by its content
  hash (`aegis:contentHash`) and writes nothing new.
- To replace what an earlier delivery of the same episode name asserted, send
  `"replace_snapshot": true`; the retractions and new assertions commit in one
  transaction.

## Validated Ingestion Pipeline

For production use, always validate:

1. **Load shapes first**:

    ```bash
    quipu shapes load infra infra.shapes.ttl --db knowledge.db
    ```

2. **Dry-run validate**:

    ```bash
    quipu validate --shapes infra.shapes.ttl --data new-data.ttl
    ```

3. **Ingest with shapes**:

    ```bash
    quipu knot new-data.ttl --db knowledge.db --shapes infra.shapes.ttl
    ```

If validation fails, the write is rejected and no facts enter the log. With an
explicit `--shapes` file, the CLI refuses on any reported result, including
Warnings and Info.

## MCP Tool Ingestion

For agents using MCP tools:

### Assert triples

```json
{
  "tool": "quipu_knot",
  "input": {
    "turtle": "@prefix hw: <http://example.org/homelab/> .\nhw:korimako a hw:Host .",
    "shapes": "@prefix sh: <http://www.w3.org/ns/shacl#> .\n@prefix hw: <http://example.org/homelab/> .\nhw:HostShape a sh:NodeShape ; sh:targetClass hw:Host ."
  }
}
```

`shapes` is optional; when given it must be parseable Turtle (the one-line shape
above is a minimal real example). Omit it rather than sending a placeholder.

### Ingest episode

```json
{
  "tool": "quipu_episode",
  "input": {
    "name": "agent-observation",
    "source": "my-agent",
    "nodes": [{"name": "x", "type": "Thing"}],
    "edges": []
  }
}
```

## Retraction (Removing Facts)

Retract all facts about an entity:

```bash
quipu retract "http://example.org/homelab/old-host" --db knowledge.db
```

Retract a specific predicate:

```bash
quipu retract "http://example.org/homelab/korimako" \
  --predicate "http://example.org/homelab/cpuCores" --db knowledge.db
```

Via REST:

```bash
curl -s localhost:3030/retract -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "entity": "http://example.org/homelab/old-host",
    "timestamp": "2026-04-04",
    "actor": "cleanup-agent"
  }'
```

Retractions don't delete data — they close the valid-time window. The
original facts remain in the log for audit and time-travel.

## Retaining a directive before evaluating its links

A Directive needs `trackedBy` a typed WorkItem and `governedBy` a typed Policy,
or one typed traceability evaluation date. Episode properties accept explicit
typed literal objects and absolute HTTP(S)/URN predicate IRIs:

```json
{
  "name": "retain-directive",
  "nodes": [
    {
      "name": "retained-decision",
      "type": "Directive",
      "properties": {
        "https://w3id.org/intigraph/quechua/ns#traceabilityDueAt": {
          "value": "2030-11-28T08:00:00Z",
          "datatype": "http://www.w3.org/2001/XMLSchema#dateTime"
        }
      }
    }
  ]
}
```

The node goes inside the episode's `nodes` array; the episode itself needs a
`name`.

A typed object has exactly two string fields, `value` and `datatype`. Datatype
and predicate IRIs are validated before mutation; ordinary JSON scalar and
array properties keep their existing encoding. The loaded SHACL shape checks
the literal datatype and cardinality. A plain JSON date string is untyped.

Choose an actual evaluation deadline; fourteen days from capture is a suggested
starting point. A past deadline retains the decision but makes its missing
traceability overdue. It neither expires the directive nor grants authority to
execute it. Camayoc's `camayoc_overdue_directive_traceability` query and installed
`directive-lapse` adapter surface the overdue work to administrators.

Episode admission blocks SHACL Violations. Warnings and Info are advisory,
consistent with `ValidationFeedback::blocks()`; the SHACL `conforms` report
remains false for any reported severity. The CLI's explicit
`quipu knot --shapes` check is stricter: it gates on `conforms`, so a Warning
or Info result from the file you pass refuses that write too. Directive traceability is an explicit
reject/Violation shape, so neither links nor a date still refuses the write.
