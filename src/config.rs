//! Configuration for Quipu — loaded from `.bobbin/config.toml` `[quipu]` section.
//!
//! Config resolution order:
//! 1. CLI flags (highest priority)
//! 2. `.bobbin/config.toml` in current directory
//! 3. `~/.config/bobbin/config.toml`
//! 4. Built-in defaults

use std::path::PathBuf;

use serde::Deserialize;

mod attachments;
mod attest_gateway_lifetime;
mod federation;
mod graph_sets;
mod graph_stores;
pub use graph_sets::GraphSetsConfig;
pub use graph_stores::GraphStoreConfig;
pub(crate) mod ingest_pilot;
pub use ingest_pilot::{IngestPilotConfig, PilotReadsConfig};
mod quarantine;
mod query_capture;
pub use quarantine::QuarantineConfig;
mod search_defaults;
mod search_exclusions;
pub(crate) use search_exclusions::GraphExclusion;
mod vector_backend;
pub use attachments::{
    AttachmentConfig, describe_attachments, open_with_configured_attachments, resolve_attachments,
};
pub use federation::{EndpointPendant, FederationConfig, RemoteEndpoint};
pub use query_capture::QueryCaptureConfig;
#[cfg(all(feature = "remote", not(target_arch = "wasm32")))]
mod endpoint_pointers;
pub use vector_backend::install_vector_backend;

/// The single source of truth for how aggressively search layers oversample
/// candidates before post-filtering. Previously scattered as inline `*10`,
/// `*5`, `*3` literals across the search/graphiti/vector paths (hq-gkd).
pub const DEFAULT_OVERSAMPLE_FACTOR: usize = 10;

/// Graph-label enforcement floors (quipu #68, graph-labels.md §5).
///
/// **All unset by default, and unset means zero behaviour change** — no query
/// is ever refused by a store that has not configured a floor.
///
/// ⚠️ **These are NOT access control.** A floor refuses a *query*; it does not
/// hide rows, and nothing stops a caller who names a graph directly from
/// reading it. `aegis:authorityOver` gates writes only; a read-side authority
/// check does not exist and is not built here. Presenting trust labels as a
/// confidentiality boundary would repeat the `group_id` mistake this stack
/// already documents (graph-labels.md §11).
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LabelsConfig {
    /// Refuse queries whose composed dataset freshness is below this
    /// (`fresh` | `recomputing` | `stale`). Unset = no freshness floor.
    pub min_freshness: Option<String>,

    /// Refuse queries whose composed trust rank is below this.
    ///
    /// **Must be set together with [`LabelsConfig::min_trust_chain`].** A bare
    /// rank floor is exactly the category error the trust axis refuses at
    /// runtime: a rank means nothing outside the chain that declared it, so
    /// "at least 30" is unanswerable until you say *thirty in which chain*.
    /// The design writes this as a single `min_trust`; splitting it is what
    /// makes it checkable rather than a number that silently compares across
    /// vocabularies.
    pub min_trust_rank: Option<i64>,

    /// The chain [`LabelsConfig::min_trust_rank`] is expressed in.
    pub min_trust_chain: Option<String>,

    /// Refuse queries whose composed policy carries any of these obligation
    /// tokens (e.g. `no-export`). Empty = no policy floor.
    pub deny_policy_tokens: Vec<String>,

    /// Refuse queries over graphs declaring any of these data kinds (e.g.
    /// `archive`, to keep frozen graphs out of implicit reads). A BLOCKLIST,
    /// not a minimum: an undeclared kind passes. Empty = no kind floor.
    pub deny_data_kinds: Vec<String>,
}

impl LabelsConfig {
    /// Whether any floor is configured. The fast path: an unconfigured store
    /// does no label work at all on the query path.
    #[must_use]
    pub fn is_unset(&self) -> bool {
        self.min_freshness.is_none()
            && self.min_trust_rank.is_none()
            && self.deny_policy_tokens.is_empty()
            && self.deny_data_kinds.is_empty()
    }
}

/// Search/limit guardrails (hq-gkd). Without these, callers could pass
/// `limit: 1_000_000` and unbounded SPARQL could scan the whole fact log.
#[derive(Debug, Clone)]
pub struct SearchConfig {
    /// Result count used when a caller omits a limit (default: 10).
    pub default_limit: usize,

    /// Hard ceiling a caller-supplied limit is clamped to (default: 1000).
    pub max_limit: usize,

    /// Multiplier for how many candidates to fetch before post-filtering
    /// (default: `DEFAULT_OVERSAMPLE_FACTOR`).
    pub oversample_factor: usize,

    /// Server-side ceiling on rows returned by a SPARQL query, bounding
    /// unbounded (LIMIT-less) scans (default: 10000).
    pub max_sparql_rows: usize,

    /// Wall-clock budget for a single SPARQL query, in milliseconds
    /// (default: 30000; 0 disables). Enforced INSIDE evaluation — a `SQLite`
    /// progress handler interrupts a grinding `sqlite3_step`, and the pattern
    /// evaluator checks the deadline between operators — so a runaway query
    /// stops burning and releases the store lock instead of holding it for its
    /// full runtime (the observed wedge: one unbound
    /// `FILTER(CONTAINS(...))` scan ground >15min while every store request
    /// serialized behind it).
    pub query_timeout_ms: u64,

