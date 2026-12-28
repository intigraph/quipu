//! The core fact log store backed by `SQLite`.

pub mod alias;
pub mod attach;
/// Durable session bindings + replay state for the common attestation
/// verifier. Native only: `session_attestation` is itself `cfg(not(wasm32))`.
#[cfg(not(target_arch = "wasm32"))]
pub mod attestation;
#[cfg(not(target_arch = "wasm32"))]
pub mod attested_write;
mod batches;
pub mod changes;
#[cfg(unix)]
pub(crate) mod composition;
/// Composition-cut tokens; built on `graph_owner`'s captures, so unix only.
#[cfg(unix)]
pub mod composition_cut;
pub mod conditional;
pub mod datasets;
#[cfg(not(target_arch = "wasm32"))]
pub mod decision_deck;
mod decision_nonces;
/// Native owner qualification primitive; not a server route activation API.
#[cfg(unix)]
pub mod graph_owner;
/// Pilot write router over the catalog, legacy writer and owners.
#[cfg(unix)]
pub mod graph_router;
mod graph_store_mounts;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod held_lock;
/// Durable, native receiver completion evidence; no replay API.
pub mod knot_completion;
pub mod member_boundary;
mod ownership;
mod ownership_fence;
#[cfg(not(target_arch = "wasm32"))]
mod ownership_latch;
#[cfg(not(target_arch = "wasm32"))]
mod ownership_scope;
/// Signed-read nonces, kept apart from the graph database's single writer.
#[cfg(not(target_arch = "wasm32"))]
pub mod read_nonce_ledger;
/// Legacy-file fence for graphs routed to their own owner (per-graph pilot).
mod routed_fence;
pub use routed_fence::{FenceClass, FencedColumn};
/// Canonical producer slice copy between files (per-graph pilot parity).
mod routed_slice;
pub use routed_slice::{SliceFact, slice_multiset};
#[cfg(unix)]
mod bounded_sort;
/// Fenced reverse reconciliation of a routed graph back to legacy (pilot).
mod routed_reverse;
#[cfg(all(unix, feature = "ownership-witness-s3"))]
pub mod set_cutover;
#[cfg(unix)]
pub mod set_lifecycle;
/// Offline, pre-enrollment graph-set preparation; never publishes a route.
#[cfg(unix)]
pub mod set_prepare;
#[cfg(unix)]
pub mod set_reverse;
pub use routed_reverse::{
    GraphFact, OwnerLock, ReversePlan, ReverseReceipt, ReverseState, WITNESS_STATE,
    graph_multiset_sha256, lock_owner_file, validate_reverse_catalogs,
};
#[cfg(unix)]
mod writer_lease;
#[cfg(windows)]
#[path = "writer_lease_windows.rs"]
mod writer_lease;
#[cfg(all(test, unix))]
#[path = "writer_lease_windows.rs"]
mod writer_lease_windows_controls;
// Dormant enrollment inventory: native identity fields, no startup wiring.
mod ownership_admission;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod ownership_admission_fixture;
#[cfg(all(unix, feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
pub(crate) mod ownership_enroll;
#[cfg(all(unix, feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
mod ownership_enroll_pilot;
#[cfg(not(target_arch = "wasm32"))]
mod ownership_inventory;
#[cfg(all(unix, feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
pub use ownership_enroll_pilot::{
    PilotEnroll, PilotRetire, enroll_pilot_owner, retire_pilot_owner, retire_pilot_set_owner,
};
#[cfg(all(unix, feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
pub(crate) mod ownership_retire;
#[cfg(all(unix, feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
pub use ownership_retire::SetRetirement;
// Protected per-lineage authority journal (aegis-s24.8 P1); native only.
#[cfg(not(target_arch = "wasm32"))]
mod ownership_journal;
mod ownership_startup;
#[cfg(test)]
mod ownership_startup_tests;
pub(crate) mod release;
pub use ownership::OwnershipState;
#[cfg(test)]
mod ownership_held_handle_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod ownership_pin_tests;
#[cfg(test)]
mod ownership_stage_a_tests;
#[cfg(test)]
mod ownership_tests;
mod poststate_profile;
mod validator_observation;
pub use validator_observation::ValidatorObservation;
#[cfg(feature = "shacl")]
mod shacl_focus;
#[cfg(feature = "shacl")]
pub(crate) mod shacl_focus_context;
mod shacl_new_graph;
mod shacl_poststate;
mod shacl_reference_context;
#[cfg(feature = "shacl")]
mod shacl_subclass;
pub use decision_nonces::DecisionNonceSpend;
pub use poststate_profile::PoststateProfile;
pub mod demotions;
#[cfg(test)]
mod demotions_tests;
mod episode_retract;
pub mod events;
mod events_history;
mod events_retention;
pub mod fluent_guard;
mod fluent_persistence;
#[cfg(all(test, feature = "shacl"))]
mod fluent_persistence_tests;
pub mod forks;
mod forks_merge;
mod freeze;
mod freeze_copy;
mod freeze_delete;
mod freeze_io;
mod gate;
mod graph_events;
mod identity;
pub mod import;
pub mod inferred;
pub mod labels;
pub mod labels_advisory;
pub mod lapse;
mod literal_identity;
mod literal_overlay;
mod mapping_atomic;
mod mapping_writes;
mod migrate;
mod named_graphs;
mod open;
mod read_composed;
mod term_space;
pub(crate) use open::open_file_immutable;
mod graph_creation;
mod graph_creators;
mod graph_metadata;
pub mod ops;
pub mod overlays;
mod projections;
pub mod push;
pub mod push_outbox;
pub mod queries;
pub mod read_model;
mod reads;
mod transaction_reads;
mod writer_scope;
// Source-stage writer reader; no production caller is admitted yet.
#[allow(dead_code)]
mod slot_reads;
mod value_reads;
// Library read only: no server route, MCP tool or stored query exposes it.
pub mod receipt_evidence;
// Source-stage prepared-cut bridge; no production caller or admission authority.
#[allow(dead_code)]
pub(crate) mod slot_read_batch;
// Private prototype only; no server, CLI or production configuration entry.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod reserved_admission_fixture;
pub use projections::{
    GroupBy, PROJECTION_ROWS_MAX, ProjectionAggregate, ProjectionCertificate, ProjectionRows,
    ProjectionStatus, ProjectionSummary, RowsAfter, SUMMARY_MAX_COUNTS, SUMMARY_MAX_DIMENSIONS,
    SummaryCount,
};
mod claim_batch;
pub(crate) mod claim_owners;
#[cfg(feature = "owl")]
mod ontology_window;
mod predicate_cas;
mod query_snapshot;
mod registry;
pub mod registry_list;
pub mod respace;
mod respace_map;
mod retract_triples;
mod retraction;
mod retraction_gate;
mod search_scope_policy;
mod serialize;
mod set;
mod settings;
#[cfg(not(target_arch = "wasm32"))]
pub mod snapshot_upload;
mod source_claims;
pub mod source_tag;
#[cfg(test)]
mod source_tap_tests;
pub mod terms;
pub mod wal;
pub(crate) use terms::TermCache;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod attestation_tests;
#[cfg(test)]
mod canonical_statement_tests;
#[cfg(test)]
mod term_space_tests;
#[cfg(test)]
mod tests;

