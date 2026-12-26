//! Core HTTP surface: static UI, health/version/metrics, the /stats cache,
//! and the primary query endpoint.
//!
//! Also owns two things every other handler module depends on: [`blocking`],
//! which keeps store work off the async reactor, and [`AppError`], the
//! error-to-response mapping.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::{extract::State, http::StatusCode, response::IntoResponse};
use serde_json::{Value as JsonValue, json};

use super::SharedStore;

#[path = "check_config.rs"]
mod check_config;

// The process allocator, reported by /version below as `jemalloc` (aegis-67p0lj).
#[cfg(all(feature = "jemalloc", not(target_env = "msvc")))]
#[path = "allocator.rs"]
mod allocator;

pub(crate) fn load_config(args: &[String]) -> quipu::QuipuConfig {
    let flag = |name| {
        args.windows(2)
            .find(|window| window[0] == name)
            .map(|window| window[1].as_str())
    };
    let mut config = quipu::QuipuConfig::load_strict(std::path::Path::new("."))
        .unwrap_or_else(|error| {
            eprintln!("error: {error}");
            std::process::exit(1);
        })
        .with_db_override(flag("--db"))
        .with_bind_override(flag("--bind"));
    if args.iter().any(|arg| arg == "--read-only") {
        let primary_url = flag("--primary-url")
            .map(str::to_owned)
            .or_else(|| {
                config
                    .server
                    .replica
                    .as_ref()
                    .map(|r| r.primary_url.clone())
            })
            .unwrap_or_default();
        // The flag selects replica serving; the configured identity stays.
        let expected_store_id = config
            .server
            .replica
            .as_ref()
            .and_then(|r| r.expected_store_id.clone());
        config.server.replica = Some(quipu::config::ReplicaConfig {
            primary_url,
            expected_store_id,
        });
    }
    quipu::metrics::metrics().configure_clients(&config.request_metrics);
    super::update::update_full::set_max_facts(config.server.update_full_copy_max_facts);
    quipu::proposal_migration::set_max_facts(config.server.update_full_copy_max_facts);
    config
}

/// quipu #47: report the configured federation remotes at startup, and prove
/// they are REACHED rather than merely parsed. The declared label rides each
/// line (quipu-fd1): "undeclared" for a remote the operator has not labelled,
/// so a floor-configured deployment can see at startup which remotes a
/// federated query will be refused over.
/// Announce what the `[[quipu.attachments]]` declarations became (quipu-at2).
/// A composed layer nobody can see is how "it returned no rows" becomes a
/// mystery; a missing file already refused the open before this runs.
pub(crate) fn report_attachments(store: &quipu::Store) {
    for line in quipu::config::describe_attachments(store) {
        eprintln!("attached: {line}");
    }
}

/// Whether the server refuses writes (configured, or a replica), announced at
/// startup so an operator sees why a write gets 403.
pub(crate) fn read_only(config: &quipu::QuipuConfig, is_replica: bool) -> bool {
    let read_only = config.server.read_only || is_replica;
    if read_only {
        eprintln!("server is READ-ONLY — write endpoints will return 403");
    }
    read_only
}

