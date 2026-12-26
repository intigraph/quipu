//! The store as the handlers see it — writer lock, read pool, and the
//! request-time config the handlers need (split from `server.rs`, quipu-tkh).

use std::sync::Arc;

use parking_lot::FairMutex;
#[path = "replication_reader.rs"]
mod replication_reader;
#[path = "resolution_cache.rs"]
pub(crate) mod resolution_cache;
#[path = "writer_timing.rs"]
pub(crate) mod writer_timing;

/// FAIR (FIFO) mutex on purpose: std's Mutex is unfair, so a
/// sustained stream of episode writers could re-acquire the lock ahead of
/// readers indefinitely — during the mfg0 incident a `SELECT ... LIMIT 1`
/// measured a 38.5s wait behind a write flood. `FairMutex` hands the lock to
/// the longest waiter, bounding every request's wait to the queue ahead of
/// it. (`parking_lot`'s `lock()` has no poison Result — a panic while holding
/// the lock simply unlocks, which is fine: Store keeps its invariants in
/// `SQLite` transactions, not in Rust-visible state.)
pub(crate) type SharedStore = Arc<StoreHandle>;

/// The store as the handlers see it: ONE writer connection, plus a pool of
/// read-only connections.
///
/// WAL already permits N concurrent readers alongside one writer. Before this,
/// every read took the writer's mutex, so `SQLite`'s concurrency was present and
/// unused — measured at effective parallelism **1.0** for N = 1, 2, 4, 8 on a
/// quiet store, i.e. 8 concurrent queries cost 8x one query's wall time
/// the pre-pool measurement this replaced.
///
/// `lock()` keeps its exact former meaning — the writer, behind the same
/// `FairMutex` — so every existing call site is unchanged and writes are still
/// serialised. `read()` is the new path.
pub(crate) struct StoreHandle {
    /// Coalesced hints only; durable rows remain in the existing SQLite logs.
    pub(crate) commit_wake: tokio::sync::watch::Sender<()>,
    /// The change feed's shared reader, started by the first change stream.
    pub(crate) changes_hub: std::sync::OnceLock<Arc<super::feed_stream::feed_hub::Hub>>,
    /// Separate long local aggregates from short session lookups. Neither
    /// connection serves graph queries or participates in graph composition.
    pub(crate) scanner: Option<FairMutex<quipu::Store>>,
    pub(crate) verifier: Option<FairMutex<quipu::Store>>,
    /// Spent signed-read nonces, outside the graph database's single writer.
    /// Present only with `verifier`, which re-reads the binding at the spend.
    pub(crate) read_nonces: Option<quipu::store::read_nonce_ledger::ReadNonceLedger>,
    pub(crate) graph_metrics: super::graph_metrics::GraphMetrics,
    #[cfg(not(test))]
    pub(crate) writer: FairMutex<quipu::Store>,
    // Short-lived composed fixtures must borrow just the writer. Borrowing
    // the handle would retain its own central reader and all open files.
    #[cfg(test)]
    pub(crate) writer: Arc<FairMutex<quipu::Store>>,
    pub(crate) readers: ReadPool,
    /// Opt-in log-only admission timing; immutable after startup.
    pub(crate) log_query_admission: bool,
    /// Opt-in per-query `SQLite` statement totals; immutable after startup.
    pub(crate) log_query_phases: bool,
    /// `[quipu.server] deck_http` (aegis-blh.2); off unless configured.
    pub(crate) deck_http: bool,
    /// `[quipu.server] attest_http` (aegis-25k); off unless configured.
    pub(crate) attest_http: bool,
    /// Allow exact signing grant reads in addition to the general HTTP switch.
    pub(crate) attest_grant_http: bool,
    #[cfg(test)]
    pub(crate) query_execution_count: std::sync::atomic::AtomicU64,
    pub(crate) query_flights: Option<Arc<crate::query_endpoint::singleflight::Flights>>,
    /// Admitted owners for local feeds and projections, independent of central reads.
    pub(crate) local_catalog: std::sync::OnceLock<Arc<quipu::graph_catalog::GraphSetCatalog>>,
    #[cfg(unix)]
    pub(crate) central_reads: std::sync::OnceLock<Arc<crate::query_endpoint::composed::Serving>>,
    pub(crate) query_capture: Option<Arc<super::query_capture::Capture>>,
    pub(crate) replica: Option<Arc<super::replica::ReplicaStatus>>,
    /// A relay serves its children from this replica (s24.2 S4).
    pub(crate) relay: Option<Arc<super::relay::Relay>>,
    /// Read-pool stores share the built-in `SQLite` vectors table, but cannot
    /// clone boxed external/LanceDB backends. Keep those searches on the writer
    /// so moving `SQLite` search to WAL readers never changes backend semantics.
    pub(crate) vector_reads_pooled: bool,
    /// The configured federation remotes, held for the per-request federated
    /// query path (quipu-tkh). Empty means `federated: true` fans out to the
    /// local store alone.
    pub(crate) federation: quipu::config::FederationConfig,
    /// The embedding provider, captured once when the handle is built.
    ///
    /// The provider is installed at startup and never replaced, so a request
    /// that only needs the provider must not queue on the WRITER for it.
    /// `/search` used to take `lock()` just to clone this `Arc` before its
    /// lock-free ONNX query embed, which parked every text search behind a
    /// long write: a 23 MB `/knot/promote` held the writer ~2 min and every
    /// text `/search` timed out while pooled `/query` answered in 8 ms
    /// (aegis-hzh9rz).
    pub(crate) embedding_provider: Option<Arc<dyn quipu::EmbeddingProvider>>,
    /// Immutable startup search settings. Reading mode/alpha before embedding
    /// must not queue on a busy WAL reader (or the writer fallback).
    pub(crate) search_config: quipu::SearchConfig,
    /// The registered reactive reasoner, kept concrete (not as the
    /// `dyn TransactObserver` the store holds) so `POST /shapes` can hot-swap
    /// its ruleset — quipu-923, gap G6: without this handle, rules loaded at
    /// runtime needed a server restart to take effect.
    #[cfg(feature = "reactive-reasoner")]
    pub(crate) reasoner: Option<Arc<quipu::ReactiveReasoner>>,
    // Last field: detached request/job handles retain ownership until stores close.
    pub(crate) process_writer_lock: Option<quipu::writer_lock::WriterLock>,
}

