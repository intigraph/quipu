# Context Pipeline

> **Implementation status (2026-07-23, kelly):** ✅ **Implemented.** `src/context/mod.rs`
> — `ContextPipeline`/`ContextPipelineConfig` (defaults `max_entities:20`,
> `expand_links:true`, `link_depth:1`), `KnowledgeContext`/`KnowledgeEntity`, the
> `Direct`/`Linked`/`Semantic` relevance enum (Semantic from the hybrid vector path), and
> `query()`. Exposed as the `quipu_context` MCP tool and the `/context` REST route.
> Verified by grep.

Quipu returns graph facts and relationships. Bobbin can merge this
knowledge context with code search results downstream.

## How It Works

When an agent asks for context about a topic:

1. **Text search** — With a vector store attached to the pipeline, try
   full-text search (BM25) first. Without hits, use SPARQL `CONTAINS` on
   entity IRIs and literal values. A reference to a matching IRI alone
   does not make the referring entity a direct hit.
2. **Link expansion** — Follow incoming and outgoing relationships one
   hop from direct hits, stopping when the entity budget fills.
3. **Rank and truncate** -- sort by relevance score, trim to budget

The output is a `KnowledgeContext` shaped for Bobbin to merge with its
code search results.

## Output Shape

### KnowledgeContext

This example shows an empty result. Check `summary.embeddings` for provider
configuration and the reported vector count. A count error can also return
zero. The `quipu_context` tool calls `query`. Semantic hits require the
hybrid path (`query_hybrid`), even when a provider is configured.

```json
{
  "query": "traefik",
  "entities": [],
  "summary": {
    "total_entities": 0,
    "total_facts": 0,
    "direct_hits": 0,
    "linked_additions": 0,
    "embeddings": { "configured": false, "embedded_entities": 0 },
    "truncated": {
      "entities_shown": 0,
      "entities_considered": 0,
      "more_available": false,
      "entities_with_more_facts": 0
    }
  }
}
```

Compare `entities_shown` with `entities_considered` to see how many gathered
candidates survived ranking. If `more_available` is true, expansion stopped
early and the candidate count is a lower bound. `entities_with_more_facts`
counts entities whose fact lists were cut short.

### KnowledgeEntity

For a hit, check `facts_capped` before treating its fact list as complete.

```json
{
  "iri": "http://example.org/traefik",
  "label": "Traefik",
  "types": ["http://example.org/WebApplication"],
  "relevance": "Direct",
  "score": 1.0,
  "source": "knowledge",
  "facts_capped": true,
  "facts": [
    { "predicate": "http://example.org/runsOn", "value": "http://example.org/kotare", "value_type": "Entity" },
    { "predicate": "http://example.org/port", "value": "443", "value_type": "Literal" }
  ]
}
```

### Relevance Types

| Relevance | Score | Description |
|-----------|-------|-------------|
| Direct | varies | Full-text score or substring match on IRI (1.0), label (0.9) or other literal (0.7) |
| Linked | 0.5 | Discovered by following relationships from direct hits |
| Semantic | varies | Found via vector similarity search |

## Configuration

| Option | Default | Description |
|--------|---------|-------------|
| `max_entities` | 20 | Maximum entities to return |
| `max_facts_per_entity` | 20 | Maximum facts per entity |
| `expand_links` | true | Follow relationships from direct hits |
| `link_depth` | 1 | Reserved field. Expansion currently visits immediate neighbors only |

## MCP Tool

```json
{
  "tool": "quipu_context",
  "input": {
    "query": "traefik reverse proxy",
    "max_entities": 10,
    "expand_links": true
  }
}
```

## REST API

```bash
curl -s localhost:3030/context -X POST \
  -H "Content-Type: application/json" \
  -d '{"query": "traefik", "max_entities": 10}'
```

## Rust API

```rust
use quipu::context::{ContextPipeline, ContextPipelineConfig};

let config = ContextPipelineConfig {
    max_entities: 10,
    expand_links: true,
    ..Default::default()
};

let pipeline = ContextPipeline::new(&store, config);
let ctx = pipeline.query("traefik").unwrap();

for entity in &ctx.entities {
    println!("{} ({:?}): {} facts",
        entity.label.as_deref().unwrap_or(&entity.iri),
        entity.relevance,
        entity.facts.len());
}
```
