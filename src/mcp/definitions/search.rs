//! Search, ranking and graph-walk tools.
//!
//! Split out of `definitions.rs` under the file-size ratchet (aegis-gf3j7). The
//! blocks are MOVED VERBATIM and their order is preserved, so `tool_definitions()`
//! returns exactly the Vec it returned before — the split is provable, not argued.

use serde_json::Value as JsonValue;

pub(super) fn defs() -> Vec<JsonValue> {
    vec![
        serde_json::json!({
            "name": "quipu_search",
            "description": "Text search defaults to hybrid when embeddings are available and the enabled keyword index is complete; otherwise auto selects semantic with embeddings or SQLite FTS5 keyword search without them. Embedding-only requests use semantic search. Explicit modes override automatic selection; hybrid can be disabled in configuration. Keyword mode requires query text and an enabled, backfilled index; it needs no embedding provider. Ranked REST results are diagnostic candidates; native MCP renders admitted context only. Agent context uses context_results when insufficient_context is false under quipu-context/v1.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "neighborhood": {
                        "description":"Experimental strict ROOT hybrid search. Requires ontology, explicit graph and mode. Disabled by default.",
                        "type":"object", "additionalProperties":false, "required":["scope","seed_query","via"],
                        "properties":{
                            "scope":{"type":"string","enum":["strict"]},
                            "seed_query":{"type":"string","minLength":1},
                            "seed_mode":{"type":"string","enum":["keyword"]},
                            "seed_limit":{"type":"integer","minimum":1,"maximum":10,"default":3},
                            "max_hops":{"type":"integer","minimum":0,"maximum":4,"default":2},
                            "direction":{"type":"string","enum":["in","out","both"],"default":"both"},
                            "via":{"type":"array","minItems":1,"maxItems":16,"items":{"type":"string"}},
                            "include_seeds":{"type":"boolean","default":false}
                        }
                    },
                    "ontology":{
                        "description":"Registered ontology names for strict neighborhood search only.",
                        "type":"object","additionalProperties":false,"required":["names"],
                        "properties":{
                            "names":{"type":"array","minItems":1,"maxItems":8,"items":{"type":"string"}},
                            "types":{"type":"array","maxItems":16,"items":{"type":"string"}},
                            "include_subclasses":{"type":"boolean","default":true},
                            "include_subproperties":{"type":"boolean","default":true},
                            "include_inverse_properties":{"type":"boolean","default":false}
                        }
                    },
                    "fields": { "type":"array", "minItems":1, "items":{"type":"string", "enum":["title","label","description"]}, "description":"Plain keyword mode only. Restrict matching to original assertion fields; title aliases label (RDFS/SKOS labels, schema:name, DC title). Omitted fields retain all-field entity search." },
                    "require_complete": { "type":"boolean", "description":"Plain keyword mode only. Refuse truncated or partial results rather than returning an incomplete successful answer." },
                    "sparql": { "type": "string", "description": "Only the literal fallback uses this SELECT query to filter candidates. All modes reject queries that can read a moved graph. Use quipu_hybrid_search for SPARQL filtering with vectors." },
                    "structured_query": { "type": "string", "description": "Explicit boolean field/phrase/prefix candidate expression. Requires structured=true and SQLite. Candidate selection precedes ranking; default off." },
                    "filters": { "type": "object", "description": "Equivalent strict AST: {term:string}, {not:expr}, {and:[expr,expr]}, {or:[expr,expr]}. Mutually exclusive with structured_query." },
                    "query": { "type": "string", "description": "Natural language search query (auto-embedded when EmbeddingProvider is attached)" },
                    "context_similarity_floor": { "type": "number", "minimum": 0.52, "maximum": 1, "default": 0.52, "description": "Raw cosine floor for context admission only; ranking is unchanged. Explicit identifiers must match exactly. A passing cosine admits paraphrases without shared terms. Keyword evidence requires subject and term coverage. MCP refuses floors below 0.52, which REST serves only as diagnostics." },
                    "mode": { "type": "string", "enum": ["semantic", "keyword", "hybrid"], "description": "Omitted mode follows server configuration (auto by default). Keyword: literal terms and quoted phrases ranked by BM25 over labels, alt labels, descriptions/full bodies, literal attributes, type names and IRI local tokens. Requires [quipu.search] keyword=true." },
                    "alpha": { "type":"number", "minimum":0, "maximum":1, "description":"Semantic weight. Hybrid alpha=1 preserves semantic results exactly, alpha=0 returns keyword results." },
                    "fusion": { "type":"string", "enum":["weighted","rrf"], "description":"Min-max score blend or weighted reciprocal rank fusion." },
                    "rrf_k": { "type":"number", "exclusiveMinimum":0, "description":"Positive RRF constant; server default 60." },
                    "infer_types": { "type": "boolean", "description": "Keyword mode only: type scope includes subclass inference when true; defaults false (asserted full-IRI types only). Type tokens are always asserted; response marks both choices." },
                    "embedding": { "type": "array", "items": { "type": "number" }, "description": "Pre-computed query embedding vector (f32 array). Takes precedence over query." },
                    "limit": { "type": "integer", "description": "Maximum results (default: 10)" },
                    "valid_at": { "type": "string", "description": "Point-in-time for temporal filtering (ISO-8601)" },
                    "group_ids": { "type": "array", "items": { "type": "string" }, "description": "Optional: best-effort filter to entities from these provenance groups (episode-scoped label, NOT an isolation boundary; `/knot` facts are ungrouped and dropped from a group scope)" },
                    "entity_type": { "type": "string", "description": "Optional: restrict to entities of this rdf:type IRI" },
                    "graph": { "type": "string", "description": "Search one registered graph IRI, or all. Unknown IRIs are refused. Omitted scope uses the stored default (ALL for new stores, ROOT for legacy stores); configuration overrides it regardless of parallel execution. File-backed SQLite shards run concurrently and report partial coverage on deadline." },
                    "graphs": { "type": "array", "items": { "type": "string" }, "minItems": 1, "description": "Search the union of these registered graph IRIs. Mutually exclusive with graph/all_graphs." },
                    "all_graphs": { "type": "boolean", "description": "Search ROOT and all registered named graphs, excluding metadata, inferred companions and configured search.exclude_graphs and search.exclude_graph_prefixes. Omitted scope retains the stored default independently of parallel execution. Explicit configuration overrides it." },
                    "ranking": { "type": "string", "enum": ["content", "semantic"], "default": "semantic", "description": "Content ranking demotes repository artifacts lacking explanatory content; semantic returns raw cosine order." }
                    ,"verbose": { "type": "boolean", "description": "Return expanded full IRIs instead of default CURIE-compacted values." }
                    ,"anchor": { "type": "string", "description": "Root the search on ONE entity (IRI, CURIE or exact label; ambiguity is refused, never guessed) and rank by hop distance from it. Requires [quipu.search] anchored = true on the server." }
                    ,"max_hops": { "type": "integer", "description": "Anchor neighbourhood radius (default 3, server cap 4)." }
                    ,"anchor_mode": { "type": "string", "enum": ["decay", "sort", "filter"], "description": "decay (default): score x decay^hops; sort: hops first; filter: only reachable results." }
                    ,"decay": { "type": "number", "description": "Per-hop multiplier in (0, 1] for decay mode (default 0.5)." }
                    ,"via": { "type": "array", "items": { "type": "string" }, "description": "Traverse only these predicate IRIs (replaces the default exclusions)." }
                    ,"direction": { "type": "string", "enum": ["both", "out", "in"], "description": "Edge direction to traverse (default both)." }
                    ,"explain": { "type": "boolean", "description": "Return score components, matched lexical fields, applied filters and highlighted snippets; anchored search also returns a shortest path." }
                }
            }
        }),
        serde_json::json!({
            "name": "quipu_hybrid_search",
            "description": "Combined SPARQL + vector similarity search with predicate pushdown. Accepts a pre-computed embedding or natural-language query. Simple type constraints (e.g. ?s a <Type>) are pushed into the vector index for O(log n) filtered ANN.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Natural language search query (auto-embedded when EmbeddingProvider is attached)" },
                    "embedding": { "type": "array", "items": { "type": "number" }, "description": "Pre-computed query embedding vector (f32 array). Takes precedence over query." },
                    "sparql": { "type": "string", "description": "SPARQL SELECT query returning entity IRIs in the first variable. Simple type patterns (e.g. ?s a <Type>) enable predicate pushdown." },
                    "limit": { "type": "integer", "description": "Maximum results (default: 10)" },
                    "valid_at": { "type": "string", "description": "Point-in-time for temporal filtering (ISO-8601)" }
                }
            }
        }),
        serde_json::json!({
            "name": "quipu_search_nodes",
            "description": "Search for entities in the knowledge graph by natural language query. Uses text matching on entity names, labels, and values. Replaces Graphiti's search_nodes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Natural language search query" },
                    "group_ids": { "type": "array", "items": { "type": "string" }, "description": "Optional: filter to entities from these knowledge graph groups" },
                    "max_results": { "type": "integer", "description": "Maximum results (default: 10)" },
                    "entity_type_filter": { "type": "string", "description": "Optional: filter by rdf:type IRI" }
                    ,"verbose": { "type": "boolean", "description": "Return expanded full IRIs instead of default CURIE-compacted values." }
                },
                "required": ["query"]
            }
        }),
        serde_json::json!({
            "name": "quipu_search_facts",
            "description": "Search for relationships/edges in the knowledge graph by natural language query. Finds facts where the predicate or value matches the query. Replaces Graphiti's search_memory_facts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Natural language search query" },
                    "group_ids": { "type": "array", "items": { "type": "string" }, "description": "Optional: filter to facts from these knowledge graph groups" },
                    "max_results": { "type": "integer", "description": "Maximum results (default: 10)" }
                    ,"verbose": { "type": "boolean", "description": "Return expanded full IRIs instead of default CURIE-compacted values." }
                },
                "required": ["query"]
            }
        }),
        serde_json::json!({
            "name": "quipu_episodes_complete",
            "description": "Graphiti-compatible flat episode ingestion. Accepts name, body text, group, and source — converts to Quipu episode and ingests.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Episode name/identifier" },
                    "episode_body": { "type": "string", "description": "Natural language body of the episode" },
                    "group_id": { "type": "string", "description": "Knowledge graph group (e.g. aegis-ontology)" },
                    "source_description": { "type": "string", "description": "Who/what produced this episode" },
                    "timestamp": { "type": "string", "description": "ISO-8601 timestamp for the assertion" }
                },
                "required": ["name"]
            }
        }),
        serde_json::json!({
            "name": "quipu_impact",
            "description": "Impact analysis: walk downstream from an entity. With remove=true, speculatively retracts the entity first (counterfactual: 'what would break if I removed this?'). The store is never mutated.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entity": { "type": "string", "description": "IRI of the entity to analyse" },
                    "remove": { "type": "boolean", "description": "If true, speculatively retract the entity before walking (counterfactual mode). Default: false." },
                    "hops": { "type": "integer", "description": "Maximum edge hops to follow (default: 5)" },
                    "rank_by_ppr": { "type": "boolean", "description": "Order the reached set by Personalized PageRank seeded at the root (each entry gains a 'ppr' score) instead of BFS discovery order (default: false)" },
                    "predicates": { "type": "array", "items": { "type": "string" }, "description": "Restrict walk to these predicate IRIs. Empty = all edges." },
                    "timestamp": { "type": "string", "description": "ISO-8601 timestamp for the speculative retraction (used only when remove=true)" }
                },
                "required": ["entity"]
            }
        }),
        serde_json::json!({
            "name": "quipu_path_cone",
            "description": "Golden paths: compute the provenance cone of a trajectory — which steps did its falsifier-gated verified result depend on? Per-step verdicts are in-cone (load-bearing; pruning needs a human Decision), out-of-cone (mechanically prunable), or cannot-evaluate (no derivation edges recorded — never silently prunable). Refuses trajectories with no steps or no falsifier-gated verification.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "trajectory": { "type": "string", "description": "IRI of the Trajectory to analyse" },
                    "via": { "type": "array", "items": { "type": "string" }, "description": "Derivation predicate IRIs to walk, in addition to verifiedBy (always followed)." },
                    "hops": { "type": "integer", "description": "Depth bound for the derivation walk (default: 8)" },
                    "base_ns": { "type": "string", "description": "Vocabulary namespace override; defaults to the store's configured base_ns." }
                },
                "required": ["trajectory"]
            }
        }),
        serde_json::json!({
            "name": "quipu_path_backtest",
            "description": "Golden paths: backtest a pruned candidate (exemplar trajectory minus omitted steps) over recorded history — which past trajectories with a shared work-item topic would have conformed under gp-grammar/1, and how did their work items close? Distinguishes 0 matches from cannot-evaluate, and refuses a pattern it cannot compile.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "exemplar": { "type": "string", "description": "IRI of the exemplar Trajectory" },
                    "omit": { "type": "array", "items": { "type": "string" }, "description": "Step IRIs the candidate omits" },
                    "base_ns": { "type": "string", "description": "Vocabulary namespace override; defaults to the store's configured base_ns." }
                },
                "required": ["exemplar"]
            }
        }),
        serde_json::json!({
            "name": "quipu_unified_search",
            "description": "Unified knowledge search for Bobbin integration. Combines text and optional vector search, returning results tagged with source='knowledge' and normalized 0-1 scores. When an EmbeddingProvider is attached, the query is auto-embedded for semantic search.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Natural language search query" },
                    "embedding": { "type": "array", "items": { "type": "number" }, "description": "Optional pre-computed query embedding. When omitted and EmbeddingProvider is attached, query is auto-embedded." },
                    "limit": { "type": "integer", "description": "Maximum results (default: 10)" },
                    "expand_links": { "type": "boolean", "description": "Expand results via graph links (default: true)" },
                    "max_facts_per_entity": { "type": "integer", "description": "Maximum facts per entity (default: 10)" }
                },
                "required": ["query"]
            }
        }),
    ]
}