use crate::config::{
    EmbeddingConfig, GovernanceConfig, OwlConfig, ResolutionConfig, SearchConfig, ShaclConfig,
};
use crate::embedding::EmbeddingProvider;
use crate::error::{Error, Result};
use crate::governance::PolicyRegistry;
use crate::types::Value;
use crate::vector::KnowledgeVectorStore;
use crate::vector_delegate::DelegatingVectorStore;
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::Arc;

/// A memoized shape revision and the key it was computed under; see
/// `crate::replicate_shapes::revision`.
pub(crate) type ShapesRevisionMemo = ((i64, i64, i64, u64), String);

/// The core fact log store backed by `SQLite`.
pub struct Store {
    /// One admission pin and nonblocking check latch for this writer. Replacing
    /// SQLite's single commit callback must never create a fresh admission.
    /// Drop this reference before `conn`: its callback then owns the last
    /// reader reference and releases it before the writer closes, preserving
    /// SQLite's last-writer WAL/SHM cleanup.
    ownership_fence: Option<Arc<ownership_fence::CommitFence>>,
    pub(crate) conn: Connection,
    // Release the writer connection before its native lifetime admission lease.
    #[cfg(any(unix, windows))]
    writer_lease: Option<Arc<writer_lease::Lease>>,
    /// v1 verdict-signing identity (ed25519, host-file key). When set, the
    /// governance committed-tier evaluator signs verdicts (aegis-g1al / the
    /// loom, Phase 0). The server loads it at startup; None → verdicts are
    /// evaluated but unsigned.
    pub(crate) signing: Option<Arc<crate::signing::SigningIdentity>>,
    pub(crate) embedding_provider: Option<Arc<dyn EmbeddingProvider>>,
    pub(crate) embedding_config: EmbeddingConfig,
    /// Entity-resolution policy applied on the episode write paths. Defaults to
    /// disabled; the server sets it from `[quipu.resolution]` at startup so
    /// dedup actually fires on ingest (hq-uye).
    pub(crate) resolution_config: ResolutionConfig,
    pub(crate) resolution_cache: crate::resolution::cache::SharedCache,
    /// Search/limit guardrails. Defaults are conservative; the server sets
    /// these from `[quipu.search]` at startup so callers can't request
    /// unbounded result sets (hq-gkd).
    pub(crate) search_config: SearchConfig,
    pub(crate) rank_batch:
        std::cell::RefCell<Option<std::sync::Arc<crate::lexical::shared::Batch>>>,
    pub(crate) vector_ranking:
        std::cell::RefCell<Option<std::sync::Arc<crate::vector::shared_ranking::SharedRanking>>>,
    /// The name lookup this reader shares, and the store version it holds.
    pub(crate) shared_names: std::cell::RefCell<
        Option<(
            std::sync::Arc<crate::mcp::tools::search_fusion::exact_name::shared::SharedNames>,
            i64,
        )>,
    >,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) attest_gateway_max_lifetime_secs: u64,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) search_readers: std::cell::RefCell<crate::search_parallel::Readers>,
    pub(crate) created_fact_schema: bool,
    pub(crate) labels_config: crate::config::LabelsConfig,
    pub(crate) import_policy_config: crate::config::ImportPolicyConfig,
    /// SHACL validation policy. When `validate_on_write` is set, episode
    /// ingest is validated against the persistently-loaded shapes (hq-c6s).
    pub(crate) shacl_config: ShaclConfig,
    /// Declared current-state projections (aegis-tg5 F2), set from
    /// `[[quipu.projections]]` at startup and copied to pooled readers.
    pub(crate) projection_defs: Vec<crate::config::ProjectionConfig>,
    /// Explicit per-operation shapes, restored when the scoped operation ends.
    pub(crate) write_shapes: Option<String>,
    /// Explicit referenced-type dataset for one destination and operation.
    pub(crate) write_reference_graphs: Option<(i64, Vec<i64>)>,
    /// Exact (subject, predicate, object) IRIs a participant batch derived
    /// from enlisted type sources (aegis-n0wc.5 slice B): extra post-state
    /// SHACL context for one operation, never facts and never focuses.
    pub(crate) derived_type_context: Option<Vec<[String; 3]>>,
    /// Time spent in the post-state SHACL write gate since the last
    /// [`Store::take_poststate_profile`] (aegis-wlf0). Accumulated, never read
    /// by the gate itself, so it cannot change a write decision.
    pub(crate) poststate_profile: PoststateProfile,
    validator_observation: std::cell::RefCell<Option<validator_observation::ObservationState>>,
    #[cfg(feature = "owl")]
    pub(super) owl_cache_source: Option<crate::resolver_contract::ContentDigest>,
    /// Whether `idx_current_g` has the exact current-membership definition,
    /// memoized against `PRAGMA schema_version` (aegis-ek4): a correlated
    /// named-graph leaf asks once per outer row.
    pub(crate) current_g_index: std::cell::Cell<Option<(i64, bool)>>,
    /// Prefix bindings shared with this process's other connections to the
    /// same database; see [`crate::compact::PrefixMap::from_store`].
    pub(crate) prefix_memo: crate::compact::shared::Handle,
    /// Optional transaction-time page projection for this connection.
    pub(crate) page_index:
        std::cell::RefCell<Option<crate::sparql::historical_page::maintained::Index>>,
    /// Replication shape revision memo; see `crate::replicate_shapes::revision`.
    pub(crate) shapes_revision: std::cell::RefCell<Option<ShapesRevisionMemo>>,
    /// OWL write-time constraint policy (aegis-bmqup).
    pub(crate) owl_config: OwlConfig,
    /// Ontology built from the stored ontologies, cached because the write gate
    /// would otherwise re-parse every stored TTL on EVERY transaction. Set to
    /// `None` to invalidate — `load_ontology`/`remove_ontology` do exactly that,
    /// so a newly loaded axiom is enforced on the very next write rather than
    /// after a restart.
    #[cfg(feature = "owl")]
    pub(crate) owl_cache: Option<Box<crate::owl::Ontology>>,
    /// Governance enforcement policy. When `enforce_on_write` is set, the write
    /// path evaluates `boundary:"action"` policies against the pending state and
    /// rejects a write that leaves a governed target non-compliant (the loom's
    /// write-time gate). Default disabled. See `docs/design/policy-edit-hooks.md`.
    pub(crate) governance_config: GovernanceConfig,
    /// Cached registry of active action-boundary policies, indexed by target
    /// type. Built lazily on the first enforced write and invalidated when a
    /// transaction defines or amends a policy. `None` = not yet built / stale.
    pub(crate) policy_registry: Option<PolicyRegistry>,
    /// Verdicts the write gate decided and has not yet written. Staged rather
    /// than emitted in place because a DENIED write is rolled back, and a
    /// verdict written inside that savepoint would go with it — losing exactly
    /// the record worth keeping. Drained after the savepoint resolves.
    pub(crate) pending_verdicts: Vec<crate::governance::verdict_facts::PendingVerdict>,
    /// `DecisionRequest`s the escalation router decided to open. Staged for the
    /// same reason the verdicts are: the refusal that opens one also rolls the
    /// savepoint back, and a request written in place would vanish with it —
    /// leaving a refusal with nothing for an operator to act on.
    pub(crate) pending_requests: Vec<crate::governance::router::PendingRequest>,
    /// The gate refusal of the CURRENT write, staged by the gate that refused
    /// inside the `quipu_transact` savepoint and recorded as a `write.refused`
    /// event AFTER that savepoint has rolled back (camayoc-0d3) — an event
    /// inserted before the rollback would die with it, same reason as
    /// `pending_verdicts`. Taken (and thus cleared) on the write's error path.
    pub(crate) pending_refusal: Option<events::PendingRefusal>,
    /// What a refused write leaves for replay, captured by the gate INSIDE the
    /// savepoint (the post-state it judged exists only there) and recorded after
    /// the rollback alongside the verdicts it backs — same ordering problem,
    /// same answer. See `crate::governance::quarantine`.
    pub(crate) pending_quarantine: Option<crate::governance::quarantine::Capture>,
    /// Set only on the throwaway copy a verdict replay builds: the verdict flush
    /// hands what the gate decided to the replayer instead of writing it.
    pub(crate) replay_capture: Option<crate::governance::quarantine::ReplayCapture>,
    /// The gate's clock, pinned for one evaluation. Escalation expiry reads it,
    /// so a replay can re-run the gate at the instant the original ran rather
    /// than at wall-clock now. `None` outside an evaluation.
    pub(crate) gate_clock: Option<i64>,
    /// The principal-and-agent chain the current caller is acting under (SARC
    /// §9.6's `P`). Empty means unattributed, which is NOT the same as
    /// unconstrained — see `enforce_graph_authority`.
    pub(crate) principal_chain: Vec<String>,
    /// True while the store is writing verdict facts. The gate honours it and
    /// skips: a policy targeting `aegis:Verdict` would otherwise deny the
    /// verdict recording its own denial.
    pub(crate) recording_verdicts: bool,
    /// The one registration a console bootstrap may create, set only for the
    /// duration of `transact_trust_root_bootstrap` (aegis-kzt0ql.9.4).
    pub(crate) trust_root_bootstrap: Option<String>,
    /// Base namespace new IRIs are minted under on the episode write paths.
    /// Defaults to the built-in aegis namespace; the server sets it from
    /// `[quipu].base_ns` at startup so a non-aegis deployment does not silently
    /// mint aegis IRIs (aegis-4h3x). An IRI namespace is data identity, not a
    /// setting — it cannot be changed after the first write without orphaning
    /// every fact already stored, so the configured value MUST reach the ingest
    /// path. Before this field, `config.base_ns` was read by nothing and every
    /// REST/MCP ingest hardcoded `DEFAULT_BASE_NS`.
    pub(crate) base_ns: String,
    /// Code-entity IRI base, from `[quipu].code_base` (empty when unset).
    pub(crate) code_base: String,
    /// Vocabulary term map, loaded from `[quipu].vocabulary_map` at startup.
    /// Empty by default (every term under `base_ns`).
    pub(crate) vocabulary: std::sync::Arc<crate::term_vocabulary::VocabularyMap>,
    pub(crate) namespace_settings: crate::entity_namespaces::Settings,
    /// When set, vector search is delegated to an external provider (e.g.
    /// Bobbin's `LanceDB`). Auto-embedding on write is skipped.
    pub(crate) vector_delegate: Option<DelegatingVectorStore>,
    /// When set, vector operations use this local backend instead of the
    /// built-in `SQLite` vectors table. Unlike `vector_delegate`, this is a
    /// full read+write backend and auto-embedding still works.
    pub(crate) local_vector_backend: Option<Box<dyn KnowledgeVectorStore + Send + Sync>>,
    /// Registered transaction observers. Called after each successful
    /// `transact()`. Feature-gated behind `reactive-reasoner`.
    #[cfg(feature = "reactive-reasoner")]
    pub(crate) observers: Vec<Arc<dyn TransactObserver>>,
    /// Advisory events queued by the CURRENT write's pre-validation (event
    /// P3: `quipu:onViolation "emit"` shapes, event-based design §5/§7). Drained by
    /// `emit_events` INSIDE the write's savepoint, so they commit or roll back
    /// atomically with the facts they describe. `RefCell` because the emit
    /// path runs under `&self`; single-connection Store is not `Sync`-shared.
    pub(crate) pending_write_events: std::cell::RefCell<Vec<PendingWriteEvent>>,
    /// When true, auto-embed after a write COLLECTS work (texts + closes)
    /// instead of running the multi-second ONNX embed inline under the
    /// caller's lock; the caller drains via [`Store::take_deferred_embed`],
    /// embeds lock-free, and writes back with [`Store::apply_deferred_embed`]
    ///. Default false: the CLI and library inline path is
    /// unchanged.
    pub(crate) defer_auto_embed: bool,
    /// Un-drained deferred embed work from committed transactions. The server
    /// drains this after every write handler; work only accumulates here
    /// within a single locked write section.
    pub(crate) pending_embed: Option<crate::embedding::DeferredEmbed>,
    /// Read-only databases mounted alongside this one (quipu #75). Empty for
    /// every store that did not ask for attachments, which is the default and
    /// must stay indistinguishable from before the feature existed.
    pub(crate) attachments: Vec<attach::Attachment>,
    /// The pinned composition exposes aliases by indexed lookup, without a startup table.
    pub(crate) alias_view: bool,
    /// Manifests surfaced from attached knowledge packs (quipu #82).
    pub(crate) pack_manifests: Vec<(String, crate::pack::Manifest)>,
    /// First observed topology per bounded acquisition scope. Never inferred
    /// from another connection's main transaction or current configuration.
    pub(crate) acquisition_anchors:
        std::cell::RefCell<std::collections::BTreeMap<Vec<String>, (String, i64)>>,
    /// Connection/topology incarnation prevents reopen and runtime-remount ABA.
    pub(crate) acquisition_incarnation: String,
    /// The table source a composed query reads `facts` from — see
    /// [`attach::build_facts_source`]. Exactly `"facts"` with no attachments,
    /// which is the byte-identical SQL every query built before quipu #75.
    ///
    /// A cached `String` rather than the design's `Cow<'_, str>`: building it
    /// reads each attachment's `terms` table for its meta-graph id, and a
    /// triple pattern is evaluated per BGP per solution — recomputing it per
    /// query would put a `SELECT` behind every one. It is fixed at open, as the
    /// attachments themselves are.
    pub(crate) facts_source: String,
    /// The SQL [`Self::resolve`] uses to turn a term id back into an IRI — see
    /// [`attach::build_resolve_sql`]. Exactly today's single-table query with
    /// no attachments.
    pub(crate) resolve_sql: String,
    /// Memoized term dictionary — see [`TermCache`].
    pub(crate) term_cache: std::cell::RefCell<TermCache>,
    /// Resident read models, one per graph, built on demand (quipu-nip) —
    /// see [`read_model::ReadModel`] and [`Store::read_model_for`]. The
    /// combined size is bounded by `read_model_max_triples`, so a large ROOT
    /// past the budget keeps the SQL path while a small derived graph stays
    /// resident.
    pub(crate) read_model:
        std::cell::RefCell<std::collections::HashMap<i64, read_model::ReadModel>>,
    /// Last graph projection, memoized with a tx stamp (quipu-tz5) — see
    /// [`crate::graph::project_cached`].
    pub(crate) projected_graph: std::cell::RefCell<Option<crate::graph::ProjectionCacheEntry>>,
    /// Whether SPARQL consults the read model. Off by default — see
    /// [`Store::set_read_model_enabled`] for the measurements that decided it.
    pub(crate) read_model_enabled: std::cell::Cell<bool>,
    /// Set while a write holds an open savepoint. See
    /// [`Store::write_in_progress`].
    pub(crate) write_in_progress: std::cell::Cell<bool>,
    /// Ceiling on the resident read model's size — see
    /// [`Store::set_read_model_max_triples`].
    pub(crate) read_model_max_triples: std::cell::Cell<usize>,
    /// Graph fact counts behind [`Store::read_model_affordable`], each with
    /// the stopwatch started when it was taken (aegis-xdvg.3). See
    /// [`read_model::AFFORDABILITY_COUNT_TTL`].
    pub(crate) affordability_counts:
        std::cell::RefCell<std::collections::HashMap<i64, (crate::time::Stopwatch, usize)>>,
    /// Graph fact counts taken within the current query's read snapshot,
    /// present only while a [`read_model::QueryCountSnapshot`] is installed.
    /// See [`Store::read_model_affordable`].
    pub(crate) query_fact_counts: std::cell::RefCell<Option<std::collections::HashMap<i64, usize>>>,
    /// Visible GRAPH-variable candidates scoped to one query read snapshot.
    pub(crate) query_graphs:
        std::cell::RefCell<Option<crate::sparql::pattern::graph_var::Snapshot>>,
    /// Explicit graph-store owners for write refusal and default search.
    pub(crate) graph_stores: Vec<crate::config::GraphStoreConfig>,
    /// Graph ids the attachments contribute, as registered in `main.graphs`
    /// (aegis-xacr). Recomputed wherever `facts_source` is, so the two cannot
    /// disagree. Empty on an unattached store.
    pub(crate) attached_graphs: Vec<i64>,
    /// Set for the length of one query that can read no attached graph — see
    /// [`Store::scope_composition`]. While set, the store answers as if it
    /// had no attachments.
    pub(crate) composition_suspended: std::cell::Cell<bool>,
}