    /// Wall-clock budget for a whole request measured from ADMISSION, in
    /// milliseconds (default: 0 = disabled).
    ///
    /// `query_timeout_ms` above starts its clock when evaluation begins, so a
    /// request that queued for minutes behind a busy store arrived at a full
    /// budget (aegis-raq1ok: reads reached EXACTLY 0 completions for 9 minutes
    /// while each individual query was comfortably inside its limit). When this
    /// is non-zero the deadline is stamped as the request is admitted instead,
    /// so queue time and execution time share one budget and a request whose
    /// budget expired while waiting is interrupted rather than started.
    ///
    /// Left at 0 the server behaves exactly as it did before this key existed.
    pub request_timeout_ms: u64,

    /// Admission budget for `/episode` alone, in milliseconds (default: 0 =
    /// use `request_timeout_ms`).
    ///
    /// A non-strict `/episode` resolves its nodes on a read connection before it
    /// takes the writer (aegis-xi0), so a longer budget here no longer holds
    /// other writers for its duration. Reads keep `request_timeout_ms`, which is
    /// sized to their own clients.
    pub episode_request_timeout_ms: u64,

    /// Ceiling on INTERMEDIATE binding rows during SPARQL evaluation
    /// (default: 1,000,000; 0 disables). The wall-clock budget alone is not
    /// enough: an exploding join burns its whole timeout at 100% CPU while
    /// holding the store lock before it aborts. This cap stops the explosion
    /// as soon as it is *recognizable* — a join or BGP accumulation whose
    /// output exceeds the cap aborts immediately with a complexity error
    /// naming the limit, usually within milliseconds of going quadratic.
    pub max_join_rows: usize,

    /// Refuse, before it runs, a query that only tests text over every graph:
    /// `GRAPH ?g { ?s ?p ?o FILTER(CONTAINS(STR(?s), "x")) }` and its variants
    /// with nothing bound (default: false). On a large store it can only end at
    /// `query_timeout_ms`; the refusal carries the same advice at once.
    pub refuse_unbound_text_scans: bool,

    /// Graph-anchored search (`anchor` on `/search`, aegis-rcz5ib.8). OFF by
    /// default until its evaluation gate passes; an anchored request on a
    /// server with this off is refused, never silently answered unanchored.
    pub anchored: bool,
    /// Strict ROOT neighborhood planning. Disabled by default.
    pub neighborhood: bool,
    /// SQLite FTS5 keyword search. Automatic activation is new-store only;
    /// an existing store requires explicit configuration to install triggers.
    pub keyword: bool,
    /// Whether keyword was explicitly configured. Set this for programmatic
    /// opt-in on an existing unindexed store; TOML loading tracks it directly.
    pub keyword_explicit: bool,
    /// Ceiling on indexed documents one keyword request may rank (default
    /// 100000; 0 disables). FTS5 scores every match before returning the
    /// best, so a broad one-word query costs time in proportion to how many
    /// documents contain it. Above the ceiling, ranking uses only labels and
    /// type names; if those also exceed it, the keyword leg ranks nothing.
    /// The response then reports `truncated`, `complete: false` and a
    /// `keyword_bound` object.
    pub keyword_rank_max_documents: usize,
    /// Explicit structured candidate filters. SQLite-only, default off.
    pub structured: bool,
    /// Scan the compact `vectors_current` mirror for current-only semantic
    /// search. SQLite-only, default off. Startup installs the mirror (one
    /// backfill transaction) when this is on; turning it off returns reads to
    /// `vectors` at once. See the semantic-search guide for cost and rollback.
    pub compact_vectors: bool,
    /// Keep a shared in-process copy of current vectors. Disable to scan SQLite.
    pub shared_vector_copy: bool,
    /// Longest the server delays its listener, in milliseconds, for the shared
    /// vector copy to load (default 5000). 0 loads it without waiting.
    pub startup_warm_wait_ms: u64,
    /// Hybrid lexical/vector fusion. On by default; `auto` selects it for text
    /// queries with embeddings and a complete, enabled lexical index.
    pub hybrid: bool,
    /// Default mode: auto prefers hybrid with both backends ready, semantic
    /// with embeddings only, and keyword without embeddings.
    pub mode: String,
    /// Semantic contribution, with exact pure-mode endpoints.
    pub alpha: f64,
    /// weighted (min-max scores) or rrf (weighted reciprocal ranks).
    pub fusion: String,
    /// Positive reciprocal-rank denominator offset (default 60).
    pub rrf_k: f64,
    /// Named-graph scope for semantic and hybrid search, and automatic
    /// named-only embedding text. On by default. An existing store's
    /// named-only entities have no vector until bounded backfill prepares
    /// them; keyword and hybrid search still reach them lexically.
    pub named_graphs: bool,
    /// Explicit omitted-search scope: "all" or "root". Unset uses the store's
    /// persisted default: ALL for new stores, ROOT compatibility for old ones.
    pub default_graph_scope: Option<String>,
    /// Explicit omitted-search scope as a graph IRI list. Name
    /// `urn:quipu:graph:root` to keep ROOT in it. Mutually exclusive with
    /// `default_graph_scope`. A listed graph that is not registered yet is
    /// skipped and reported in coverage, so a graph can be listed before its
    /// first write.
    pub default_graphs: Vec<String>,
    /// Graph IRIs excluded from search, including explicit selections.
    /// This is retrieval policy, not a read authorization boundary.
    pub exclude_graphs: Vec<String>,
    /// Literal graph IRI prefixes excluded from every search selection.
    pub exclude_graph_prefixes: Vec<String>,
    /// Fan out ordinary file-backed SQLite search across graph readers.
    pub parallel: bool,
    /// Shared multi-shard ceiling; 0 (default) uses 80% of the remaining
    /// request budget, or 30 seconds without a request deadline.
    /// Single-shard scopes use only the overall request budget.
    pub shard_timeout_ms: u64,
    /// Maximum concurrent graph readers per search handle (default 16).
    pub max_search_shards: usize,
    /// Graphs this store holds only as a frozen copy, because a graph-set owner
    /// file now has them. Set by [`Store::set_moved_graphs`](crate::Store),
    /// never read from configuration.
    pub moved_graphs: std::sync::Arc<[String]>,
}