/// aegis-4qv: the ingest pilot's legacy read participant BORROWS this writer.
/// It only fences commits for a strict cut (never waiting) and reads identity
/// once at preparation; it never writes through it and claims no lease. Every
/// existing call site keeps `lock()` with its exact meaning.
#[cfg(unix)]
impl quipu::store::graph_owner::LegacyWriterFence for StoreHandle {
    fn try_writer(&self) -> Option<parking_lot::FairMutexGuard<'_, quipu::Store>> {
        self.writer.try_lock()
    }

    fn writer(&self) -> parking_lot::FairMutexGuard<'_, quipu::Store> {
        self.writer.lock()
    }
}

/// A fixed set of read-only connections, each owned exclusively while in use.
///
/// `rusqlite::Connection` is `Send` but **not** `Sync`, so this cannot be an
/// `RwLock` over one connection however much the access pattern looks like one:
/// the shape has to be N connections, not a smarter lock over one.
///
/// **What happens when every connection is busy** — the question the design has
/// to answer out loud, because it is where the starvation the `FairMutex` was
/// introduced to bound would come back wearing a new name:
///
/// 1. Fast path: take any connection that is free right now. Work-conserving —
///    a reader never queues while a connection sits idle.
/// 2. Otherwise: queue on ONE connection chosen round-robin, and wait on its
///    `FairMutex`, which is FIFO. So a reader's wait is bounded by the queue on
///    its own connection — roughly 1/N of today's single queue — and it cannot
///    be starved indefinitely by later arrivals.
///
/// The writer keeps its own `FairMutex` and is never in this pool, so the mfg0
/// case that motivated fairness (a `SELECT ... LIMIT 1` measured waiting 38.5s
/// behind a write flood) improves strictly: readers leave the writer's queue
/// entirely rather than sharing it more politely.
///
/// An EMPTY pool is a supported configuration, not a degenerate one: `read()`
/// falls back to the writer lock, which is exactly today's behaviour. In-memory
/// stores take that path because each `:memory:` connection would be a
/// different, empty database — a pool there would not be slow, it would be
/// wrong.
pub(crate) struct ReadPool {
    pub(crate) replication: Option<replication_reader::Lane>,
    pub(crate) conns: Vec<FairMutex<quipu::Store>>,
    pub(crate) next: std::sync::atomic::AtomicUsize,
    pub(crate) point_reserve: bool,
}

