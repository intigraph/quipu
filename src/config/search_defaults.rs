//! Search defaults, kept separate from the configuration schema and parser.
use super::{DEFAULT_OVERSAMPLE_FACTOR, SearchConfig};

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            default_limit: 10,
            max_limit: 1000,
            oversample_factor: DEFAULT_OVERSAMPLE_FACTOR,
            max_sparql_rows: 10_000,
            query_timeout_ms: 30_000,
            request_timeout_ms: 0,
            episode_request_timeout_ms: 0,
            max_join_rows: 1_000_000,
            refuse_unbound_text_scans: false,
            anchored: false,
            neighborhood: false,
            keyword: true,
            keyword_explicit: false,
            keyword_rank_max_documents: 100_000,
            structured: false,
            compact_vectors: false,
            shared_vector_copy: true,
            startup_warm_wait_ms: 5_000,
            hybrid: true,
            mode: "auto".into(),
            alpha: 0.5,
            fusion: "rrf".into(),
            rrf_k: 60.0,
            named_graphs: true,
            default_graph_scope: None,
            default_graphs: Vec::new(),
            exclude_graphs: Vec::new(),
            exclude_graph_prefixes: Vec::new(),
            parallel: true,
            shard_timeout_ms: 0,
            max_search_shards: 16,
            moved_graphs: std::sync::Arc::default(),
        }
    }
}