// Preserve the distinction between an omitted default and an operator opt-in.
// The boolean remains the effective runtime API; startup resolves the omitted
// setting against store age/index state before any lexical DDL can run.
impl<'de> serde::Deserialize<'de> for SearchConfig {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let serde_json::Value::Object(mut fields) = value else {
            return Err(serde::de::Error::custom(
                "search configuration must be a table",
            ));
        };
        let mut config = Self {
            keyword_explicit: fields.contains_key("keyword"),
            ..Self::default()
        };
        macro_rules! read {
            ($($field:ident),* $(,)?) => { $(
                if let Some(value) = fields.remove(stringify!($field)) {
                    config.$field = serde_json::from_value(value).map_err(serde::de::Error::custom)?;
                }
            )* };
        }
        read!(
            default_limit,
            max_limit,
            oversample_factor,
            max_sparql_rows,
            query_timeout_ms,
            request_timeout_ms,
            episode_request_timeout_ms,
            max_join_rows,
            refuse_unbound_text_scans,
            anchored,
            neighborhood,
            keyword,
            keyword_rank_max_documents,
            structured,
            compact_vectors,
            shared_vector_copy,
            startup_warm_wait_ms,
            hybrid,
            mode,
            alpha,
            fusion,
            rrf_k,
            named_graphs,
            default_graph_scope,
            default_graphs,
            exclude_graphs,
            exclude_graph_prefixes,
            parallel,
            shard_timeout_ms,
            max_search_shards
        );
        config
            .validate_graph_prefixes()
            .map_err(serde::de::Error::custom)?;
        Ok(config)
    }
}

impl SearchConfig {
    /// Resolve omitted keyword configuration without activating an old store.
    #[must_use]
    pub fn keyword_for_store(&self, fresh: bool, initialized: bool) -> bool {
        if self.keyword_explicit || !self.keyword {
            self.keyword
        } else {
            fresh || initialized
        }
    }

    /// Resolve a caller-supplied limit: fall back to `default_limit` when
    /// absent, clamp to `max_limit`, and never return 0.
    pub fn clamp_limit(&self, requested: Option<u64>) -> usize {
        let v = requested.map_or(self.default_limit, |v| v as usize);
        v.min(self.max_limit).max(1)
    }

    /// Number of candidates to fetch before post-filtering for a target result
    /// count, using the unified oversample factor (saturating).
    pub fn oversample(&self, limit: usize) -> usize {
        limit.saturating_mul(self.oversample_factor).max(limit)
    }
}

/// SHACL validation policy (hq-c6s).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ShaclConfig {
    /// Validate every write against the persistently-loaded shapes (those
    /// stored via `quipu_shapes`), not just shapes carried inline on an
    /// episode.
    ///
    /// Default true in builds with the `shacl` feature (the default build):
    /// loaded shapes are an admission policy, the same posture as
    /// `owl.validate_on_write`. A store with no shapes loaded has nothing to
    /// enforce. A build without the `shacl` feature has no validator, so it
    /// defaults false rather than refusing every write it cannot verify.
    /// Deployments that must accept non-conformant writes opt out explicitly
    /// with `validate_on_write = false`.
    pub validate_on_write: bool,
}

// Not derivable in every build: the value follows the `shacl` feature, and
// only the no-shacl build makes it equal to the derived `false`.
#[allow(clippy::derivable_impls)]
impl Default for ShaclConfig {
    fn default() -> Self {
        Self {
            validate_on_write: cfg!(feature = "shacl"),
        }
    }
}

/// OWL write-time constraint policy (aegis-bmqup).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct OwlConfig {
    /// Enforce `owl:disjointWith` and `owl:FunctionalProperty` from the
    /// persistently-loaded ontologies on every write, rejecting the transaction
    /// when a proposed batch violates one.
    ///
    /// Default true: loaded functional-property and disjointness axioms are an
    /// admission policy, not inert documentation. Deployments that intentionally
    /// accept inconsistent writes may opt out explicitly.
    pub validate_on_write: bool,

    /// Re-run OWL materialization when a committed write touches vocabulary
    /// the loaded ontologies mention (quipu-923, the liveness half of the
    /// one-shot-materialization gap). Requires both the `owl` and
    /// `reactive-reasoner` features — the observer rides the same
    /// post-commit infrastructure as the reactive Datalog reasoner. Default
    /// true: Quipu's formal default keeps loaded OWL entailments live. Set
    /// false explicitly only for an asserted-only deployment.
    pub reactive_materialize: bool,
}

impl Default for OwlConfig {
    fn default() -> Self {
        Self {
            validate_on_write: true,
            reactive_materialize: true,
        }
    }
}