impl ReadPool {
    pub(crate) fn empty() -> Self {
        Self {
            replication: None,
            conns: Vec::new(),
            next: std::sync::atomic::AtomicUsize::new(0),
            point_reserve: false,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.conns.len()
    }

    pub(crate) fn reserve_point_reads(&mut self, enabled: bool) -> bool {
        self.point_reserve = enabled && self.len() >= 2;
        self.point_reserve
    }

    pub(crate) fn ordinary_len(&self) -> usize {
        self.len() - usize::from(self.point_reserve)
    }

    pub(crate) fn connections(&self) -> impl Iterator<Item = &FairMutex<quipu::Store>> {
        self.conns.iter().chain(
            self.replication
                .iter()
                .map(replication_reader::Lane::reader),
        )
    }

    /// Drain readers before changing attachments. Hold these through reader
    /// reconciliation. Lock order is pool order, then writer.
    pub(crate) fn lock_topology(
        &self,
        enabled: bool,
    ) -> Vec<parking_lot::FairMutexGuard<'_, quipu::Store>> {
        self.connections()
            .filter(|_| enabled)
            .map(FairMutex::lock)
            .collect()
    }
}

impl StoreHandle {
    /// The two signed-write route switches, both off unless configured.
    pub(crate) fn signed_route_switches(&mut self, server: &quipu::config::ServerConfig) {
        self.deck_http = server.deck_http;
        self.attest_http = server.attest_http;
        self.attest_grant_http = server.attest_grant_http;
    }

    pub(crate) fn commit_wake_for(store: &quipu::Store) -> tokio::sync::watch::Sender<()> {
        let (sender, _) = tokio::sync::watch::channel(());
        let wake = sender.clone();
        store
            .set_commit_wake(move || {
                wake.send_replace(());
            })
            .expect("installing the native feed commit hint hook");
        sender
    }
    /// The serving handle. Store-derived fields are read BEFORE the store moves
    /// into the writer mutex, so nothing a request needs later has to take the
    /// writer to get it (aegis-hzh9rz).
    pub(crate) fn serving(
        store: quipu::Store,
        readers: ReadPool,
        db_path: &str,
        federation: quipu::config::FederationConfig,
    ) -> Self {
        if let Err(error) = store.prepare_resolution_index() {
            eprintln!("resolution label warm failed; using exact scans: {error}");
        }
        let commit_wake = Self::commit_wake_for(&store);
        let local_reader = |purpose: &str| {
            if readers.len() == 0 || db_path == ":memory:" {
                return None;
            }
            match quipu::Store::open_read_only(db_path) {
                Ok(reader) => Some(FairMutex::new(reader)),
                Err(error) => {
                    eprintln!("{purpose} falling back to request readers: {error}");
                    None
                }
            }
        };
        let verifier = local_reader("attestation verification");
        let read_nonces = verifier.as_ref().and_then(|_| {
            let path = quipu::store::read_nonce_ledger::ReadNonceLedger::path_for(db_path);
            quipu::store::read_nonce_ledger::ReadNonceLedger::open(&path)
                .inspect_err(|error| {
                    eprintln!("signed reads settling under the writer: {path}: {error}");
                })
                .ok()
        });
        Self {
            commit_wake,
            changes_hub: std::sync::OnceLock::new(),
            scanner: local_reader("background scans"),
            verifier,
            read_nonces,
            graph_metrics: super::graph_metrics::GraphMetrics::new(db_path),
            vector_reads_pooled: store.has_sqlite_vector_backend(),
            embedding_provider: store.embedding_provider(),
            search_config: store.search_config().clone(),
            #[cfg(not(test))]
            writer: FairMutex::new(store),
            #[cfg(test)]
            writer: Arc::new(FairMutex::new(store)),
            readers,
            log_query_admission: false,
            log_query_phases: false,
            deck_http: false,
            attest_http: false,
            attest_grant_http: false,
            #[cfg(test)]
            query_execution_count: std::sync::atomic::AtomicU64::new(0),
            query_flights: None,
            query_capture: None,
            replica: None,
            relay: None,
            federation,
            local_catalog: std::sync::OnceLock::new(),
            #[cfg(unix)]
            central_reads: std::sync::OnceLock::new(),
            #[cfg(feature = "reactive-reasoner")]
            reasoner: None,
            process_writer_lock: None,
        }
    }

