//! Individual MCP tool implementations.
//!
//! Split by responsibility so each file stays within the 500-line limit:
//! reads, searches, shape/subscription management, and writes.

#[cfg(not(target_arch = "wasm32"))]
mod attest;
mod datasets;
#[cfg(not(target_arch = "wasm32"))]
mod deck;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod deck_tests;
mod episode_admission;
pub(crate) mod fresh_search;
mod graphs;
mod queries;
mod read;
pub(crate) mod search;
mod search_anchor;
mod search_anchor_mix;
pub(crate) mod search_confidence;
pub(crate) mod search_fusion;
mod search_keyword;
mod search_ranking;
mod search_scoped;
mod shapes;
mod structured_candidates;
mod structured_rank;
mod structured_search;
mod structured_syntax;
mod write;

#[cfg(not(target_arch = "wasm32"))]
pub use attest::{tool_attest_challenge, tool_attest_commit, tool_attest_receipt};
pub use datasets::tool_datasets;
#[cfg(not(target_arch = "wasm32"))]
pub use deck::{tool_deck_attest, tool_deck_present, tool_deck_receipt};
pub use fresh_search::SERVER_DERIVED_EMBEDDING;
pub use graphs::{tool_graph_create, tool_graph_freeze, tool_graph_list, tool_graph_thaw};
pub use queries::tool_queries;
pub use read::{tool_cord, tool_unravel};
pub use search::{tool_hybrid_search, tool_search};
pub(crate) use shapes::list_shapes_json;
pub use shapes::{resolve_validation_shapes, tool_shapes, tool_subscriptions, tool_validate};
pub use write::{
    PreparedEpisode, tool_episode, tool_episode_commit, tool_episode_prepare, tool_retract,
    tool_retract_episode, tool_retract_episode_with_owners, tool_set,
};