/// Governance enforcement policy (the loom, write-path gate).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct GovernanceConfig {
    /// Enforce `boundary:"action"` governance policies on every write. When set,
    /// `Store::transact` evaluates the applicable policies against the pending
    /// post-state and rejects the write (`Error::PolicyDenied`) if a `deny`
    /// policy's claim is unsatisfied for a touched target. Default false — opt
    /// in. See `docs/design/policy-edit-hooks.md`.
    pub enforce_on_write: bool,

    /// Validate SARC class↔placement conformance when a write DEFINES or
    /// AMENDS an `aegis:Policy` (`src/governance/placement.rs`). Rejects a
    /// hard constraint declared at the Post-Action Auditor, an action-boundary
    /// policy with no class, an escalation with no reversibility window, and
    /// the rest of Table 3.
    ///
    /// Independent of [`Self::enforce_on_write`], which governs *evaluation* of
    /// policies on every write; this governs *definition* of them, and runs
    /// only on governance writes. Default false — opt in, like
    /// [`Self::enforce_on_write`]. Note the consequence of leaving it off with
    /// `enforce_on_write` on: a constraint whose class and enforcement point
    /// disagree will be accepted and then evaluated somewhere it cannot do its
    /// job, and nothing will say so.
    pub validate_placement: bool,

    /// Verify agent transition signatures at the write gate
    /// (`src/governance/transition.rs`, quipu-8cc). When set, a write that
    /// defines or amends an `aegis:TransitionEvent` is refused unless the
    /// event carries an `aegis:signature` that verifies — over shuttle's
    /// canonical `shuttle-transition-v1` message, re-derived from the staged
    /// facts — under a public key registered for the performing agent as an
    /// `aegis:VerifierRegistration`. Unsigned, unregistered-signer, and
    /// tampered transitions are refused at write time rather than only
    /// detected later by consumer-side re-verification (`shuttle verify`).
    ///
    /// Default false — opt in, mirroring [`Self::validate_placement`]: events
    /// already in the graph are not re-validated, so flipping this on cannot
    /// retroactively break a store, only refuse the next unverifiable write.
    pub verify_transitions: bool,

    /// Enforce declared workflow steps, immutable plans/events, and atomic
    /// signed state transitions in the same graph. Default false; independent
    /// opt-in. Existing workflows need an explicit migration before enabling.
    pub enforce_workflows: bool,

    /// Enforce authority intersection over named graphs on the write path
    /// (`src/governance/authority.rs`, SARC I5). When a caller has set a
    /// principal chain, a write to a graph the chain's INTERSECTED authority
    /// does not cover is refused.
    ///
    /// Default false. Note it is inert for a caller that sets no chain: an
    /// unattributed write is the shape every existing caller has, and making
    /// attribution a hard requirement beneath a running deployment would break
    /// all of them at once. The flag makes a supplied chain BINDING, so adopting
    /// attribution is per-caller and cannot silently widen.
    pub enforce_authority: bool,

    /// Accept the hardware verdict signature schemes (`webauthn-es256`,
    /// `webauthn-eddsa`, `sshsig-sk-ed25519`; `src/verdict_schemes`) beside
    /// the v1 raw ed25519.
    ///
    /// Default false, and deliberately so: `aegis:VerifierRegistration` is
    /// still graph-writable, so a "hardware-backed" verdict cannot yet be
    /// trusted more than an ed25519 one. Until registry amendments are
    /// restricted to an enrolled human key, enabling these is an operator
    /// decision. While off, `quipu_verdict_verify` refuses a verdict naming a
    /// hardware scheme, and a write asserting a non-ed25519
    /// `aegis:signatureScheme` is refused.
    pub hardware_verdict_schemes: bool,
    /// What a refused write leaves behind for replay (GS6 for denials,
    /// `src/governance/quarantine.rs`). `[quipu.governance.quarantine]`.
    pub quarantine: QuarantineConfig,
}

/// Days of event log kept by default (aegis-jio5.5).
pub const DEFAULT_EVENTS_RETENTION_DAYS: u32 = 30;

/// Event-log retention policy (quipu-9z9).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct EventsConfig {
    /// Prune events older than this many days, provided every registered
    /// consumer has committed past them (`Store::prune_events` — a lagging
    /// consumer's backlog is retained regardless of age). Default 30; `0`
    /// keeps every event forever. Measured cost of forever at 10k episodes:
    /// the log is 30% of the database (`docs/design/wasm-support.md` §5.1).
    pub retention_days: u32,
    /// File holding the HMAC-SHA256 key that signs outbound push deliveries
    /// (`quipu::push_signing`). Unset sends unsigned requests. Set but
    /// unreadable or shorter than 32 bytes: the push worker does not start.
    pub push_signing_key_file: Option<std::path::PathBuf>,
    /// Attempts per push batch before it is recorded `undelivered` (default 8).
    pub push_max_attempts: u32,
    /// Per-attempt timeout for a push POST, in seconds (default 10).
    pub push_timeout_s: u64,
}

impl Default for EventsConfig {
    fn default() -> Self {
        Self {
            retention_days: DEFAULT_EVENTS_RETENTION_DAYS,
            push_signing_key_file: None,
            push_max_attempts: 8,
            push_timeout_s: 10,
        }
    }
}

/// Share-import policy, `[quipu.import]` (aegis-zev).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ImportPolicyConfig {
    /// Refuse every share whose verified manifest is stamped
    /// `destination: internal`. Default `false`: such a share is accepted, the
    /// receiver reads the stamp itself, and the marking is recorded on the
    /// import. A later outward `quipu share` of that data still runs the
    /// outward scrub. Set this on a store that must never hold unscrubbed
    /// internal identifiers at all.
    pub refuse_internal: bool,
}

/// Vector storage backend selection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VectorBackend {
    /// `SQLite`-backed vectors (default, brute-force cosine similarity).
    #[default]
    Sqlite,
    /// `LanceDB`-backed vectors (ANN search, FTS, predicate pushdown).
    #[serde(alias = "lance")]
    Lancedb,
}

/// Entity resolution configuration.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ResolutionConfig {
    /// Reuse shared writer-maintained labels in unattached stores; false restores scans.
    /// Composed stores always scan: read-only mounting does not certify immutability.
    pub cache_labels: bool,
    /// Whether entity resolution is enabled (default: false).
    pub enabled: bool,

    /// Similarity threshold (0.0 to 1.0) for candidate matches (default: 0.85).
    pub threshold: f64,

    /// Maximum number of candidates to return (default: 3).
    pub top_k: usize,

    /// When true, reject writes with near-duplicate candidates unless the
    /// entity is explicitly marked with `quipu:distinctFrom` (default: false).
    pub strict_mode: bool,
}