/// Mint IRIs under the CONFIGURED base namespace, not the hardcoded aegis
/// default (aegis-4h3x): without this, `[quipu] base_ns = "..."` was inert
/// and every REST/MCP ingest silently minted aegis IRIs. Data identity, so it
/// must be set before the first write; it is announced when non-default so a
/// non-aegis deployment can see the namespace it is actually writing. And
/// apply the entity-resolution policy so episode ingest actually dedups
/// (hq-uye): without it, `[quipu.resolution] enabled = true` is inert.
pub(crate) fn apply_identity_policies(store: &mut quipu::Store, config: &quipu::QuipuConfig) {
    store.set_base_ns(config.base_ns.clone());
    store.set_code_base(config.code_base.clone());
    // The config loader already bounds the cap, so a refusal here is a startup bug.
    store
        .set_attest_gateway_max_lifetime_secs(config.server.attest_gateway_max_lifetime_secs)
        .expect("invalid gateway lifetime cap");
    if let Some(path) = &config.vocabulary_map {
        // A configured map that cannot be read must stop startup: writing the
        // unmapped IRIs instead would be a silent change of vocabulary.
        let map = quipu::term_vocabulary::VocabularyMap::load(path).unwrap_or_else(|e| {
            eprintln!("error loading vocabulary map: {e}");
            std::process::exit(1);
        });
        eprintln!(
            "vocabulary map {} loaded: {} term(s) written under their mapped IRIs",
            path.display(),
            map.len()
        );
        store.set_vocabulary(map);
    }
    match quipu::namespace::require_base_ns(&config.base_ns) {
        Ok(()) => eprintln!("minting IRIs under configured base_ns: {}", config.base_ns),
        Err(e) => eprintln!("warning: writes that mint names will be refused: {e}"),
    }
    store.resolution_config_mut().clone_from(&config.resolution);
    if config.resolution.enabled {
        eprintln!(
            "entity resolution enabled (threshold={}, top_k={}, strict={})",
            config.resolution.threshold, config.resolution.top_k, config.resolution.strict_mode
        );
    }
}

/// Install the configured vector backend, or exit naming the refusal
/// (quipu-lv7).
///
/// Exits rather than continuing: a deployment that has run
/// `quipu migrate-vectors` and asked for `lancedb` would otherwise serve every
/// search out of the `SQLite` table it migrated away from, which looks like a
/// working server returning wrong answers.
pub(crate) fn apply_vector_backend(store: &mut quipu::Store, config: &quipu::QuipuConfig) {
    match quipu::config::install_vector_backend(store, config) {
        Ok(Some(path)) => eprintln!("vector backend: lancedb at {path}"),
        Ok(None) => {}
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}

/// Apply the governance enforcement policy at the same startup boundary as
/// the other write policies. Action-boundary policies gate every write; see
/// docs/design/policy-edit-hooks.md.
pub(crate) fn apply_governance(store: &mut quipu::Store, config: &quipu::QuipuConfig) {
    store.governance_config_mut().clone_from(&config.governance);
    if config.governance.enforce_on_write {
        eprintln!(
            "Governance write-enforcement enabled (action-boundary policies gate every write)"
        );
    }
}

#[path = "search_config.rs"]
mod search_config;
pub(crate) use search_config::{apply_search, apply_server_search};

pub(crate) fn report_federation(store: &quipu::Store, federation: &quipu::FederationConfig) {
    match quipu::provider::federated_from_config(store, "local", federation) {
        Ok(fed) => {
            for status in fed.health_all() {
                let label = status
                    .label
                    .as_ref()
                    .map_or_else(|| "undeclared".to_string(), ToString::to_string);
                match (status.healthy, status.message.as_deref()) {
                    (true, _) => {
                        eprintln!("federation: '{}' reachable (label: {label})", status.name);
                    }
                    (false, Some(why)) => eprintln!(
                        "federation: '{}' NOT reachable (label: {label}) — {why}",
                        status.name
                    ),
                    (false, None) => {
                        eprintln!(
                            "federation: '{}' NOT reachable (label: {label})",
                            status.name
                        );
                    }
                }
            }
        }
        // A malformed label declaration (quipu-fd1): every federated query
        // will refuse with this same error, so say it once at startup too.
        Err(e) => eprintln!("federation: INVALID remote declaration — {e}"),
    }
}

pub(crate) async fn health(State(store): State<SharedStore>) -> impl IntoResponse {
    if store.ownership_read_only {
        return axum::Json(
            json!({"status":"ok", "read_only":true, "reason":"store_ownership_unverified"}),
        );
    }
    axum::Json(json!({"status": "ok"}))
}

/// Prometheus scrape endpoint (usage measurement). Counters come from the
/// request middleware and the policy handler; graph counts come from the
/// periodic snapshot. A scrape never acquires a store connection or scans facts.
pub(crate) async fn metrics_handler(
    State(store): State<SharedStore>,
) -> Result<impl IntoResponse, AppError> {
    let mut body = store.graph_metrics.render();
    if let Some(flights) = &store.query_flights {
        flights.render(&mut body);
    }
    if let Some(replica) = &store.replica {
        body.push_str(&replica.metrics());
    }
    super::request_middleware::render_request_starts(&mut body);
    super::admission::shed::render_metrics(&mut body);
    super::update::render_update_paths(&mut body);
    super::handle::writer_timing::render(&mut body);
    super::handle::resolution_cache::render(&mut body);
    super::publication::replicate_challenge_timing::render(&mut body);
    Ok((
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        body,
    ))
}

/// What build is actually running (aegis-odnr).
///
/// `/health` answers liveness without a build identity, so
/// "is the fix deployed?" could not be answered from outside — a P0 was filed
/// against the wrong root cause because source was read and the DEPLOYED server
/// was measured. The git SHA is the field that matters: a semantic version does
/// not move when a fix lands (shantytown's stayed 0.0.1 through every install
/// and never signalled drift once).
///
/// `dirty` is reported because a build from an uncommitted tree is NOT the SHA
/// it claims, and a deploy check that cannot see that is back where it started.
/// `features` is included so "compiled with shacl" stops being an inference
/// from the presence of a route.
pub(crate) async fn version() -> impl IntoResponse {
    axum::Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "git_sha": env!("QUIPU_GIT_SHA"),
        "git_dirty": env!("QUIPU_GIT_DIRTY") == "true",
        "read_contracts": [
            quipu::rdf_terms_v2::CONTRACT,
            "quipu-acquisition/v1",
            "quipu-acquisition/composed-v1",
            quipu::acquisition::eligibility::CONTRACT,
            quipu::acquisition::history::CONTRACT,
            quipu::acquisition::history::OBSERVATION_CONTRACT,
        ],
        "write_contracts": [
            crate::knot_completion::CONTRACT,
            crate::knot_durable::CONTRACT,
            quipu::episode::EXPLICIT_ADDRESS_CONTRACT,
            quipu::episode::STRICT_NEW_CONTRACT,
        ],
        "features": compiled_features(),
        "routed_update_completion": crate::update::write_id::capability(),
    }))
}