/// An advisory event observed before a write and appended with it (P3).
#[derive(Debug, Clone)]
pub struct PendingWriteEvent {
    /// Event type, e.g. `shacl.violation`.
    pub event_type: String,
    /// The subject entity IRI (e.g. the violating focus node).
    pub subject: Option<String>,
    /// Structured detail (shape, message, component, path, severity).
    pub payload: serde_json::Value,
}

/// A summary of what changed in a committed transaction.
///
/// Built by [`Store::transact`] after the `SQLite` commit succeeds and
/// delivered to every registered [`TransactObserver`]. Observers can
/// inspect which facts were asserted or retracted and decide whether to
/// react (e.g. re-derive affected rules).
#[cfg(feature = "reactive-reasoner")]
#[derive(Debug, Clone)]
pub struct Delta {
    /// The authoritative graph this transaction changed.
    pub graph: i64,
    /// The transaction id that produced this delta.
    pub tx: i64,
    /// Facts that were asserted in this transaction.
    pub asserts: Vec<Datum>,
    /// Facts that were retracted in this transaction.
    pub retracts: Vec<Datum>,
    /// The `source` tag on the transaction (e.g. `"reasoner:R1"`).
    /// Observers use this to avoid re-triggering on their own output.
    pub source: Option<String>,
}

