//! Quipu -- AI-native knowledge graph with strict ontology enforcement.
//!
//! This crate implements an immutable bitemporal EAVT fact log backed by `SQLite`,
//! designed as a foundation for agent-enforced knowledge graphs.

pub mod acquisition;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod agent_search_tests;
pub mod align;
pub mod applier;
pub mod asof_rdf;
/// As-of scoped share: a replica bootstrap cut at one transaction.
#[cfg(not(target_arch = "wasm32"))]
pub mod asof_share;
/// Default-inert native transport contract for admitted signed proposals.
#[cfg(not(target_arch = "wasm32"))]
pub mod attest_gateway;
pub mod bindings;
pub mod changeset;
/// Change-sets against a live store: `/diff` and the `/patch` state check.
#[cfg(not(target_arch = "wasm32"))]
pub mod changeset_store;
pub mod client_changeset;
/// Separately signed resolver evidence, without changing the client v1 wire.
pub mod client_resolver;
pub mod compact;
pub mod competency;
pub mod config;
mod config_load;
pub mod context;
pub mod crew_credentials;
/// DataBook documents: parse and render (kurtcagle/databook 1.5.0).
pub mod databook;
/// Export a graph as a DataBook; import a DataBook's graph data.
pub mod databook_store;
pub mod derivation;
pub mod embedding;
pub mod embedding_runtime;
pub mod entity_key;
mod entity_key_guard;
pub mod entity_namespaces;
pub mod entity_reference;
pub mod episode;
pub mod episode_profile;
pub mod error;
pub mod governance;
pub mod graph;
pub mod graph_view;
pub mod http_auth;
pub mod impact;
pub mod import_embedding;
pub mod lattice;
pub mod lattice_fold;
pub mod lattice_kind;
pub mod lexical;
mod literal_identity;
/// One local endpoint over a shared relay and per-lead writable minis.
#[cfg(not(target_arch = "wasm32"))]
pub mod local_endpoint;
/// Bounded native input adapter for the shared logical-store applier.
#[cfg(not(target_arch = "wasm32"))]
pub mod logical_io;
/// Bounded signed outputs for the native logical-store receiver.
#[cfg(not(target_arch = "wasm32"))]
pub mod logical_output;
pub mod mcp;
pub mod memory_budget;
pub mod merge3;
#[cfg(not(target_arch = "wasm32"))]
mod merge_adapters;
/// Opt-in diagnostic projection of the common planner, without writer authority.
#[cfg(feature = "merge-benchmark")]
#[doc(hidden)]
pub mod merge_benchmark;
/// One merge write core: the merge spec's time, sequencing and report rules (aegis-karb.2).
#[cfg(not(target_arch = "wasm32"))]
mod merge_carriage;
mod merge_core;
#[cfg(not(target_arch = "wasm32"))]
pub mod merge_ingress;
#[cfg(not(target_arch = "wasm32"))]
mod merge_lists;
#[cfg(not(target_arch = "wasm32"))]
mod merge_pending;
#[cfg(not(target_arch = "wasm32"))]
pub mod merge_plan;
#[cfg(not(target_arch = "wasm32"))]
mod merge_plan_gate;
#[cfg(not(target_arch = "wasm32"))]
mod merge_profile;
/// One way to reconcile a failed merge: shared decisions view, resolve and layout (aegis-k7l).
pub mod merge_reconcile;
#[cfg(not(target_arch = "wasm32"))]
mod merge_review;
#[cfg(not(target_arch = "wasm32"))]
mod merge_session;
pub mod metrics;
#[cfg(feature = "lancedb")]
pub mod migration;
#[cfg(not(target_arch = "wasm32"))]
pub mod model_assets;
#[cfg(not(target_arch = "wasm32"))]
pub mod model_backfill;
mod moved_graphs;
pub mod namespace;
mod namespace_publication;
pub mod neighborhood;
mod numeric_value;
#[cfg(feature = "onnx")]
pub mod onnx_embedder;
#[cfg(feature = "onnx")]
pub mod onnx_runtime;
#[cfg(any(kani, test))]
mod proof_set;
/// Portable bootstrap manifest and signature verification, including WASM.
#[path = "asof_share/manifest.rs"]
pub mod replica_manifest;
pub mod replica_provider;
mod replicate_shapes;
#[cfg(not(target_arch = "wasm32"))]
pub mod replicate_source;
pub mod replicate_wire;
/// Prospective resolver types and content-bound validation evidence; no admission authority.
pub mod resolver_contract;
mod search_graph_scope;
pub mod search_outcome;
#[cfg(not(target_arch = "wasm32"))]
mod search_parallel;
pub mod search_trace;
/// Portable logical full-store replication values.
pub mod store_replica;
/// Opt-in logical store replication; opening a store never enables its journal.
#[cfg(not(target_arch = "wasm32"))]
pub mod store_stream;
pub mod substring;
pub mod transaction_auth;
/// Pure declared write-base binding; no writer integration or admission authority.
pub mod write_base;
pub mod write_kind;
pub mod write_observation;
pub mod write_provenance;
pub mod write_provenance_read;
#[cfg(not(target_arch = "wasm32"))]
pub mod writer_lock;
// `explain` resolves OWL axiom families through the `owl` module, so the two
// share the feature gate.
#[cfg(feature = "owl")]
pub mod explain;
#[cfg(feature = "owl")]
pub mod owl;
// Reactive OWL rides the observer infrastructure, which is gated behind
// `reactive-reasoner`; it needs both features.
mod change_risk;
#[cfg(all(feature = "owl", feature = "reactive-reasoner"))]
mod owl_reactive;
pub mod pack;
#[cfg(not(target_arch = "wasm32"))]
mod pack_load;
mod pack_turtle;
pub mod path;
pub mod proposal;
pub mod proposal_migration;
pub mod proposal_plan;
pub mod provider;
pub mod rdf;
mod rdf_compact;
mod rdf_export;
pub mod rdf_triple;
pub mod term_vocabulary;
pub use rdf_compact::{COMPACT_RDF_LIMIT, CompactRdf, export_compact_graph};
/// Oversized-transaction parts shared by the change stream and the as-of share.
pub mod feed_parts;
pub mod fluent;
pub mod follow;
#[cfg(feature = "remote")]
pub mod follow_http;
/// Whether a follower may serve reads in place of its primary (aegis-tnh).
pub mod follow_ready;
/// Start a new follower from a verified backup of its source.
#[cfg(not(target_arch = "wasm32"))]
pub mod follow_start;
/// Resolve a fork promotion that stopped on conflicts (aegis-k7l).
pub mod fork_merge_decisions;
pub mod grant_scope;
/// Immutable admission plans for the per-graph writer pilot; not an activation API.
pub mod graph_catalog;
/// Inactive SQLite-only HA read profile; no serving adapter is installed.
#[cfg(all(feature = "ha-read-profile", target_os = "linux"))]
pub mod ha_read;
/// Experimental pure ownership-handoff model; no Store or runtime integration.
pub mod ownership_handoff_model;
pub mod push_signing;
mod rdf_graph_store;
mod rdf_scope;
pub mod read_authorization;
pub mod read_pin;
pub mod reasoner;
pub mod reconcile;
pub mod render;
pub mod report;
pub mod request_usage;
pub mod resolution;
pub mod rule_answers;
pub mod schema;
pub mod semweb;
#[cfg(not(target_arch = "wasm32"))]
pub mod session_attestation;
#[cfg(feature = "shacl")]
pub mod shacl;
#[cfg(feature = "shacl")]
mod shacl_admission;
#[cfg(feature = "shacl")]
pub mod shacl_context;
pub mod shacl_cycles;
#[cfg(feature = "shacl")]
mod shacl_debt;
/// Refuse SHACL-SPARQL shapes, which are not evaluated (aegis-rk4).
pub mod shacl_unsupported;
pub mod share;
#[cfg(not(target_arch = "wasm32"))]
pub mod verified_write;
pub mod writer_scope;
// The delta FORMAT is wasm-safe; only its filesystem entry points are gated,
// inside the module. The wasm explorer produces the same `share-delta/v1`
// artifact the CLI does, and it can only do that if the builder compiles there
// (aegis-8fdp8d).
pub mod pack_full;
pub mod pack_full_text;
// The format gate + `restore`. Filesystem-bound like `pack_load`, so gated the
// same way.
#[cfg(not(target_arch = "wasm32"))]
pub mod git_merge;
#[cfg(not(target_arch = "wasm32"))]
mod git_merge_alias;
#[cfg(not(target_arch = "wasm32"))]
mod git_merge_repo;
#[cfg(not(target_arch = "wasm32"))]
pub mod pack_restore;
#[cfg(not(target_arch = "wasm32"))]
pub mod project_graph;
#[cfg(not(target_arch = "wasm32"))]
pub mod share_attestation;
pub mod share_completeness;
pub mod share_compose;
#[cfg(not(target_arch = "wasm32"))]
pub mod share_current;
pub mod share_delta;
pub mod share_pointer_load;
// Entity-grouped, blank-node-stable payload diffs and the `git diff` textconv
// rendering (aegis-fxpbys.1). Pure apart from `read_payload`, which is gated.
pub mod share_diff;
// The PR-review report over two pack versions: facts, introduced SHACL
// violations, merge decisions, alias caveat (aegis-fxpbys.1, M2).
pub mod promotion_control;
pub mod rdf_terms_v2;
pub mod shape_mapping;
pub mod share_alignments;
/// Opaque fluent proof transport, separate from native admission authority.
pub mod share_fluent;
pub mod share_import;
pub(crate) mod share_import_resolve;
#[cfg(not(target_arch = "wasm32"))]
pub mod share_merge;
pub mod share_merge_decisions;
#[cfg(not(target_arch = "wasm32"))]
pub mod share_merge_decisions_view;
#[cfg(not(target_arch = "wasm32"))]
pub mod share_mint;
#[cfg(not(target_arch = "wasm32"))]
pub mod share_pack_review;
mod share_promotion;
pub mod share_queries;
pub mod share_review;
pub mod share_scrub;
pub mod share_transport;
pub mod signing;
mod snapshot_pin;
pub mod sparql;
pub mod sparql_structure;
#[cfg(not(target_arch = "wasm32"))]
pub mod statement_profile;
pub mod store;
pub mod time;
pub mod types;
pub mod vector;
pub mod vector_delegate;
#[cfg(feature = "lancedb")]
pub mod vector_lance;
pub mod verdict_schemes;
pub mod vocabulary;
pub mod w3c;
pub mod write_gate;