#[cfg(test)]
mod status_tests {
    #[cfg(unix)]
    #[tokio::test]
    async fn health_reports_an_unbound_snapshot_without_waiting_for_the_writer() {
        let dir = tempfile::tempdir().unwrap();
        let owner = dir.path().join("owner.db");
        let copy = dir.path().join("copy.db");
        drop(quipu::Store::open(owner.to_str().unwrap()).unwrap());
        quipu::Store::adopt(owner.to_str().unwrap()).unwrap();
        std::fs::copy(&owner, &copy).unwrap();
        for (path, unbound) in [(owner, false), (copy, true)] {
            let store = quipu::Store::open(path.to_str().unwrap()).unwrap();
            let state = crate::StoreHandle::writer_only(store).into_shared();
            let response = health(State(state)).await.into_response();
            assert_eq!(response.status(), 200);
            let body = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap();
            let value: JsonValue = serde_json::from_slice(&body).unwrap();
            assert_eq!(value["status"], "ok");
            assert_eq!(value["read_only"] == true, unbound);
            assert_eq!(value["reason"] == "store_ownership_unverified", unbound);
        }
    }

    use super::*;

    #[tokio::test]
    async fn version_advertises_explicit_episode_addressing() {
        let response = version().await.into_response();
        let body = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        let value: JsonValue = serde_json::from_slice(&body).unwrap();
        let contracts = value["write_contracts"].as_array().unwrap();
        assert!(contracts.contains(&json!("quipu.episode-addresses/v1")));
        assert!(contracts.contains(&json!("quipu.episode-strict-new/v1")));
        assert!(contracts.contains(&json!("quipu.knot-completion/v1")));
    }
}