/// Trait for components that want to react to committed transactions.
///
/// Register an observer via [`Store::add_observer`]. After every
/// successful [`Store::transact`] call, the store builds a [`Delta`]
/// and calls [`after_commit`](TransactObserver::after_commit) on each
/// registered observer in registration order.
///
/// **Recursion safety:** observers must check `delta.source` and skip
/// transactions they produced — otherwise they will recurse infinitely.
/// The observer dispatch clones the observer vec before calling, so
/// calling `store.transact()` inside `after_commit` is safe.
#[cfg(feature = "reactive-reasoner")]
pub trait TransactObserver: Send + Sync {
    /// Called after a transaction commits. May call `store.transact()`
    /// to persist derived facts. Must skip its own output via
    /// `delta.source` to avoid infinite recursion.
    fn after_commit(&self, store: &mut Store, delta: &Delta) -> crate::error::Result<()>;

    /// Fixed name this observer's cost is logged under. Never data.
    fn name(&self) -> &'static str {
        "other"
    }
}

/// A write-side assertion or retraction within a transaction.
#[derive(Debug, Clone)]
pub struct Datum {
    pub entity: i64,
    pub attribute: i64,
    pub value: Value,
    pub valid_from: String,
    pub valid_to: Option<String>,
    pub op: crate::types::Op,
}