    /// Enter the serving lifecycle after startup warming, with one coalesced
    /// background worker. Requires the server's Tokio runtime.
    pub(crate) fn into_shared(self) -> SharedStore {
        let state = Arc::new(self);
        resolution_cache::start(&state);
        state
    }

    /// Attach the registered reactive reasoner (see the `reasoner` field).
    #[cfg(feature = "reactive-reasoner")]
    pub(crate) fn with_reasoner(mut self, reasoner: Option<Arc<quipu::ReactiveReasoner>>) -> Self {
        self.reasoner = reasoner;
        self
    }

    /// A handle with NO read pool: every read takes the writer lock, which is
    /// the pre-pool behaviour. Used by the in-memory server tests, where a pool
    /// is not merely unhelpful but wrong — each `:memory:` connection would be
    /// its own empty database.
    #[cfg(test)]
    pub(crate) fn writer_only(store: quipu::Store) -> Self {
        let commit_wake = Self::commit_wake_for(&store);
        Self {
            commit_wake,
            changes_hub: std::sync::OnceLock::new(),
            scanner: None,
            verifier: None,
            read_nonces: None,
            graph_metrics: super::graph_metrics::GraphMetrics::new(":memory:"),
            vector_reads_pooled: store.has_sqlite_vector_backend(),
            embedding_provider: store.embedding_provider(),
            search_config: store.search_config().clone(),
            writer: Arc::new(FairMutex::new(store)),
            readers: ReadPool::empty(),
            log_query_admission: false,
            log_query_phases: false,
            deck_http: false,
            attest_http: false,
            attest_grant_http: false,
            #[cfg(test)]
            query_execution_count: std::sync::atomic::AtomicU64::new(0),
            query_flights: None,
            query_capture: None,
            replica: None,
            relay: None,
            federation: quipu::config::FederationConfig::default(),
            local_catalog: std::sync::OnceLock::new(),
            #[cfg(unix)]
            central_reads: std::sync::OnceLock::new(),
            #[cfg(feature = "reactive-reasoner")]
            reasoner: None,
            process_writer_lock: None,
        }
    }