/// Every declared feature and whether this binary has it (aegis-t1u2h).
///
/// Reads the `QUIPU_FEATURES` stamp that `build.rs` derives from `Cargo.toml`,
/// so a feature added to the manifest shows up here without anyone remembering
/// to edit this function. This replaced two hardcoded `cfg!` lines that reported
/// shacl and onnx and stayed silent about owl and reactive-reasoner — silent in
/// BOTH directions, so a binary with the OWL engine compiled out was
/// indistinguishable from one where it worked.
fn compiled_features() -> serde_json::Value {
    let mut map = serde_json::Map::new();
    // Strip the `quipu-features/<v>;` marker the stamp carries so the deploy gate
    // can find it unambiguously in `strings` output (see build.rs).
    let stamp = env!("QUIPU_FEATURES");
    let stamp = stamp.split_once(';').map_or(stamp, |(_, rest)| rest);
    for pair in stamp.split(',').filter(|s| !s.is_empty()) {
        if let Some((name, on)) = pair.split_once('=') {
            map.insert(name.to_string(), json!(on == "1"));
        }
    }
    serde_json::Value::Object(map)
}

/// Run store work on the blocking pool instead of an async worker (deploy: the
/// public-503 starvation).
///
/// Every store call here is synchronous, CPU-bound SQLite/SPARQL work behind a
/// `std::sync::Mutex`, and some of it runs for tens of seconds. Awaiting it
/// directly on a runtime worker parks that worker for the whole request. The
/// deployed unit sets `CPUQuota=100%`, so `available_parallelism()` reports 1-2
/// and tokio starts just **two** workers — a couple of slow requests park the
/// entire reactor, `/health` stops answering, and Traefik's health check (30s
/// interval, 5s timeout) ejects the backend. The public endpoint then 503s
/// "no available server" for everyone until the slow request finishes.
///
/// `spawn_blocking` moves the work to the blocking pool (512 threads by
/// default, independent of worker count), so the reactor stays free to answer
/// `/health` no matter how long a query runs. The store mutex still serializes
/// store access — that is a separate, intended property — but it no longer
/// serializes the HTTP server itself.
#[path = "blocking.rs"]
mod blocking_work;
pub(crate) use blocking_work::{blocking, blocking_pretracked, spawn_tracked};

/// Generation-keyed cache of the /stats aggregate (facts/entities/predicates).
///
/// /stats counts every current triple (the population of `SELECT ?s ?p ?o`)
/// in one streamed scan, [`quipu::Store::current_triple_counts`] — a cost paid
/// per recompute that matters when a monitor polls it. The aggregate is cached and
/// keyed on `Store::latest_tx_id()`, the same pattern as `SpotlightCache`: under
/// polling only the first call after a write pays the scan; the rest pay one
/// indexed MAX. Any write moves the generation and invalidates naturally.
///
/// The whole handler runs on a pooled READ connection, never the writer
/// (aegis-fclp). Every sd connection reads /stats for its signing audience, and on
/// a busy store the generation moves every few seconds, so most calls rescan:
/// ~5 s over ~3M facts. Held on the writer, that scan blocked every write behind
/// it (one production store, 2026-11-02: up to 4,300 s of /stats per hour, write waits p95 6.6 s,
/// clients timing out at 3 s and 30 s). With `read_pool_size = 0`, `read()` is the
/// writer, exactly as before.
///
/// One recompute runs at a time. A caller that finds the cache stale while
/// another caller is already scanning returns the previous aggregate rather than
/// starting a second scan, so a burst of connections cannot take every reader.
/// `store_id` is always read fresh.
///
/// Recompute is also RATE-LIMITED (aegis-67p0lj). The aggregate used to
/// materialise every current row: on a store of ~3.0M triples, a transient
/// ~3 GB allocation per scan. It now streams, holding one subject/predicate
/// group at a time, but each scan still reads every current row. Any write
/// invalidates the generation, and every sd call
/// reads /stats for `store_id`, so on a busy store a scan was essentially always
/// running: a +3 GB sawtooth that walked the allocator up to the recycle
/// ceiling (one production store, 2026-11-04: recycles 3 to 14 min apart).
/// Within [`STATS_MIN_RECOMPUTE`] of the last recompute, a stale cache is
/// answered as-is, labelled by `counts_as_of_tx` and `counts_stale`, exactly
/// like the existing concurrent-scan path. `computed_at: None` (an entry no
/// recompute produced) is never rate-limited.
pub(crate) struct StatsCache {
    pub(crate) generation: i64,
    pub(crate) value: Arc<JsonValue>,
    pub(crate) computed_at: Option<std::time::Instant>,
}