impl Default for ResolutionConfig {
    fn default() -> Self {
        Self {
            cache_labels: true,
            enabled: false,
            threshold: 0.85,
            top_k: 3,
            strict_mode: false,
        }
    }
}

/// Vector storage backend configuration.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct VectorConfig {
    /// Which backend to use for vector storage (default: sqlite).
    pub backend: VectorBackend,

    /// Path to the `LanceDB` database directory (default: `.bobbin/quipu/quipu-vectors`).
    pub lancedb_path: PathBuf,
}

impl Default for VectorConfig {
    fn default() -> Self {
        Self {
            backend: VectorBackend::Sqlite,
            lancedb_path: PathBuf::from(".bobbin/quipu/quipu-vectors"),
        }
    }
}

/// Quipu configuration.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct QuipuConfig {
    /// HTTP request label reservations from [quipu.metrics].
    #[serde(rename = "metrics")]
    pub request_metrics: crate::metrics::MetricsConfig,
    /// Registered stable identity namespaces, public by default.
    pub namespaces: Vec<crate::entity_namespaces::Namespace>,
    /// Operator-approved destination store IDs and audiences.
    pub namespace_destinations: Vec<crate::entity_namespaces::DestinationBinding>,
    /// Path to the triple store database (default: `.bobbin/quipu/quipu.db`).
    pub store_path: PathBuf,

    /// Graph-label enforcement floors (quipu #68). All unset by default.
    ///
    /// Named `label_floors` rather than `labels`, though the TOML key stays
    /// `[quipu.labels]` per the design. The wiring guard below greps the tree
    /// for `.field`, so a field sharing its name with ANY other struct's field
    /// is reported wired by that other struct — `LabeledResult.labels` (#67)
    /// did exactly that, and the guard passed with this field's only consumer
    /// deleted. A distinctive Rust name is what makes the guard able to check
    /// it at all; serde keeps the config file unchanged.
    #[serde(rename = "labels")]
    pub label_floors: LabelsConfig,

    // aegis-4h3x: `schema_path` was removed here. It was a documented config key
    // with NO reader anywhere in the tree — accepted, defaulted, and inert, the
    // same false-affordance as `base_ns` was on the ingest path. Deleting is
    // parse-safe (this struct is `#[serde(default)]`, no `deny_unknown_fields`,
    // so an old config carrying `schema_path` is simply ignored). If a schema
    // directory is wanted later, add it back WITH the code that reads it.
    /// Base namespace for the names a store mints. Required for any write that
    /// mints a name; there is no default (see `namespace::require_base_ns`).
    pub base_ns: String,

    /// Base for code-entity IRIs (`{code_base}{repo}/{path}`), which the import
    /// reconciler reads. No default: a store names its own code entities.
    pub code_base: String,

    /// Optional Turtle file mapping the vocabulary terms Quipu mints to the
    /// IRIs to write instead (see [`crate::term_vocabulary`]). Unset: every
    /// term stays under `base_ns`. Individuals keep `base_ns` either way.
    pub vocabulary_map: Option<PathBuf>,

    /// REST API server configuration.
    pub server: ServerConfig,

    /// Federation configuration for remote Quipu instances.
    pub federation: FederationConfig,

    /// Embedding configuration for auto-embedding on write.
    pub embedding: EmbeddingConfig,

    /// Vector storage backend configuration.
    pub vector: VectorConfig,

    /// Entity resolution configuration.
    pub resolution: ResolutionConfig,

    /// Search/limit guardrails.
    pub search: SearchConfig,

    /// SHACL validation policy.
    pub shacl: ShaclConfig,

    /// OWL write-time constraint policy (disjointWith, `FunctionalProperty`).
    pub owl: OwlConfig,

    /// Governance enforcement policy (write-path gate).
    pub governance: GovernanceConfig,

    /// Event-log retention (quipu-9z9). Default 30 days; `0` keeps every event.
    pub events: EventsConfig,

    /// Share-import policy (aegis-zev), `[quipu.import]`. Named
    /// `import_policy` so the wiring guard cannot mistake another `.import`
    /// identifier for its consumer; serde keeps the TOML key `import`.
    #[serde(rename = "import")]
    pub import_policy: ImportPolicyConfig,

    /// Read-only databases to mount alongside the store (quipu-at2), declared
    /// as `[[quipu.attachments]]` with `alias` and `path`. Empty by default,
    /// which is the pre-existing behaviour exactly: no attachment, no change
    /// to any query's result.
    pub attachments: Vec<AttachmentConfig>,

    /// Separate owners mounted read-only with `[[quipu.graph_stores]]`.
    pub graph_stores: Vec<GraphStoreConfig>,

    /// `[quipu.ingest_pilot]` (aegis-4qv): one enrolled per-graph owner.
    /// None (default) is byte-identical startup; see [`IngestPilotConfig`].
    pub ingest_pilot: Option<IngestPilotConfig>,

    /// `[quipu.graph_sets]` (aegis-n0wc.5): graph-set owners from a catalog.
    /// None (default) is byte-identical startup; see [`GraphSetsConfig`].
    pub graph_sets: Option<GraphSetsConfig>,

    /// Write-maintained current-state projections (aegis-tg5 F2), declared as
    /// `[[quipu.projections]]`. Empty by default: no projection table, no
    /// trigger, no change to any write.
    #[serde(rename = "projections")]
    pub current_projections: Vec<ProjectionConfig>,
}

