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

Episodes are the structured write path for agents. Each episode is a
transaction with nodes, edges, and provenance.

An episode names things instead of spelling out IRIs, so Quipu mints each
node, type, bare relation and the episode's own activity node under a
**base namespace**. Quipu has no default: set `base_ns` under `[quipu]` for
the server (see [Configuration](../getting-started/configuration.md)), or
pass `--base-ns` to `quipu episode`. It must be an absolute IRI ending in
`/` or `#`; otherwise the write is refused. When a vocabulary is loaded, the
types you name must be governed types in it.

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
| `name` | Yes | Episode identifier. Names the activity node `<base_ns>episode_<name>` and becomes its `rdfs:label` |
| `nodes` | No (default `[]`) | Array of entities to create |
| `edges` | No (default `[]`) | Array of relationships |
| `source` | No | Agent/system that produced this; stored as `prov:wasAssociatedWith` on the activity |
| `group_id` | No | Logical grouping (e.g., "monitoring"); a provenance label, not an isolation boundary |
| `episode_body` | No | Human-readable description; the activity's `rdfs:comment` |
| `graph` | No | Named graph IRI to write into instead of ROOT |
| `shapes` | No | Inline SHACL shapes (Turtle). They add to the shapes loaded in the store and cannot relax them |
| `replace_snapshot` | No | Atomically replace prior facts from this episode name; use for complete inventories |

The server records the write time itself, as the facts' valid-from time and
as `prov:generatedAtTime` on the activity. The CLI's `quipu episode
--timestamp` is the way to backfill an earlier valid time.

### Node Fields

| Field | Required | Description |
|-------|----------|-------------|
| `name` | Yes | Entity name, its `rdfs:label`; also generates the IRI unless `iri` is given. Must be unique within one episode |
| `type` | Yes | RDF type (e.g., "Service", "Host"). An untyped node refuses the whole episode |
| `iri` | No | Exact subject IRI to write instead of one minted from `name` |
| `description` | No | Human-readable description (rdfs:comment) |
| `properties` | No | Key-value map of additional properties |
| `distinct_from` | No | IRIs this entity is deliberately not, stored as `quipu:distinctFrom` |

### Edge Fields

| Field | Required | Description |
|-------|----------|-------------|
| `source` | Yes | Source entity name |
| `target` | Yes | Target entity name |
| `confidence` | No | `"EXTRACTED"`, `"INFERRED"`, `"AMBIGUOUS"` or a 0–1 number; reifies the edge with `quipu:confidence` |
| `relation` | Yes | Predicate: a bare name lands in `aegis:` (e.g. `"runsOn"`); a declared prefix (`owl:sameAs`, `rdfs:seeAlso`, `rdf:`, `skos:`, `prov:`, `quipu:`, `xsd:`, `sh:`) or a full `<http://…>` IRI is emitted verbatim; anything else is a **400**, never a silent rewrite. See [REST API → edge `relation`](../reference/rest-api.md#post-episode). |

**Aliases / entity dedup.** `owl:sameAs` is the convention, and it is writable from
`/episode`. Reuse existing node names byte-for-byte, and check retrievability with
the reader's own query rather than trusting `count > 0`; the full recipe is in the
[REST API reference](../reference/rest-api.md#post-episode).

## Graphiti-Compatible Ingestion

`/episodes/complete` accepts Graphiti's *flat* episode: a name, a text body,
a group and a source description. It records only the episode's activity
node. It does not extract entities or relationships from the body, and it
does not read Graphiti `entity_nodes` or `episodic_edges`:

```bash
curl -s localhost:3030/episodes/complete -X POST \
  -H "Content-Type: application/json" \
  -d '{
    "name": "flat-episode",
    "episode_body": "Ingested via Graphiti compat endpoint",
    "group_id": "imports",
    "source_description": "graphiti-bridge"
  }'
```

`source_description` becomes the activity's `prov:wasAssociatedWith`. The
server sets the time; a Graphiti `timestamp` field cannot backdate it.
Fields the endpoint does not use are listed under `ignored_fields` in the
reply. To record entities and relationships, translate them to `nodes` and
`edges` and post to `/episode` as shown above.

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

The entity IRI is derived from the node name (under the base namespace), so
the same name in another episode refers to the same entity rather than
creating a duplicate. Re-sending an episode under the **same episode name**
is keyed on a content hash:

- identical content: `"outcome": "unchanged"`, nothing is written;
- changed content: `"outcome": "updated"`. The new facts are asserted, but
  facts the earlier version asserted and the new one leaves out (a dropped
  edge, say) **stay current**;
- changed content with `"replace_snapshot": true`: facts the new version
  omits are retracted in the same transaction. Use this for complete
  inventories.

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
explicit `--shapes` file, the CLI refuses the write even for Warning or Info
results.

## MCP Tool Ingestion

For agents using MCP tools:

### Assert triples

```json
{
  "tool": "quipu_knot",
  "input": {
    "turtle": "@prefix hw: <http://example.org/homelab/> .\nhw:korimako a hw:Host ; hw:hostname \"korimako.example\" ."
  }
}
```

To validate this write against extra shapes, add a `shapes` field holding a
complete Turtle shapes document as a JSON string.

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
typed literal objects and absolute HTTP(S)/URN predicate IRIs. Save this
node as `directive.json`.

```json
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
```

To build the request body for `POST /episode`, put the node in the
`nodes` array and give the episode its own name.

```bash
jq '{name: "retain-decision-2030-11", nodes: [.]}' directive.json > episode.json
```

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
remains false for any reported severity. Directive traceability is an explicit
reject/Violation shape, so neither links nor a date still refuses the write.