/// Minimum spacing between /stats aggregate recomputes (see [`StatsCache`]).
pub(crate) const STATS_MIN_RECOMPUTE: std::time::Duration = std::time::Duration::from_secs(300);

pub(crate) static STATS_CACHE: Mutex<Option<StatsCache>> = Mutex::new(None);

/// Set while one caller recomputes the /stats aggregate (see [`StatsCache`]).
pub(crate) static STATS_RECOMPUTING: AtomicBool = AtomicBool::new(false);

/// Serializes the tests that set the process-wide /stats statics.
#[cfg(test)]
pub(crate) static STATS_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Holds the single recompute slot; releasing it on drop also covers an error.
struct StatsRecompute;

impl StatsRecompute {
    fn begin() -> Option<Self> {
        STATS_RECOMPUTING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            .then_some(Self)
    }
}

impl Drop for StatsRecompute {
    fn drop(&mut self) {
        STATS_RECOMPUTING.store(false, Ordering::Release);
    }
}

/// The counts of `SELECT ?s ?p ?o WHERE { ?s ?p ?o }`, streamed rather than
/// materialised (aegis-67p0lj): see [`quipu::Store::current_triple_counts`].
fn stats_aggregate(store: &quipu::Store) -> quipu::Result<JsonValue> {
    let (facts, entities, predicates) = store.current_triple_counts()?;
    Ok(json!({
        "facts": facts,
        "root_live_triples": facts,
        "counts_scope": {
            "graph": "ROOT",
            "population": "live_assertions",
            "unit": "distinct_subject_predicate_term_key",
            "facts_alias_for": "root_live_triples"
        },
        "entities": entities,
        "predicates": predicates
    }))
}