/// One declared current-state projection (aegis-tg5 F2): a narrow table with
/// one row per entity that currently has a value for `key`, holding the
/// current value of each declared column. It is maintained by the store inside
/// the writing transaction and can be rebuilt from facts at any time, so it is
/// never a second source of truth.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ProjectionConfig {
    /// Table-safe name: lowercase letters, digits and `_`.
    pub name: String,
    /// Predicate IRI whose current value defines membership and is the row key.
    pub key: String,
    /// Further predicates projected as columns.
    #[serde(default)]
    pub columns: Vec<ProjectionColumnConfig>,
    /// Maintain a change watermark per (projection, graph), so a `rows`
    /// listing carries a `validity` token: two pages with the same token read
    /// identical projection rows even when their `tx` differs. Off by default;
    /// on, every write to a projected predicate also bumps one counter row.
    #[serde(default)]
    pub validity: bool,
}

/// A projected column. `time = true` also stores the value as UTC epoch
/// seconds (offset-safe), so time ranges are an index range rather than a scan.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ProjectionColumnConfig {
    /// Column name: lowercase letters, digits and `_`; not `g`, `e` or `key`.
    pub name: String,
    /// Predicate IRI.
    pub predicate: String,
    #[serde(default)]
    pub time: bool,
    /// A presence column: 1 when the entity currently has exactly this plain
    /// string for `predicate`, NULL otherwise. An ordinary column holds only
    /// the latest value, so it cannot answer "has this value" for a
    /// multi-valued predicate such as keywords. Exact equality only.
    #[serde(default)]
    pub equals: Option<String>,
}

impl Default for QuipuConfig {
    fn default() -> Self {
        Self {
            request_metrics: Default::default(),
            namespaces: Vec::new(),
            namespace_destinations: Vec::new(),
            store_path: PathBuf::from(".bobbin/quipu/quipu.db"),
            label_floors: LabelsConfig::default(),
            base_ns: String::new(),
            code_base: String::new(),
            vocabulary_map: None,
            server: ServerConfig::default(),
            federation: FederationConfig::default(),
            embedding: EmbeddingConfig::default(),
            vector: VectorConfig::default(),
            resolution: ResolutionConfig::default(),
            search: SearchConfig::default(),
            shacl: ShaclConfig::default(),
            owl: OwlConfig::default(),
            governance: GovernanceConfig::default(),
            events: EventsConfig::default(),
            import_policy: ImportPolicyConfig::default(),
            attachments: Vec::new(),
            graph_stores: Vec::new(),
            ingest_pilot: None,
            graph_sets: None,
            current_projections: Vec::new(),
        }
    }
}

/// Opt-in read-only follower; primary metadata is polled every 15 seconds.
#[derive(Debug, Clone, Deserialize)]
pub struct ReplicaConfig {
    /// Primary URL named by write refusals; the replica never forwards writes.
    pub primary_url: String,
    /// The source store this follower must hold. `GET /replica/ready` answers
    /// 503 until it does, and always when this is unset.
    #[serde(default)]
    pub expected_store_id: Option<String>,
}

/// Opt-in relay (docs/design/shared-applier-api.md §6): the store follows an
/// upstream's `POST /replicate/stream` through the shared applier and serves
/// its own children inside `graphs`. It accepts no other writes.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayConfig {
    /// Maximum proven age for read readiness. Omission disables readiness.
    pub max_staleness_ms: Option<u64>,
    /// The upstream's base URL (a source or another relay).
    pub upstream_url: String,
    /// Optional absolute path to a private upstream bearer file. The relay
    /// reloads it for each stream or challenge; no token is stored in config.
    /// This authenticates transport, not a graph grant or serving lease.
    #[serde(default)]
    pub upstream_credential_file: Option<String>,
    /// The upstream source's store identity, pinned.
    pub upstream_store_id: String,
    /// The upstream's stream key (ed25519 public key, hex), pinned: coverage
    /// is trusted only under this key, never under one the stream names.
    pub upstream_key: String,
    /// The relay's scope graphs.
    pub graphs: Vec<String>,
    /// Context graphs the scope needs.
    #[serde(default)]
    pub context_graphs: Vec<String>,
    /// Request the source's store-wide shape history (default: true). When
    /// false the relay copies facts only and reports no shapes revision.
    #[serde(default = "relay_request_shapes")]
    pub request_shapes: bool,
}

fn relay_request_shapes() -> bool {
    true
}