/// Temporal query parameters.
pub struct AsOf {
    /// Maximum transaction id to consider (None = latest).
    pub tx: Option<i64>,
    /// Point-in-time for valid-time filtering (None = current).
    pub valid_at: Option<String>,
}

impl Store {
    /// Queue an advisory event to ride the NEXT write's savepoint (event P3).
    /// Cleared by the write (commit or not); callers on an aborted path should
    /// call [`Store::clear_pending_write_events`] so nothing leaks forward.
    pub fn queue_write_event(&self, ev: PendingWriteEvent) {
        self.pending_write_events.borrow_mut().push(ev);
    }

    /// Drop any queued advisory events (abort-path hygiene).
    pub fn clear_pending_write_events(&self) {
        self.pending_write_events.borrow_mut().clear();
    }

    /// Graph-size counts for the /metrics gauges: (entities, facts,
    /// predicates) over LIVE root-graph facts — the same liveness predicate the
    /// query layer uses (`op = 1 AND g = 0 AND valid_to IS NULL`). One SQL
    /// aggregate pass, including distinct counts. Its cost grows with the live
    /// graph; the server refreshes it in the background, never on each scrape.
    pub fn graph_counts(&self) -> Result<(u64, u64, u64)> {
        let mut stmt = self.conn.prepare(
            "SELECT COUNT(DISTINCT e), COUNT(*), COUNT(DISTINCT a) FROM facts \
             WHERE op = 1 AND g = 0 AND valid_to IS NULL",
        )?;
        let mut rows = stmt.query([])?;
        let row = rows.next()?.expect("aggregate always returns one row");
        Ok((
            u64::try_from(row.get::<_, i64>(0)?).unwrap_or(0),
            u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
            u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
        ))
    }

