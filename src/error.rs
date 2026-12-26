use thiserror::Error;

pub mod capture_contention;

/// How to narrow a text scan. One wording for the query that timed out and the
/// one refused before it ran.
pub(crate) const NARROW_TEXT_SCAN: &str = "narrow the query \
     (exact-IRI or rdfs:label lookups, not FILTER(CONTAINS(...)) over unbound patterns). \
     For exploratory text discovery use quipu_search instead; search is not an authoritative \
     exact-ID, owner-plate, named-graph or absence check.";

/// All errors produced by Quipu.
#[derive(Debug, Error)]
pub enum Error {
    /// Retained legacy state changed after the forward fence was sealed.
    #[error("graph-set fence breach for {graph}: retained state differs from the sealed digest")]
    GraphSetFenceBreach { graph: String },
    /// A central search or read would answer from the frozen copy of a graph
    /// that moved to its own file.
    #[error(
        "{reason}: graph {graph} is stored in a routed owner file; \
         read it with a /query that names it in GRAPH or FROM"
    )]
    GraphMoved {
        /// The moved graph's exact IRI.
        graph: String,
        /// Why the request cannot be answered without it, in one line.
        reason: &'static str,
    },
    /// A complete-set declaration or retained-state seal failed admission.
    #[cfg(all(unix, feature = "ownership-witness-s3", not(target_arch = "wasm32")))]
    #[error("graph-set admission {reason:?}")]
    GraphSetAdmission {
        reason: crate::store::set_lifecycle::AdmissionRefusal,
    },
    /// Set retirement failed before any witness transition.
    #[error("graph-set retirement {reason}: {detail}")]
    GraphSetRetirement {
        reason: GraphSetRetireReason,
        detail: String,
    },
    /// A graph's migration invalidated the requested change interval.
    #[error("member_migration_boundary: graph {} requires restart at {}", boundary.graph, boundary.restart_tx)]
    MemberMigrationBoundary {
        boundary: crate::store::member_boundary::MemberMigrationBoundary,
        all_graphs: bool,
    },
    /// A native mini lifecycle refusal, retaining its typed reason for adapters.
    #[cfg(unix)]
    #[error("{message}")]
    MiniQuipuRefused {
        /// The native reason, without diagnostic string parsing.
        reason: crate::mini_quipu_refusal::Refusal,
        /// Existing diagnostic, retained for human readers.
        message: String,
    },
    /// A mini materialization failed after its term space was reserved and
    /// its rollback is unproved; `cause` is the error that started it.
    #[cfg(unix)]
    #[error("{message}")]
    MiniQuipuRollbackUnknown {
        /// Materialization step that failed.
        stage: &'static str,
        /// The wrapped underlying error.
        cause: Box<Error>,
        /// Diagnostic including the cause and the rollback evidence.
        message: String,
    },
    #[error("conditional write revision conflict")]
    ConditionalWriteConflict,
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("unknown term id: {0}")]
    UnknownTerm(i64),

    #[error(
        "contradiction: entity {entity} attribute {attribute} has overlapping valid-time intervals"
    )]
    Contradiction { entity: i64, attribute: i64 },

    #[error("{0}")]
    InvalidValue(String),

    #[error("SHACL validation failed: {violations} violation(s)")]
    ValidationFailed {
        violations: usize,
        messages: Vec<String>,
    },

    #[error("policy denied: {0}")]
    PolicyDenied(String),

    /// A required verification subject is unavailable; no clean verdict exists.
    #[error("cannot verify: {0}")]
    CannotVerify(String),

    #[error(
        "query timeout: exceeded {limit_ms}ms (ran {elapsed_ms}ms) — {advice} \
         Otherwise narrow the authoritative query or explicitly raise [quipu.search] query_timeout_ms",
        advice = NARROW_TEXT_SCAN
    )]
    QueryTimeout { elapsed_ms: u128, limit_ms: u128 },

    /// The whole request exhausted its admission budget during execution.
    #[error(
        "request deadline exceeded: budget {limit_ms}ms (elapsed {elapsed_ms}ms), including queue and execution time"
    )]
    RequestTimeout { elapsed_ms: u128, limit_ms: u128 },

    /// The server rejected a write before invoking its tool or settling a nonce.
    #[error(
        "write not started: waited {waited_ms}ms for the writer (busy); retry later; the write did not run"
    )]
    WriteAdmissionTimeout { waited_ms: u128 },

    /// A read refused BEFORE it ran because the server is busy (aegis-69x).
    #[error(
        "read not started: {reason} after {waited_ms}ms ({class} priority); retry after {retry_after_s}s; the read did not run"
    )]
    ReadAdmissionShed {
        waited_ms: u128,
        class: &'static str,
        reason: &'static str,
        retry_after_s: u64,
    },

    #[error(
        "query complexity limit: an intermediate join result exceeded {limit} rows — \
         this query's joins explode (unbound patterns multiplying against each other). \
         Add more selective triple patterns or raise [quipu.search] max_join_rows"
    )]
    QueryComplexity { limit: usize },

    /// An all-graph scan filtered only by a computation on its subject was
    /// refused before evaluation; no fact was matched or returned.
    #[error(
        "query refused before execution: GRAPH ?g {{ ?s ?p ?o }} with a FILTER computed from ?s \
         names no graph, subject, predicate or object, so it must examine every named-graph fact, \
         and there are more than {limit} ([quipu.search] max_join_rows). LIMIT caps matches, not \
         facts examined. This is not an empty answer. Use the exact subject IRI, a constant \
         predicate or type, or name the graph with GRAPH <iri> or FROM NAMED <iri>; to discover \
         an entity by text use quipu_search"
    )]
    UnanchoredScan { limit: usize },

    /// A `GROUP BY` over `GRAPH ?g` stopped before its deadline because the
    /// graphs still to read could not fit in the time left. No rows are
    /// returned: a partial aggregate would look like a complete one.
    #[error(
        "query over budget: GROUP BY read {graphs_read} of {graphs} graphs in {elapsed_ms}ms and \
         cannot finish within {limit_ms}ms, so it stopped early with no partial result — \
         restrict the graphs (FROM NAMED or GRAPH <iri>), bind the predicate and object, \
         or raise [quipu.search] query_timeout_ms"
    )]
    GroupByOverBudget {
        graphs_read: usize,
        graphs: usize,
        elapsed_ms: u128,
        limit_ms: u128,
    },

    #[error("store error: {0}")]
    Store(String),

    #[error("serialization error: {0}")]
    Serialization(String),
}

/// Machine-readable retirement refusals; member failures retain the exact IRI.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GraphSetRetireReason {
    #[error("missing set evidence")]
    MissingEvidence,
    #[error("invalid preparation journal")]
    Journal,
    #[error("catalog or membership drift")]
    Catalog,
    #[error("unproven member {graph}")]
    UnprovenMember { graph: String },
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<quipu_signing::error::Error> for Error {
    fn from(error: quipu_signing::error::Error) -> Self {
        match error {
            quipu_signing::error::Error::Store(message) => Self::Store(message),
        }
    }
}