/// REST API server configuration.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// Explicit isolated read profile; None retains the single-principal mode.
    pub scoped_reads: Option<crate::read_authorization::profile::ScopedReadConfig>,
    /// Whether to start the REST server (default: false).
    pub enabled: bool,

    /// Bind address (default: `127.0.0.1:3030`).
    pub bind: String,

    /// Bearer token required on write endpoints (hq-azs). When set, a write
    /// must present `Authorization: Bearer <token>`. None (default) = open
    /// writes, restricted to loopback listeners by default.
    pub auth_token: Option<String>,

    /// Explicitly permit an HTTP listener outside loopback without a write bearer.
    pub allow_unauthenticated_non_loopback: bool,

    /// Opt-in authentication for ordinary reads; open preserves legacy behavior.
    pub read_auth: crate::http_auth::ReadAuth,
    /// Exact GET/HEAD liveness paths exempt from read authentication.
    pub read_auth_exempt_paths: Vec<String>,

    /// Explicitly require an enrolled session key for HTTP requests.
    pub session_keys: crate::http_auth::SessionKeyPolicy,

    /// Optional verifier-only registry of additive per-crew credentials.
    pub crew_credentials_file: Option<String>,

    /// Separate verifier registry for exact-graph machine writers. Every write
    /// requires an owner-local grant; no shared/ordinary-named fallback.
    pub scoped_writer_credentials_file: Option<String>,
    /// Explicit CAS policies by graph for already-authorized update writers.
    pub update_cas: std::collections::BTreeMap<String, crate::writer_scope::cas::CasScope>,
    /// Dedicated verifier-only transport for native passkey challenge/commit.
    /// No ordinary write authority and no default registry.
    pub attest_gateway_credentials_file: Option<String>,
    /// Maximum owner grant lifetime in seconds, from 1 through 604800.
    #[serde(deserialize_with = "attest_gateway_lifetime::deserialize")]
    pub attest_gateway_max_lifetime_secs: u64,

    /// Verifier-only full-store replication identities. This is a distinct
    /// registry, never a source of graph-write or scoped-read grants.
    pub replication_credentials_file: Option<String>,
    /// Graph-bound replication source. Exclusive with full-store replication.
    pub scoped_replication: Option<crate::read_authorization::profile::ScopedReplicationConfig>,

    /// Temporary previous bearer accepted during a bounded credential-rotation
    /// grace window. Requires `auth_token` and an absolute
    /// `previous_auth_token_expires_at_epoch_secs`; the server refuses invalid
    /// pairs at startup. Remove this value and restart to invalidate it explicitly.
    pub previous_auth_token: Option<String>,

    /// Absolute UTC Unix epoch second when `previous_auth_token` stops being
    /// valid. Absolute time prevents a restart from renewing the grace window.
    pub previous_auth_token_expires_at_epoch_secs: Option<u64>,

    /// Reject all write endpoints with 403 (hq-azs). Reads stay available.
    pub read_only: bool,

    /// Nonce rows deleted per minute, capped at 2,000. Zero disables pruning.
    pub attestation_nonce_prune_batch_size: usize,

    /// Opt-in follower serving: SQLite read-only opens, no writers, 503 on writes.
    pub replica: Option<ReplicaConfig>,

    /// Opt-in relay: follow an upstream stream and serve children (s24.2 S4).
    pub relay: Option<RelayConfig>,

    /// CORS origin allowlist (hq-azs). Empty (default) = allow any origin,
    /// preserving the existing browser-tab behaviour; non-empty restricts
    /// cross-origin requests to these exact origins.
    pub cors_allowed_origins: Vec<String>,

    /// Number of read-only connections serving reads concurrently
    /// this. WAL permits N concurrent readers; before the pool every
    /// read queued behind the single writer connection, so effective
    /// parallelism was 1.0 at every concurrency.
    ///
    /// **0 disables the pool** and every read serialises behind the writer
    /// lock — the pre-pool behaviour, kept reachable as the rollback that does
    /// not need a redeploy.
    ///
    /// Default 4: enough to show the curve flatten without opening a file
    /// handle per request. Readers are cheap but not free — each is an open
    /// `SQLite` connection with its own page cache.
    pub read_pool_size: usize,

    /// Total server memory budget in MiB, including all reader processes.
    /// None preserves legacy SQLite settings. This sizes caches, not query heaps;
    /// the service manager must enforce the same total as its cgroup limit.
    pub memory_budget_mib: Option<u64>,

    /// Separate read-only worker processes. Zero preserves in-process serving.
    pub read_processes: usize,

    /// First loopback port for opt-in reader workers (default3031).
    pub read_process_base_port: u16,

    /// Reserve one existing reader for bounded ground point-ASK requests.
    /// Opt-in; requires at least two usable readers. Ordinary reads retain
    /// the remaining readers and admission permits. No extra connection opens.
    pub reserve_point_reads: bool,

    /// Cooperative scheduling cap for declared heavy /query operations: the
    /// `x-quipu-operation` labels this deployment schedules as heavy. Any
    /// well-formed label may be listed; Quipu gives none a meaning in source.
    /// Empty by default: no scheduling change. This is neither authorization
    /// nor a classifier for undeclared queries.
    pub heavy_read_operations: Vec<String>,

    /// Early read shedding (aegis-69x). 0 (default) keeps today's admission:
    /// a read waits for a permit and only its request budget ends the wait
    /// (408). When positive, a read not admitted within this many ms (or its
    /// remaining budget, if shorter) is refused before it runs with
    /// 429 + Retry-After, body code `read_not_started`, and
    /// `X-Quipu-Priority: background` reads never queue.
    pub read_admission_wait_ms: u64,

    /// Permits a `background` read must leave free for normal reads. Only
    /// used when `read_admission_wait_ms > 0`. Default 1.
    pub read_background_reserve: usize,

    /// Maximum listed operations occupying ordinary readers simultaneously.
    /// When enabled, must be positive and less than actual ordinary readers.
    pub heavy_read_permits: usize,

    /// Distinct client-declared labels (`x-quipu-source`, and separately
    /// `x-quipu-operation`) the completion log records as themselves for this
    /// process's lifetime. A new label past the cap is logged as `_overflow`.
    /// Bounds log cardinality for every client alike (aegis-z29i).
    pub declared_label_limit: usize,

    /// Include an optional permit-acquisition timestamp in query observation
    /// logs. Off by default; does not change admission or enable point reads.
    pub log_query_admission: bool,

    /// Share overlapping identical local /query reads. Off until separately admitted.
    pub query_singleflight: bool,

    /// Add per-query `SQLite` statement totals (count, rows, time, costliest
    /// statement texts) to query observation logs (aegis-xacr). Off by default;
    /// when on, every connection carries a profile hook, so measure its
    /// overhead before enabling it in production.
    pub log_query_phases: bool,

    /// Resident-memory threshold, in bytes, at which the server logs one
    /// `request_inflight_snapshot` record per in-flight request (request id,
    /// client, task, endpoint, elapsed time, allocation so far), at most once
    /// every 10 s, so a memory excursion names its requests even if the
    /// process is then killed. Default 6 GiB; 0 disables the watcher.
    pub inflight_snapshot_rss_bytes: u64,
    /// Serve the decision-deck routes (`/deck/present`, `/deck/attest`,
    /// `/deck/receipt`, aegis-blh.2). Off by default. Independent of, and in
    /// addition to, the store's operator-only deck switch: both must be on.
    pub deck_http: bool,
    /// Serve the generic attested-write routes (`/attest/challenge`,
    /// `/attest/commit`, `/attest/receipt`, aegis-25k). Off by default.
    /// Independent of, and in addition to, the store's operator-only
    /// attested-write switch: both must be on.
    pub attest_http: bool,

    /// Expiring, operator-only private specimen capture; omitted by default.
    pub query_capture: Option<QueryCaptureConfig>,

    /// Ceiling on facts copied for one `/update` that cannot be sliced (an
    /// open subject with an open predicate copies the whole store). Past it
    /// the update is refused with advice instead of exhausting memory
    /// (aegis-11rwfs). 0 = unbounded. Default 250000.
    pub update_full_copy_max_facts: usize,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            scoped_reads: None,
            enabled: false,
            bind: "127.0.0.1:3030".to_string(),
            auth_token: None,
            allow_unauthenticated_non_loopback: false,
            read_auth: crate::http_auth::ReadAuth::Open,
            read_auth_exempt_paths: vec!["/health".into(), "/version".into()],
            session_keys: crate::http_auth::SessionKeyPolicy::default(),
            crew_credentials_file: None,
            scoped_writer_credentials_file: None,
            update_cas: Default::default(),
            attest_gateway_credentials_file: None,
            attest_gateway_max_lifetime_secs: 900,
            replication_credentials_file: None,
            scoped_replication: None,
            previous_auth_token: None,
            previous_auth_token_expires_at_epoch_secs: None,
            read_only: false,
            attestation_nonce_prune_batch_size: 2_000,
            replica: None,
            relay: None,
            cors_allowed_origins: Vec::new(),
            read_pool_size: 4,
            memory_budget_mib: None,
            read_processes: 0,
            read_process_base_port: 3031,
            reserve_point_reads: false,
            heavy_read_operations: Vec::new(),
            heavy_read_permits: 1,
            read_admission_wait_ms: 0,
            read_background_reserve: 1,
            declared_label_limit: 256,
            log_query_admission: false,
            query_singleflight: false,
            log_query_phases: false,
            inflight_snapshot_rss_bytes: 6 << 30,
            deck_http: false,
            attest_http: false,
            query_capture: None,
            update_full_copy_max_facts: 250_000,
        }
    }
}