    /// The /stats triple counts: (facts, entities, predicates) over the triples
    /// `SELECT ?s ?p ?o WHERE { ?s ?p ?o }` answers, computed WITHOUT
    /// materialising them (aegis-67p0lj).
    ///
    /// Same population as that query: live ROOT rows (`g = 0 AND op = 1 AND
    /// valid_to IS NULL`), one triple per `(e, a, term_key(v))`. Repeated
    /// assertions and different encodings of one term (`"1"^^xsd:integer` and
    /// `"01"^^xsd:integer`) count once, exactly as `collect_visible_facts`
    /// dedups them. This differs from [`Store::graph_counts`], which counts
    /// physical rows.
    ///
    /// Rows stream in `(e, a)` order and only the current `(e, a)` group's term
    /// keys are held, so memory is bounded by the largest group, not the store.
    /// The query it replaces built every row (one production store, 2026-11-04:
    /// ~3.0M triples, a transient ~3 GB allocation per call).
    pub fn current_triple_counts(&self) -> Result<(u64, u64, u64)> {
        let mut stmt = self.conn.prepare(
            "SELECT e, a, v FROM facts \
             WHERE g = 0 AND op = 1 AND valid_to IS NULL ORDER BY e, a",
        )?;
        let mut rows = stmt.query([])?;
        let (mut facts, mut entities) = (0u64, 0u64);
        let mut predicates = std::collections::HashSet::new();
        let mut group: Option<(i64, i64)> = None;
        let mut last_entity: Option<i64> = None;
        let mut terms: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();
        while let Some(row) = rows.next()? {
            let (e, a): (i64, i64) = (row.get(0)?, row.get(1)?);
            if group != Some((e, a)) {
                terms.clear();
                group = Some((e, a));
            }
            let bytes = row.get_ref(2)?.as_blob().map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    2,
                    rusqlite::types::Type::Blob,
                    Box::new(e),
                )
            })?;
            let key = crate::Value::from_bytes(bytes)?.term_key();
            if terms.insert(key) {
                facts += 1;
                predicates.insert(a);
                if last_entity != Some(e) {
                    entities += 1;
                    last_entity = Some(e);
                }
            }
        }
        Ok((facts, entities, predicates.len() as u64))
    }

    /// The latest committed transaction id (0 for an empty store).
    ///
    /// Cheap (indexed MAX on the rowid-keyed transactions table) and
    /// monotonic, so callers can use it as a change-generation stamp for
    /// caches of derived read-side data: rebuild when it moves, reuse when it
    /// hasn't. Motivated by the spotlight reader-starvation incident, where
    /// re-deriving the labeled-entity list under the store lock on every call
    /// starved all readers.
    pub fn latest_tx_id(&self) -> Result<i64> {
        let mut stmt = self
            .conn
            .prepare("SELECT COALESCE(MAX(id), 0) FROM transactions")?;
        let mut rows = stmt.query([])?;
        match rows.next()? {
            Some(row) => Ok(row.get(0)?),
            None => Ok(0),
        }
    }

    /// The newest transaction whose source contains `fragment`, if any.
    /// Used to recognise a decisions file that was already applied.
    pub fn find_transaction_by_source(&self, fragment: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM transactions WHERE instr(source, ?1) > 0 \
                 ORDER BY id DESC LIMIT 1",
                params![fragment],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Retrieve a transaction by id.
    pub fn get_transaction(&self, tx_id: i64) -> Result<Option<crate::types::Transaction>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, timestamp, actor, source FROM transactions WHERE id = ?1")?;
        let mut rows = stmt.query(params![tx_id])?;
        match rows.next()? {
            Some(row) => Ok(Some(crate::types::Transaction {
                id: row.get(0)?,
                timestamp: row.get(1)?,
                actor: row.get(2)?,
                source: row.get(3)?,
            })),
            None => Ok(None),
        }
    }

    // -- SQL access (for SPARQL evaluator) --

    /// Prepare a SQL statement against the underlying connection.
    pub(crate) fn prepare(&self, sql: &str) -> Result<rusqlite::Statement<'_>> {
        Ok(self.conn.prepare(sql)?)
    }

    /// Prepare through the connection's statement cache. For SQL the
    /// evaluator re-issues once per outer row (a nested-loop BGP step, a
    /// correlated EXISTS): the text is identical per row and only the bound
    /// parameters change, so parsing and planning it again for every row was
    /// most of a board aggregate's time (aegis-ek4).
    pub(crate) fn prepare_cached(&self, sql: &str) -> Result<rusqlite::CachedStatement<'_>> {
        Ok(self.conn.prepare_cached(sql)?)
    }
}