/// The crate version this build was compiled from.
///
/// Exported because consumers that are not the CLI or the server still need to
/// say which quipu produced them — the wasm bundle in `wasm/explorer` reports it
/// beside a pack's own `producer.version`, so a reader can see whether the
/// engine reading the artifact is the engine that wrote it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The git commit this build was compiled from, as stamped by `build.rs`.
pub const GIT_SHA: &str = env!("QUIPU_GIT_SHA");

pub use rdf_export::{export_rdf_construct, export_rdf_group};

pub use config::{
    AttachmentConfig, EmbeddingConfig, FederationConfig, GovernanceConfig, GraphSetsConfig,
    IngestPilotConfig, ProjectionColumnConfig, ProjectionConfig, QuipuConfig, RemoteEndpoint,
    ResolutionConfig, SearchConfig, ServerConfig, ShaclConfig, VectorBackend, VectorConfig,
    open_with_configured_attachments,
};
pub use context::{
    ContextPipeline, ContextPipelineConfig, KnowledgeContext, KnowledgeEntity, KnowledgeFact,
    KnowledgeRelevance, tool_context, tool_unified_search,
};
pub use derivation::{DerivationMethod, Rederivation};
pub use embedding::{
    DeferredEmbed, EmbeddingProvider, NO_PROVIDER_HELP, build_entity_text,
    build_entity_text_for_graph_backfill,
};
pub use episode::{
    Episode, IngestResolutionOpts, IngestResult, episode_provenance, ingest_batch, ingest_episode,
    ingest_episode_with_resolution,
};
pub use error::{Error, Result};
// `project` is the only way to BUILD a ProjectedGraph, so exporting page_rank +
// ProjectedGraph without it left the typed graph API unusable from outside the
// crate — consumers had to reach through `quipu::graph::` or fall back to the
// `tool_project` JSON adapter. Bobbin chose the adapter (bobbin-jdlkh), which is
// how it ended up needing `&mut Store` for a read-only PageRank: tool_project
// takes `&mut` solely for its community-persist branch. Exporting it closes the
// gap (aegis-nwuf / bobbin-kue26).
pub use graph::{
    Communities, PageRankConfig, ProjectedGraph, louvain, page_rank, persist_communities, project,
    tool_project,
};
pub use graph_view::tool_graph_view;
pub use impact::{DEFAULT_HOPS, ImpactNode, ImpactOptions, ImpactReport, impact, speculate_remove};
pub use mcp::align::{tool_align_apply, tool_align_decide, tool_align_propose};
#[cfg(feature = "owl")]
pub use mcp::explain::tool_explain;
pub use mcp::graphiti::tool_episodes_complete;
pub use mcp::history::tool_entity_history;
pub use mcp::impact::tool_impact;
pub use mcp::mapping::{tool_mapping_apply, tool_mapping_decide, tool_mapping_propose};
#[cfg(not(target_arch = "wasm32"))]
pub use mcp::merge_decisions::{tool_merge_apply, tool_merge_decisions, tool_merge_resolve};
pub use mcp::named_query::{render_named_query, tool_ask};
#[cfg(feature = "owl")]
pub use mcp::owl::tool_load_ontology;
pub use mcp::path::{tool_path_backtest, tool_path_cone};
pub use mcp::proposal::{
    tool_accept_proposal, tool_list_proposals, tool_propose_schema_change, tool_reject_proposal,
};
pub use mcp::resolution::tool_resolve_entity;
pub use mcp::rule_answers::tool_rule_query;
pub use mcp::search::{tool_search_facts, tool_search_nodes};
pub use mcp::tools::{
    PreparedEpisode, SERVER_DERIVED_EMBEDDING, resolve_validation_shapes, tool_cord, tool_datasets,
    tool_episode, tool_episode_commit, tool_episode_prepare, tool_graph_freeze, tool_graph_list,
    tool_graph_thaw, tool_hybrid_search, tool_queries, tool_retract, tool_retract_episode,
    tool_search, tool_set, tool_shapes, tool_subscriptions, tool_unravel, tool_validate,
};
#[cfg(not(target_arch = "wasm32"))]
pub use mcp::tools::{tool_attest_challenge, tool_attest_commit, tool_attest_receipt};
#[cfg(not(target_arch = "wasm32"))]
pub use mcp::tools::{tool_deck_attest, tool_deck_present, tool_deck_receipt};
pub use mcp::{
    inference_header, labels_json, observed_query_result, query_inference, query_result,
    query_result_with_federation, tool_cooccurrence, tool_definitions, tool_export,
    tool_graph_create, tool_graph_label, tool_knot, tool_overlay_compose, tool_overlay_create,
    tool_overlay_write, tool_policy_check, tool_query, tool_query_with_federation,
    tool_retract_source, tool_verdict_verify, tool_verifier_authorized, value_to_json,
    value_to_json_compact, value_to_json_with_prefixes,
};
#[cfg(feature = "lancedb")]
pub use migration::{MigrateResult, migrate_sqlite_to_lancedb};
#[cfg(feature = "onnx")]
pub use onnx_embedder::OnnxEmbeddingProvider;
#[cfg(feature = "owl")]
pub use owl::{MaterializeReport, Ontology, OwlViolation};
#[cfg(all(feature = "owl", feature = "reactive-reasoner"))]
pub use owl_reactive::ReactiveOwl;
pub use proposal::{NewProposal, Proposal, ProposalKind, ProposalStatus};
pub use provider::{
    DeclaredLabel, FederatedProvider, FederatedQuery, GraphProvider, LocalProvider,
    ProviderOutcome, ProviderStatus,
};
#[cfg(feature = "remote")]
pub use provider::{RemoteProvider, federated_from_config};
pub use rdf::{
    IngestReport, LoadDeclaration, export_rdf, export_rdf_subset, ingest_rdf, ingest_rdf_chunked,
    ingest_rdf_declared,
};
pub use rdf_graph_store::{delete_rdf_graph, replace_rdf_graph};
#[cfg(feature = "reactive-reasoner")]
pub use reasoner::reactive::ReactiveReasoner;
pub use reconcile::{
    GoResolver, ImportResolver, PythonResolver, ReconcileReport, RustResolver, default_resolvers,
    reconcile,
};
pub use report::tool_report;
pub use resolution::{EntityCandidate, ResolutionResult, resolve_entity};
#[cfg(feature = "shacl")]
pub use shacl::{ValidationFeedback, Validator, validate_shapes};
pub use sparql::{
    GraphScope, QueryResult, TemporalContext, Triple, query as sparql_query,
    query_temporal as sparql_query_temporal,
};
pub use store::forks::{ForkDiff, ForkInfo, ForkPromotion};
pub use store::{
    Datum, GroupBy, PROJECTION_ROWS_MAX, ProjectionAggregate, ProjectionCertificate,
    ProjectionRows, ProjectionStatus, ProjectionSummary, RowsAfter, SUMMARY_MAX_COUNTS,
    SUMMARY_MAX_DIMENSIONS, Store, SummaryCount,
};
#[cfg(feature = "reactive-reasoner")]
pub use store::{Delta, TransactObserver};
pub use types::{Fact, Op, Term, Transaction, Value};
pub use vector::{KnowledgeVectorStore, VectorMatch};
pub use vector_delegate::VectorSearchDelegate;
#[cfg(feature = "lancedb")]
pub use vector_lance::LanceVectorStore;

/// Native MCP protocol adapters over the governed HTTP application.
#[cfg(feature = "mcp")]
pub mod mcp_transport;

/// Bounded search-seeded SPARQL SELECT queries.
pub mod search_query;
pub use search_query::tool_search_query;

#[cfg(test)]
mod share_competency_tests;

/// Trusted enrolled-pilot writer grant initialization.
pub mod pilot_writer_grant;

/// Typed native mini lifecycle refusal transport.
#[cfg(unix)]
pub mod mini_quipu_refusal;

#[cfg(unix)]
mod mini_declaration_binding;