    /// The WRITER connection. Unchanged semantics: one at a time, FIFO-fair.
    /// Every pre-existing `.lock()` call site means exactly what it meant
    /// before, which is why this refactor does not have to audit them.
    #[track_caller]
    pub(crate) fn lock(&self) -> writer_timing::StoreGuard<'_> {
        self.lock_observed(|| {})
    }

    /// Observe acquisition before settlement, without changing writer custody.
    /// The callback only records fixed-size timing; it must not acquire a store.
    #[track_caller]
    pub(crate) fn lock_observed(&self, acquired: impl FnOnce()) -> writer_timing::StoreGuard<'_> {
        quipu::episode_profile::waiting_for_writer();
        let guard = writer_timing::StoreGuard::new(self.writer.lock());
        acquired();
        // A signed write settles HERE, in the same lock hold as its work: its
        // binding is re-checked (a revocation that landed while it queued is
        // honoured) and its nonce spent, even if the work turns out to be a
        // no-op. A refusal is recorded on the request, and the store then
        // refuses to open a transaction for it (aegis-bys8d1).
        if let Some(pending) = quipu::transaction_auth::current_attestation() {
            let _refusal_is_recorded_on_the_request = quipu::write_observation::observe(
                quipu::write_observation::Stage::Attestation,
                || guard.settle_attestation(&pending),
            );
        }
        guard
    }

    /// The writer connection for a metadata-only eligibility observation
    /// (aegis-ehf): no attestation settlement and no reader provider sync, so
    /// holding it spends no nonce and remounts nothing. Callers must refuse an
    /// attested request BEFORE calling this, and must not write through it.
    #[track_caller]
    pub(crate) fn metadata_lock(&self) -> writer_timing::StoreGuard<'_> {
        writer_timing::StoreGuard::new(self.writer.lock())
    }

    /// A cancelled promotion must also leave the queue without waiting for an
    /// unrelated long writer. Settle signed authority only after acquisition.
    #[track_caller]
    pub(crate) fn promotion_lock(
        &self,
        control: &quipu::promotion_control::PromotionControl,
    ) -> quipu::Result<writer_timing::StoreGuard<'_>> {
        loop {
            control.check()?;
            if let Some(guard) = self
                .writer
                .try_lock_for(std::time::Duration::from_millis(50))
            {
                let guard = writer_timing::StoreGuard::new(guard);
                control.check()?;
                if let Some(pending) = quipu::transaction_auth::current_attestation() {
                    let _ = guard.settle_attestation(&pending);
                }
                quipu::transaction_auth::refuse_if_refused()?;
                return Ok(guard);
            }
        }
    }

    /// First writer acquisition for tool handlers. Budget rejection precedes
    /// attestation settlement, so a refused unrun write does not spend its nonce.
    #[track_caller]
    pub(crate) fn write_lock(
        &self,
    ) -> Result<writer_timing::StoreGuard<'_>, super::base::AppError> {
        self.write_lock_observed(|| {})
    }

    #[track_caller]
    pub(crate) fn write_lock_observed(
        &self,
        acquired: impl FnOnce(),
    ) -> Result<writer_timing::StoreGuard<'_>, super::base::AppError> {
        quipu::episode_profile::waiting_for_writer();
        let guard = writer_timing::StoreGuard::new(self.writer.lock());
        acquired();
        super::admission::reject_expired_write()?;
        if let Some(pending) = quipu::transaction_auth::current_attestation() {
            let _refusal_is_recorded_on_the_request = guard.settle_attestation(&pending);
        }
        Ok(guard)
    }

    /// A READ connection from the pool, or the writer when the pool is empty.
    ///
    /// Only call this where the work is genuinely read-only: the connection is
    /// opened `SQLITE_OPEN_READ_ONLY` with `PRAGMA query_only`, so a write
    /// attempted through it fails at `SQLite` rather than corrupting anything —
    /// but failing a request is still a bug, and the borrow checker cannot
    /// catch it here the way `&Store` vs `&mut Store` does in the tool layer.
    pub(crate) fn read(&self) -> parking_lot::FairMutexGuard<'_, quipu::Store> {
        let readers = &self.readers.conns[usize::from(self.readers.point_reserve)..];
        let guard = if readers.is_empty() {
            self.writer.lock()
        } else if let Some(g) = readers.iter().find_map(FairMutex::try_lock) {
            // Work-conserving fast path.
            g
        } else {
            // All busy: queue FIFO on one connection. Relaxed is right — this
            // is a load-spreading hint, not a synchronisation edge.
            let i = self
                .readers
                .next
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                % readers.len();
            readers[i].lock()
        };
        self.sync_reader(guard)
    }

    /// The reserved connection is never borrowed by ordinary readers. Keeping
    /// both connection and async admission separate prevents either FIFO from
    /// recreating the expensive backlog in front of a point request.
    pub(crate) fn point_read(&self) -> parking_lot::FairMutexGuard<'_, quipu::Store> {
        if self.readers.point_reserve {
            self.sync_reader(self.readers.conns[0].lock())
        } else {
            self.read()
        }
    }

    fn sync_reader<'a>(
        &'a self,
        mut guard: parking_lot::FairMutexGuard<'a, quipu::Store>,
    ) -> parking_lot::FairMutexGuard<'a, quipu::Store> {
        // A failed sync cannot serve an incomplete composition. Release the
        // pool guard BEFORE waiting for the composed writer, preserving the
        // topology transition's pool-then-writer lock order.
        if let Err(e) = guard.sync_frozen_attachments() {
            eprintln!(
                "{} read-pool frozen-pack sync failed: {e}",
                quipu::time::now_iso()
            );
            drop(guard);
            return self.writer.lock();
        }
        guard
    }

    /// Whether `/episode` can resolve on a pooled reader (aegis-xi0): only when
    /// `vector_read()` would NOT fall back to the writer, which would put the
    /// resolution back under the writer mutex with nothing gained.
    pub(crate) fn resolves_off_writer(&self) -> bool {
        self.vector_reads_pooled && !self.readers.conns.is_empty()
    }

    /// A read connection that preserves the configured vector backend.
    pub(crate) fn vector_read(&self) -> parking_lot::FairMutexGuard<'_, quipu::Store> {
        if self.vector_reads_pooled {
            self.read()
        } else {
            // Preserve lock()'s attestation settlement even though this reader
            // interface intentionally contributes no explicit-writer metric.
            let guard = self.writer.lock();
            if let Some(pending) = quipu::transaction_auth::current_attestation() {
                let _refusal_is_recorded_on_the_request = quipu::write_observation::observe(
                    quipu::write_observation::Stage::Attestation,
                    || guard.settle_attestation(&pending),
                );
            }
            guard
        }
    }
}