pub(crate) async fn stats(
    State(store): State<SharedStore>,
) -> Result<axum::Json<JsonValue>, AppError> {
    // Share ordinary query admission before choosing a pooled reader. Otherwise
    // an all-busy checkout pins this request to one connection even after a
    // different reader becomes free (aegis-wlt).
    super::admission::read_blocking(move || {
        let reader = store.read();
        // Which store answered (aegis-72cpbx). It is the audience a
        // quipu-write-v2 client signs for, and a caller that resolved a
        // server by default port can tell its own store from a stranger.
        // Lineage, not identity: a file-level copy of a store shares it.
        let store_id = reader.store_id()?;
        let generation = reader.latest_tx_id()?;
        let cached = STATS_CACHE
            .lock()
            .unwrap()
            .as_ref()
            .map(|c| (c.generation, c.value.clone(), c.computed_at));
        let recent = |at: Option<std::time::Instant>| {
            at.is_some_and(|at| at.elapsed() < STATS_MIN_RECOMPUTE)
        };
        let (counts_tx, value) = match cached {
            Some((cached_generation, value, _)) if cached_generation == generation => {
                (cached_generation, value)
            }
            // Rate limit: a recent aggregate answers even though writes moved
            // the generation; it is labelled stale below, never relabelled.
            Some((cached_generation, value, at)) if recent(at) => (cached_generation, value),
            stale => match (stale.map(|(g, v, _)| (g, v)), StatsRecompute::begin()) {
                // Another caller is already scanning: answer with the last
                // aggregate, labelled with the transaction it counted.
                (Some((previous_tx, previous)), None) => (previous_tx, previous),
                (_, slot) => {
                    let fresh = Arc::new(stats_aggregate(&reader)?);
                    *STATS_CACHE.lock().unwrap() = Some(StatsCache {
                        generation,
                        value: fresh.clone(),
                        computed_at: Some(std::time::Instant::now()),
                    });
                    drop(slot);
                    (generation, fresh)
                }
            },
        };
        drop(reader);
        let mut value = (*value).clone();
        value["store_id"] = json!(store_id);
        value["write_refusals"] = quipu::metrics::metrics().write_refusal_stats();
        // Older aggregates can be returned during concurrent recomputation or
        // the minimum recompute interval; their original generation survives.
        value["counts_as_of_tx"] = json!(counts_tx);
        value["counts_stale"] = json!(counts_tx != generation);
        Ok(axum::Json(value))
    })
    .await
}

// ⚠ ro_handler! / rw_handler! ARE A NAMING CONVENTION, NOT A TYPE GUARANTEE
// (aegis-e163). ro_handler! hands the tool a `&Store` and rw_handler! a
// `&mut Store`, but `&Store` is NOT a read-only capability here: `Store` writes
// through `&self` methods (interior mutability over the SQLite handle), so a tool
// with a `&Store` parameter can and does commit transactions. An earlier comment
// on `/resolve` claimed "ro_handler! hands a &Store, so the route cannot write
// even by mistake; that is a type, not a convention" — that was false, and five
// ro_handler! routes wrote (shapes, propose, accept/reject proposal,
// overlay_create), all now rw_handler!.
//
// So the tier you pick here is a CLAIM you are responsible for, not something the
// compiler checks. The invariant that IS enforced: `macro_tier_matches_write_
// classification` (http_auth.rs) fails the build if an rw_handler! route is
// absent from WRITE_ENDPOINTS or an ro_handler! route is present in it — i.e. the
// macro tier and the read-only/auth classification cannot silently disagree
// (that disagreement, one layer down, is the aegis-2f4n bypass). It cannot prove
// an ro_handler! tool does not write — only a real read-only handle could, and
// that is a larger refactor (a `ReadStore` newtype) noted on the bead. Until
// then: if a tool calls a mutating store method, register it rw_handler! AND add
// its route to WRITE_ENDPOINTS.

#[derive(Debug)]
pub(crate) struct AppError(
    quipu::Error,
    /// What the failed request was (aegis-raq1ok.1), so its response still
    /// tells the request log the query shape. Set by the handler that knows it.
    Option<quipu::request_usage::RequestUsage>,
);

impl AppError {
    /// Is this the admission/query deadline having interrupted the request?
    ///
    /// Exposed so the query handler can COUNT interruptions
    /// (`quipu_query_deadline_interrupts_total`, aegis-raq1ok) without matching
    /// on error text. The budget shipped with no observable at all, and HTTP
    /// status cannot substitute: an interrupted request whose client already
    /// disconnected records no status, so an all-200 scrape looks identical
    /// whether the deadline fired constantly or never.
    pub(crate) fn is_query_timeout(&self) -> bool {
        matches!(
            self.0,
            quipu::Error::QueryTimeout { .. } | quipu::Error::RequestTimeout { .. }
        )
    }
}

impl From<quipu::Error> for AppError {
    fn from(e: quipu::Error) -> Self {
        AppError(e, None)
    }
}

impl AppError {
    /// The same error, recording what the failed request was for the log.
    #[must_use]
    pub(crate) fn with_usage(mut self, usage: quipu::request_usage::RequestUsage) -> Self {
        self.1 = Some(usage);
        self
    }