#[path = "config/heavy_reads.rs"]
mod heavy_reads;

#[cfg(test)]
#[path = "config/heavy_reads_tests.rs"]
mod heavy_reads_tests;

#[path = "config/embedding.rs"]
mod embedding;
pub use embedding::{
    DEFAULT_SUPERSEDED_PRUNE_MAX_PER_PASS, DEFAULT_SUPERSEDED_RETENTION_DAYS, EmbeddingConfig,
};

// `QuipuConfig::load` / `load_from` (the host-file half) live in
// `config_load` — split for the file-size ratchet, native-only by nature.
impl QuipuConfig {
    /// Apply CLI overrides: if a flag was provided, it takes precedence over config.
    pub fn with_db_override(mut self, db: Option<&str>) -> Self {
        if let Some(db) = db {
            self.store_path = PathBuf::from(db);
        }
        self
    }

    /// Apply bind address override from CLI flag.
    pub fn with_bind_override(mut self, bind: Option<&str>) -> Self {
        if let Some(bind) = bind {
            self.server.bind = bind.to_string();
        }
        self
    }

    /// Warnings for config knobs that are SET to a non-default value but that the
    /// `quipu` CLI and `quipu-server` binaries do not act on.
    ///
    /// These are documented, settable capabilities that this repo wires to
    /// nothing: `vector.backend = "lancedb"` (the binaries never install a
    /// non-SQLite backend — that is an embedder-only path via
    /// `Store::set_local_vector_backend`) and `federation.remotes` (there is no
    /// remote `GraphProvider`, so remotes are ignored). Returned as strings so the
    /// binaries can print them and a test can assert exactly which knobs are
    /// unwired — the point is that a set-but-inert knob is LOUD, not silent. When
    /// one of these is actually wired, remove its branch here AND its entry in
    /// `config_knobs_are_wired_or_listed_unwired`.
    pub fn unwired_warnings(&self) -> Vec<String> {
        // Empty, and deliberately kept rather than deleted. `vector.backend`
        // was the last entry and quipu-lv7 wired it — the binaries now install
        // the configured backend at open, and refuse when they were built
        // without it. The mechanism stays because the NEXT settable-but-inert
        // knob should have somewhere to be loud, and because deleting it would
        // take the guard test's subject with it.
        let mut warnings = Vec::new();
        // aegis-4qv: the pilot consumer exists only in witness-enabled Unix builds.
        if cfg!(not(all(unix, feature = "ownership-witness-s3")))
            && self.ingest_pilot.as_ref().is_some_and(|p| p.enabled)
        {
            warnings.push(
                "ingest_pilot.enabled is set but this build lacks ownership-witness-s3; \
                 the pilot is NOT started"
                    .to_owned(),
            );
        }
        warnings
    }
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