/// The space a bare connection allocates from (quipu #74).
///
/// A store with no local row predates the registry, and a legacy store is space
/// 0 by definition — so the absence reads as 0 rather than as an error.
pub(crate) fn local_term_space(conn: &Connection) -> Result<i64> {
    let space: Option<i64> = conn
        // Each scan of a composed store asks; cache the statement, not the row.
        .prepare_cached("SELECT space FROM term_spaces WHERE local = 1")?
        .query_row([], |r| r.get(0))
        .optional()?;
    Ok(space.unwrap_or(0))
}

/// Intern an IRI, allocating within this database's term space (quipu #74).
///
/// Takes a bare `Connection` because `migrate_graph_labels` interns the
/// meta-graph IRI before a `Store` exists, and that intern must be space-aware
/// for exactly the same reason every other one is.
///
/// ## ⛔ `k` MUST be derived from the table, never from an independent counter.
///
/// Space 0 is already densely occupied on every existing store, at positions
/// this code did not choose: measured on a fresh store, `id 1` is the reserved
/// meta-graph and the first user term is `2`, and on a store migrated long
/// after creation the meta-graph sits at whatever rowid happened to be next.
/// An allocator that invents `k` from its own counter hands back an id that is
/// already bound — silently repointing a live term. That is the failure this
/// branch exists to prevent, and `allocation_never_returns_an_id_already_bound`
/// is the test that catches it (verified by sabotage: a naive counter fails 5
/// of the 8 tests in that file).
///
/// The space-0 branch below keeps the literal rowid path, which is what makes
/// allocation byte-identical to pre-#74 and is the reason #74 is inert by
/// default. **But note what is NOT true:** "space 0 must delegate to the rowid"
/// cannot be enforced by a test, because the `else` branch computes
/// `MAX(id) + 1` within the space and for space 0 that IS the rowid — the two
/// are the same function. Sabotage confirmed it: disabling this branch entirely
/// changed no observable behaviour. The rowid path is kept for clarity and
/// because it is obviously right, not because anything would catch its removal.
/// The property that is genuinely load-bearing is the one in the heading.
///
/// If some future change needs `k` for space 0 from any source other than the
/// table, that is a STOP and a fresh go/no-go — not an implementation detail
/// (sattler, ruled 2026-08-06).
pub(crate) fn intern_in_space(conn: &Connection, iri: &str) -> Result<i64> {
    // Already interned is the overwhelmingly common path and is space-agnostic.
    let existing: Option<i64> = conn
        .query_row("SELECT id FROM terms WHERE iri = ?1", params![iri], |r| {
            r.get(0)
        })
        .optional()?;
    if let Some(id) = existing {
        return Ok(id);
    }

    let space = local_term_space(conn)?;
    if space == 0 {
        // The rowid path, unchanged. See the ⛔ note above.
        conn.execute(
            "INSERT OR IGNORE INTO terms (iri) VALUES (?1)",
            params![iri],
        )?;
    } else {
        // Allocate the next free id WITHIN this space's half-open range. A
        // fresh non-zero-space store has an empty `terms`, where the rowid
        // would be 1 — outside the space entirely — so the id is explicit.
        // `k` starts at 1, exactly as it does in space 0. The base `s * 2^40`
        // (k = 0) is deliberately never allocated: space 0 reserves id 0 for
        // ROOT_GRAPH, and giving every space the identical k-range is what lets
        // "legacy ids are 1..n" mean "space 0", rather than nearly meaning it.
        let lo = space * crate::schema::SPACE_SIZE;
        let hi = lo + crate::schema::SPACE_SIZE;
        let next: i64 = conn.query_row(
            "SELECT COALESCE(MAX(id), ?1) + 1 FROM terms WHERE id >= ?1 AND id < ?2",
            params![lo, hi],
            |r| r.get(0),
        )?;
        if next >= hi {
            return Err(Error::InvalidValue(format!(
                "term space {space} is exhausted ({} terms); \
                 respace this database into a fresh space",
                crate::schema::SPACE_SIZE
            )));
        }
        conn.execute(
            "INSERT OR IGNORE INTO terms (id, iri) VALUES (?1, ?2)",
            params![next, iri],
        )?;
    }

    Ok(
        conn.query_row("SELECT id FROM terms WHERE iri = ?1", params![iri], |r| {
            r.get(0)
        })?,
    )
}