    /// The underlying error's message, for a response that must report a
    /// failure AFTER an earlier step committed (aegis-fej9 deferred load), or
    /// for a startup refusal printed before exit (aegis-4qv ingest pilot).
    #[cfg(any(feature = "owl", feature = "ownership-witness-s3"))]
    pub(crate) fn message(&self) -> String {
        self.0.to_string()
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> axum::response::Response {
        let usage = self.1;
        let reason = super::knot_refusal::Reason::from_error(&self.0);
        let mut response = self.plain_response();
        response.extensions_mut().insert(reason);
        if let Some(usage) = usage {
            response.extensions_mut().insert(usage);
        }
        response
    }
}

impl AppError {
    pub(crate) fn member_boundary_refusal(&self) -> Option<JsonValue> {
        match &self.0 {
            quipu::Error::MemberMigrationBoundary {
                boundary,
                all_graphs,
            } => Some(boundary.refusal(*all_graphs)),
            _ => None,
        }
    }

    fn plain_response(self) -> axum::response::Response {
        if let Some(body) = self.member_boundary_refusal() {
            return (StatusCode::CONFLICT, axum::Json(body)).into_response();
        }
        // A governance denial is an authorization outcome, not a malformed
        // request — surface it as 403 so callers can distinguish it.
        let status = match &self.0 {
            quipu::Error::ConditionalWriteConflict => StatusCode::CONFLICT,
            quipu::Error::PolicyDenied(_) => StatusCode::FORBIDDEN,
            // A query that ran out of budget is neither malformed nor a server
            // fault — 408 lets a caller distinguish "narrow your query" from
            // both.
            quipu::Error::QueryTimeout { .. } | quipu::Error::RequestTimeout { .. } => {
                StatusCode::REQUEST_TIMEOUT
            }
            quipu::Error::WriteAdmissionTimeout { .. } => StatusCode::SERVICE_UNAVAILABLE,
            quipu::Error::ReadAdmissionShed { .. } => StatusCode::TOO_MANY_REQUESTS,
            // A join explosion is a property of the QUERY (its error names the
            // limit and how to fix the query) — 422: well-formed, unprocessable
            // as written. Distinct from 408 so dashboards can tell "slow" from
            // "explodes".
            quipu::Error::QueryComplexity { .. } | quipu::Error::UnanchoredScan { .. } => {
                StatusCode::UNPROCESSABLE_ENTITY
            }
            _ => StatusCode::BAD_REQUEST,
        };
        if let quipu::Error::WriteAdmissionTimeout { waited_ms } = &self.0 {
            return (
                status,
                [(axum::http::header::RETRY_AFTER, "1")],
                axum::Json(json!({
                    "error": self.0.to_string(), "code": "write_not_started",
                    "write_started": false, "waited_ms": waited_ms,
                })),
            )
                .into_response();
        }
        if let quipu::Error::ReadAdmissionShed {
            waited_ms,
            class,
            reason,
            retry_after_s,
        } = &self.0
        {
            return (
                status,
                [(axum::http::header::RETRY_AFTER, retry_after_s.to_string())],
                axum::Json(json!({
                    "error": self.0.to_string(), "code": "read_not_started",
                    "read_started": false, "waited_ms": waited_ms,
                    "class": class, "reason": reason, "retry_after_s": retry_after_s,
                })),
            )
                .into_response();
        }
        if let quipu::Error::GraphMoved { graph, reason } = &self.0 {
            let body = json!({
                "error": self.0.to_string(), "code": "graph_moved",
                "graph": graph, "reason": reason,
            });
            return (status, axum::Json(body)).into_response();
        }
        // Name the refused focuses (aegis-2i6): a bare count sent producers'
        // operators to a custom build to learn which node failed.
        if let quipu::Error::ValidationFailed { messages, .. } = &self.0 {
            const SHOWN: usize = 50;
            let body = json!({
                "error": self.0.to_string(),
                "violations": messages.iter().take(SHOWN).collect::<Vec<_>>(),
                "violations_truncated": messages.len() > SHOWN,
            });
            return (status, axum::Json(body)).into_response();
        }
        let body = json!({ "error": self.0.to_string() });
        (status, axum::Json(body)).into_response()
    }
}

/// Apply the OWL write-time constraint policy (aegis-bmqup) and, opt-in, the
/// reactive materialization observer (quipu-923). Split out of `main` so
/// server.rs stays inside its file-size ratchet baseline.
///
/// Without the `clone_from` the flag is UNREACHABLE: the config field, the
/// store field and the write gate can all exist and `owl.validate_on_write =
/// true` still does nothing, because nothing carries it across — it shipped
/// that way for one test cycle, caught only by an end-to-end write.
pub(crate) fn apply_owl(store: &mut quipu::Store, config: &quipu::QuipuConfig) {
    #[cfg(feature = "owl")]
    {
        store.owl_config_mut().clone_from(&config.owl);
        if config.owl.validate_on_write {
            eprintln!(
                "OWL write-validation enabled (disjointWith + FunctionalProperty enforced on every write)"
            );
        }
        #[cfg(feature = "reactive-reasoner")]
        if config.owl.reactive_materialize {
            store.add_observer(std::sync::Arc::new(quipu::ReactiveOwl));
            eprintln!(
                "reactive OWL materialization enabled — loaded ontologies re-materialize \
                 when touched vocabulary changes"
            );
        }
        // A settable knob this build cannot act on must be LOUD, not silent.
        #[cfg(not(feature = "reactive-reasoner"))]
        if config.owl.reactive_materialize {
            eprintln!(
                "warning: owl.reactive_materialize is set but this build lacks the \
                 reactive-reasoner feature — the observer is NOT registered"
            );
        }
    }
    #[cfg(not(feature = "owl"))]
    {
        let _ = store;
        if config.owl.validate_on_write || config.owl.reactive_materialize {
            eprintln!(
                "warning: [quipu.owl] flags are set but this build lacks the owl feature — ignored"
            );
        }
    }
}

/// Pure compiled identity; called before any Store or model is opened.
pub(crate) fn print_compiled_version() {
    println!("quipu-server {}", env!("CARGO_PKG_VERSION"));
    println!("git_sha: {}", env!("QUIPU_GIT_SHA"));
    println!("git_dirty: {}", env!("QUIPU_GIT_DIRTY"));
}

/// Handle preflight and pure identity/help flags before opening any store.
pub(crate) fn handle_identity_args(args: &[String]) -> bool {
    if check_config::handle(args) {
        return true;
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        print_compiled_version();
        true
    } else if args.iter().any(|a| a == "--help" || a == "-h") {
        check_config::print_usage();
        true
    } else {
        false
    }
}

/// Direct-workflow clients must prove the guard is enabled before writing.
/// Only processing capability is exposed, never deployment configuration or keys.
pub(crate) async fn workflow_capabilities(
    State(store): State<SharedStore>,
) -> Result<axum::Json<JsonValue>, AppError> {
    let enabled = blocking(move || Ok(store.lock().governance_config().enforce_workflows)).await?;
    Ok(axum::Json(
        json!({"enabled": enabled, "signature_version": 2,
        "revision_required": true, "scope": "same-graph", "write_surface": "/update"}),
    ))
}

/// Read-only server status routes, kept with their handlers.
pub(crate) fn status_routes() -> axum::Router<SharedStore> {
    axum::Router::new()
        .route("/health", axum::routing::get(health))
        .route("/version", axum::routing::get(version))
        .route("/stats", axum::routing::get(stats))
        .route(
            "/workflow/capabilities",
            axum::routing::get(workflow_capabilities),
        )
}