impl ReadPool {
    /// Build the pool for a served store. Lives here rather than in `serve`
    /// because the construction rules — when a pool must NOT be built, and what
    /// a partial open means — are properties of the pool, not of startup.
    pub(crate) fn open(db_path: &str, store: &quipu::Store, want: usize) -> Self {
        if db_path == ":memory:" {
            ReadPool::empty()
        } else if store.has_attachments() {
            // Plain read-only opens do not mount configured attachments. Until
            // pool readers can preserve that topology, use the composed writer
            // connection rather than silently answering from main alone.
            eprintln!("read pool: DISABLED — attachments require the composed store connection");
            ReadPool::empty()
        } else if store.has_vector_delegate() || store.has_local_vector_backend() {
            // FAIL SAFE, not fail silent. The vector backends are boxed trait
            // objects and are not `Clone`, so `adopt_read_config_from` cannot carry
            // them onto a pooled reader — and `unified_search`, `ask`,
            // `search_nodes` and `search_facts` are all pooled AND vector-backed.
            // A pool built here would answer those from the built-in SQLite vectors
            // table while the writer answered from the configured backend: same
            // question, two answers, no error, decided by which connection happened
            // to take the request.
            //
            // Not reachable in this deployment — the REST server configures neither
            // backend today (`lancedb: false`) — which is exactly why it needs to be
            // a guard rather than a note. Whoever turns LanceDB on will not be
            // thinking about the read pool.
            eprintln!(
                "read pool: DISABLED — a vector delegate/local backend is configured and \
                 cannot be shared with read-only connections. Serving reads from the writer \
                 rather than answering vector search two different ways."
            );
            ReadPool::empty()
        } else {
            let mut conns = Vec::with_capacity(want.saturating_add(1));
            for i in 0..want.saturating_add(1) {
                match store.open_pool_reader(db_path) {
                    Ok(mut r) => {
                        r.adopt_read_config_from(store);
                        conns.push(FairMutex::new(r));
                    }
                    Err(e) => {
                        eprintln!(
                            "warning: read connection {i} of {want} failed to open ({e}) — \
                             continuing with {i}; reads fall back to the writer when the pool is empty"
                        );
                        break;
                    }
                }
            }
            let replication = conns.pop().map(replication_reader::Lane::new);
            ReadPool {
                replication,
                conns,
                next: std::sync::atomic::AtomicUsize::new(0),
                point_reserve: false,
            }
        }
    }
}
