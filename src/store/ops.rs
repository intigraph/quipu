//! Store write and read operations: transact, query, retract, time-travel.

use rusqlite::params;

use crate::error::Result;
use crate::types::{Fact, Op, Value};

use super::{Datum, Store};

pub use super::retraction::{IdentityOrphan, OrphanPolicy, RetractEpisodeOutcome};

#[path = "ops_post_commit.rs"]
mod post_commit;
#[path = "ops_speculate.rs"]
mod speculate;

// Refusal ordering provenance (camayoc-0d3) remains in the transaction helper.
#[path = "ops_transaction.rs"]
mod transaction;

/// Result of staging a transaction's rows into the open `quipu_transact`
/// savepoint, threaded to [`Store::after_commit_hooks`] after RELEASE.
pub(super) struct Staged {
    tx_id: i64,
    /// What this write did, for `quipu_write_facts_total` (aegis-gwkd76). Taken
    /// from values staging computes anyway: no extra store read.
    counts: StagedCounts,
    /// Native fluent rows constructed after transaction allocation.
    materialized: Option<Vec<Datum>>,
    /// An exact native replay rolls back its tentative allocation.
    replayed: bool,
    /// The COMPLETE set of changes this write made to the current-fact view, or
    /// `None` when the write path cannot vouch that it is complete.
    ///
    /// `Some` lets the resident read model be maintained instead of rebuilt.
    /// It is `None` whenever something closed or added facts that are not in
    /// this list — OWL domain/range inference extends the batch, and
    /// functional-property supersede closes prior values with a bulk
    /// `UPDATE ... WHERE v != ?` that never enumerates what it hit. Neither is
    /// reconstructible from the caller's datums, so the honest answer is to say
    /// so and let the model rebuild.
    effective: Option<Vec<Datum>>,
    /// Datums actually asserted (skipping idempotent no-ops), for reactive
    /// observer notification.
    #[cfg(feature = "reactive-reasoner")]
    asserts: Vec<Datum>,
    /// Datums actually retracted, for reactive observer notification.
    #[cfg(feature = "reactive-reasoner")]
    retracts: Vec<Datum>,
}

/// Datum counts a staged write already knows (see `metrics::writes`).
#[derive(Clone, Copy)]
struct StagedCounts {
    inferred: usize,
    asserted: usize,
    retracted: usize,
    superseded: usize,
}

/// Every current fact one producer's source tag owns in one graph.
///
/// `+f.g` is deliberate (aegis-m6agjy). Written as a plain `f.g = ?2`, SQLite
/// drives the join from `facts` through `idx_geav (g, ...)`, because that index
/// also satisfies the `ORDER BY` and the store keeps no `sqlite_stat1` to say
/// the source is selective. That visits every fact in the graph and looks up each
/// one's transaction, so every snapshot replacement paid for a whole-graph walk
/// however small the snapshot: a ~4s floor on each `/knot` replace, measured on
/// both yupana-promote and camayoc-producer, while holding the single writer.
/// The unary `+` takes `g` out of index selection, so the plan becomes
/// `idx_tx_source (source=?)` then `idx_tx (tx=?)` plus a small sort. Both halves
/// are needed: on a 1.5M-fact copy of the live schema the index alone left the
/// plan unchanged (885ms), `+f.g` alone scanned the table (972ms), and together
/// they took 0.05ms, returning identical rows in identical order.
///
/// `f.v` in the `ORDER BY` keeps that order EXACT. The old plan read facts in
/// `idx_geav (g, e, a, v)` order, so rows sharing `(e, a)` came out by `v`
/// without the statement saying so; on a production copy 19,867 of 29,349 rows
/// for one repo's source share their `(e, a)`. Without `f.v` the new plan
/// returns the same rows with those ties in a different order.
pub(crate) const SOURCE_RETRACTION_SQL: &str = "SELECT f.e, f.a, f.v, f.tx, f.valid_from, f.valid_to, f.op \
     FROM facts f JOIN transactions t ON f.tx = t.id \
     WHERE t.source = ?1 AND +f.g = ?2 AND f.op = 1 AND f.valid_to IS NULL \
     ORDER BY f.e, f.a, f.v";

impl Store {
    // -- Write path --

    /// Atomically write a batch of datums in a single transaction.
    /// Returns the transaction id.
    pub fn transact(
        &mut self,
        datums: &[Datum],
        timestamp: &str,
        actor: Option<&str>,
        source: Option<&str>,
    ) -> Result<i64> {
        // Default write target is the ROOT graph (g=0) — the source of truth.
        // Named-graph overlays use transact_to_graph (aegis-g1al / quipu #36).
        self.transact_to_graph(datums, timestamp, actor, source, 0)
    }

    /// Stage a transaction's rows into the open `quipu_transact` savepoint, then
    /// run the write-time policy guard against the pending post-state. Returns
    /// the tx id (and, under `reactive-reasoner`, the written datum indices) on
    /// success; any `Err` (including a policy denial) leaves the savepoint open
    /// for the caller to roll back.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn stage_and_guard(
        &mut self,
        datums: &[Datum],
        timestamp: &str,
        actor: Option<&str>,
        source: Option<&str>,
        graph: i64,
        retract_source: Option<&str>,
    ) -> Result<Staged> {
        self.stage_and_guard_in_transaction(
            datums,
            timestamp,
            actor,
            source,
            graph,
            retract_source,
            None,
        )
    }

    /// The C1 writer has already allocated its one transaction under an
    /// independent SQLite writer reservation. Reuse only that exact current
    /// transaction; this is not a public historical-tx insertion primitive.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn stage_and_guard_in_transaction(
        &mut self,
        datums: &[Datum],
        timestamp: &str,
        actor: Option<&str>,
        source: Option<&str>,
        graph: i64,
        retract_source: Option<&str>,
        existing_tx: Option<i64>,
    ) -> Result<Staged> {
        self.stage_and_guard_window(
            datums,
            timestamp,
            actor,
            source,
            graph,
            retract_source,
            None,
            existing_tx,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn stage_and_guard_window(
        &mut self,
        datums: &[Datum],
        timestamp: &str,
        actor: Option<&str>,
        source: Option<&str>,
        graph: i64,
        retract_source: Option<&str>,
        window: Option<super::source_claims::ClaimWindow>,
        existing_tx: Option<i64>,
        fluent: Option<crate::fluent::writer::NativeWrite<'_>>,
    ) -> Result<Staged> {
        if fluent.is_some()
            && (existing_tx.is_some()
                || window.is_some()
                || retract_source.is_some()
                || !datums.is_empty())
        {
            return Err(crate::Error::InvalidValue(
                "fluent append cannot replace or reuse transactions".into(),
            ));
        }
        if window.is_some() && existing_tx.is_some() {
            return Err(crate::Error::InvalidValue(
                "mapping settlement cannot reuse a claim-window transaction".into(),
            ));
        }
        let tx_id = if let Some(tx) = existing_tx {
            self.validate_mapping_transaction(tx, timestamp, actor, source)?;
            tx
        } else {
            crate::transaction_auth::begin(&self.conn, timestamp, actor, source)?
        };

        // begin() has obtained the SQLite writer reservation before any shape,
        // target or existing-event read. A builder cannot select its own tx.
        let materialized = match fluent
            .map(|request| request.materialize(self, graph, tx_id, timestamp))
            .transpose()?
        {
            None => None,
            Some(crate::fluent::writer::Prepared::Write(datums)) => Some(datums),
            Some(crate::fluent::writer::Prepared::Replay(tx_id)) => {
                return Ok(Staged {
                    tx_id,
                    materialized: None,
                    replayed: true,
                    counts: StagedCounts {
                        inferred: 0,
                        asserted: 0,
                        retracted: 0,
                        superseded: 0,
                    },
                    effective: Some(Vec::new()),
                    #[cfg(feature = "reactive-reasoner")]
                    asserts: Vec::new(),
                    #[cfg(feature = "reactive-reasoner")]
                    retracts: Vec::new(),
                });
            }
        };
        let datums = materialized.as_deref().unwrap_or(datums);
        // The human trust-root registry as it stands BEFORE this write
        // (aegis-kzt0ql.9.4). Compared with the post-state below.
        let workflow_before = if self.governance_config().enforce_workflows {
            Some(crate::governance::workflow::capture(self, datums, graph)?)
        } else {
            None
        };
        let trust_before = crate::governance::trust_root::snapshot(self)?;

        // Domain/range axioms are not merely a one-time migration at ontology
        // load. Apply them to every newly asserted edge so a range such as
        // `runs_on -> Host` stays true for facts ingested after the load
        // (aegis-qfncf). The inferred datums join this same transaction: guards,
        // events and reactive observers see the post-inference write atomically.
        #[cfg(feature = "owl")]
        let staged_datums = {
            let mut staged = datums.to_vec();
            staged.extend(self.owl_domain_range_inferences(datums, timestamp)?);
            staged
        };
        #[cfg(not(feature = "owl"))]
        let staged_datums = datums.to_vec();
        // Check inferred additions too: an OWL domain/range declaration must
        // not provide an alternate way to manufacture a protected record.
        crate::shape_mapping::write_scope::check(self, graph, &staged_datums)
            .map_err(|error| self.stash_refusal("shape-mapping", error, staged_datums.len()))?;
        crate::entity_key_guard::check_write(self, graph, &staged_datums)
            .map_err(|e| self.stash_refusal("key-identity", e, staged_datums.len()))?;
        // Whether anything beyond the caller's datums entered this write.
        let inferred = staged_datums.len() != datums.len();

        let fluent_admission = if fluent.is_some() {
            super::fluent_guard::check_native_inferences(
                self,
                graph,
                datums,
                &staged_datums[datums.len()..],
            )
        } else {
            super::fluent_guard::check(self, graph, &staged_datums)
        };
        fluent_admission.map_err(|e| self.stash_refusal("fluent", e, staged_datums.len()))?;

        // Functional-property supersede (aegis-7vn3b). MUST run before the insert
        // loop below: it closes the PRIOR value so the new one lands as the only
        // current fact. Run after, and both would be live and the OWL gate would
        // reject the write — which is exactly the bug, an ordinary update turned
        // into an HTTP 400.
        #[cfg(feature = "owl")]
        let superseded =
            self.supersede_functional_values(&staged_datums, timestamp, graph, tx_id)?;
        // Without `owl` there is no functional-property supersede at all, so
        // nothing outside the caller's datums can close a fact.
        #[cfg(not(feature = "owl"))]
        let superseded = 0usize;

        if fluent.is_some() {
            self.permit_native_fluent_records(tx_id, graph, datums)?;
        }
        // A shared tx must not overwrite another graph's claim, including an
        // OWL-inferred claim absent from the caller's original batch.
        if existing_tx.is_some() {
            for d in &staged_datums {
                let aliases: bool = self.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM facts WHERE e=?1 AND a=?2 AND v=?3 AND tx=?4 AND g!=?5)",
                    params![d.entity, d.attribute, d.value.to_bytes(), tx_id, graph],
                    |row| row.get(0),
                )?;
                if aliases {
                    return Err(crate::Error::InvalidValue(
                        "shared transaction aliases a claim across graphs".into(),
                    ));
                }
            }
        }
        let (asserts, retracts) =
            if existing_tx.is_some() && source == Some(super::mapping_atomic::SOURCE) {
                if retract_source.is_some() {
                    return Err(crate::Error::InvalidValue(
                        "existing transaction is reserved for mapping lifecycle settlement".into(),
                    ));
                }
                self.stage_mapping_valid_time(&staged_datums, graph, tx_id, timestamp)?
            } else {
                self.stage_source_claims(
                    &staged_datums,
                    graph,
                    tx_id,
                    timestamp,
                    retract_source,
                    window,
                )?
            };
        if let Some(request) = fluent {
            request.persist_origin(self, graph, tx_id)?;
            self.finish_native_fluent_records(tx_id)?;
            super::fluent_guard::check_native_capacity(self, graph)
                .map_err(|e| self.stash_refusal("fluent", e, staged_datums.len()))?;
        }
        let written_asserts: Vec<_> = asserts.iter().collect();
        let written_retracts: Vec<_> = retracts.iter().collect();

        // Definition-time placement check (SARC §4.2). Runs FIRST and only on
        // writes that define or amend a policy: a malformed constraint must be
        // refused before it can be evaluated, or the very next write is judged
        // by a rule whose class and enforcement point disagree.
        // Each gate's refusal is STASHED (not written) via `stash_refusal`:
        // this all runs inside the open savepoint, so the durable
        // `write.refused` event is recorded by the caller's error path after
        // the rollback (camayoc-0d3).
        self.validate_policy_placement(&staged_datums, graph)
            .map_err(|e| self.stash_refusal("placement", e, staged_datums.len()))?;

        // Transition-signature gate (quipu-8cc): a staged
        // `aegis:TransitionEvent` must carry a signature that verifies under
        // its performing agent's registered key, or the write rolls back.
        // Same contract and refusal plumbing as the placement check above.
        self.verify_transition_signatures(&staged_datums, graph)
            .map_err(|e| self.stash_refusal("transition", e, staged_datums.len()))?;

        if let Some(before) = workflow_before {
            crate::governance::workflow::validate(self, &before, &staged_datums, graph)
                .map_err(|e| self.stash_refusal("workflow", e, staged_datums.len()))?;
        }

        // Verdict signature-scheme gate (src/verdict_schemes): a registration
        // declaring an unknown scheme, or a hardware scheme while
        // `hardware_verdict_schemes` is off, rolls back. Always on; inert for
        // any write that does not assert `aegis:signatureScheme`.
        self.refuse_disabled_signature_schemes(&staged_datums)
            .map_err(|e| self.stash_refusal("signature-scheme", e, staged_datums.len()))?;

        // Write-time policy guard (the loom). Runs against the staged post-state
        // (same connection sees the open savepoint). A denial returns Err here
        // and the caller rolls the savepoint back — the write never commits.
        // `datums.len()` marks where the caller's datums end and OWL inference
        // begins: the quarantine hashes the attempt as the WRITER made it.
        self.enforce_write_policies(&staged_datums, datums.len(), graph)
            .map_err(|e| self.stash_refusal("policy", e, staged_datums.len()))?;

        // OWL write-time constraints (aegis-bmqup): disjointWith and
        // FunctionalProperty. Same contract as the policy guard above — an Err
        // here rolls the savepoint back, so a violating write never commits.
        // Placed AFTER the policy gate so authority and governance still decide
        // first, and BEFORE emit_events so a rejected write emits nothing.
        #[cfg(feature = "owl")]
        self.enforce_owl_constraints(&staged_datums)
            .map_err(|e| self.stash_refusal("owl", e, staged_datums.len()))?;

        // Human trust-root gate (aegis-kzt0ql.9.4). ALWAYS ON: no config flag,
        // and NOT skipped while recording verdicts. It compares the human-tier
        // registry before and after, so it also sees changes no datum names
        // (supersede closures). See `governance::trust_root` for why it has
        // no switch.
        crate::governance::trust_root::check(
            self,
            &trust_before,
            &staged_datums,
            self.trust_root_bootstrap.as_deref(),
        )
        .map_err(|e| self.stash_refusal("trust-root", e, staged_datums.len()))?;

        // Event log (event-log P1): append this tx's semantic events INSIDE the
        // savepoint, AFTER the policy guard — a denied write emits nothing, a
        // rolled-back write takes its events with it, and offset order equals
        // commit order because nothing else can commit between here and RELEASE.
        self.emit_events(
            &written_asserts,
            &written_retracts,
            tx_id,
            timestamp,
            source,
            graph,
        )?;

        // Only vouch for the change set when nothing outside it touched the
        // current-fact view. `superseded` counts functional-property closures;
        // `inferred` is true when OWL inference extended the batch.
        let effective = if superseded == 0 && !inferred {
            let mut all: Vec<Datum> =
                Vec::with_capacity(written_asserts.len() + written_retracts.len());
            all.extend(written_asserts.iter().map(|d| (*d).clone()));
            all.extend(written_retracts.iter().map(|d| (*d).clone()));
            Some(all)
        } else {
            None
        };

        Ok(Staged {
            tx_id,
            counts: StagedCounts {
                inferred: staged_datums.len().saturating_sub(datums.len()),
                asserted: written_asserts.len(),
                retracted: written_retracts.len(),
                superseded,
            },
            effective,
            materialized,
            replayed: false,
            #[cfg(feature = "reactive-reasoner")]
            asserts,
            #[cfg(feature = "reactive-reasoner")]
            retracts,
        })
    }

    /// Set `(entity, predicate)` to exactly `value`: retract every current
    /// object on that predicate and assert the new one, in ONE transaction
    /// — the ergonomic follow-up to the bare-string-object fix.
    ///
    /// Re-parenting as retract-then-assert is two calls the caller must
    /// sequence; forgetting the retract half leaves a MULTI-VALUED
    /// `reports_to` — silently wrong in the opposite direction from the
    /// silent-no-op vqy9 fixed. Single-valued predicates want a supersede
    /// primitive, and atomicity has to come from the store: both halves ride
    /// one `transact`, so no reader ever observes the predicate empty and a
    /// crash cannot strand it half-done.
    ///
    /// SINGLE-VALUE semantics by design: ALL current objects are replaced,
    /// however many there are (that is what "set" means — it is also the
    /// repair for an accidentally multi-valued predicate). A caller wanting
    /// add-without-remove asserts via `/knot` instead.
    ///
    /// Idempotent: setting the already-sole-current value is a no-op returning
    /// `(0, 0, 0)` — no transaction is written, matching `retract_triples`'
    /// `(0, 0)` convention for "nothing to do".
    ///
    /// Returns `(tx_id, retracted, asserted)`.
    // aegis-byn4fn: the eighth argument is the transaction source. It is the
    // handle by which these facts can ever be retracted, so it belongs on the
    // write path itself; bundling the parameters into a struct to satisfy the
    // lint would hide it from every call site, which is how it came to be
    // missing in the first place.
    #[allow(clippy::too_many_arguments)]
    pub fn set_triple(
        &mut self,
        entity: i64,
        predicate: i64,
        value: Value,
        timestamp: &str,
        actor: Option<&str>,
        explicit_str: bool,
        source: Option<&str>,
    ) -> Result<(i64, usize, usize)> {
        super::set::set_triple(
            self,
            entity,
            predicate,
            value,
            timestamp,
            actor,
            explicit_str,
            source,
        )
    }

    /// Episode-scoped logical retraction (aegis-hxb).
    ///
    /// Retract every currently-active asserted fact whose owning transaction was
    /// the ingest of the named episode. This is a *logical* retraction via the
    /// existing bitemporal [`Op::Retract`]/`valid_to` close path — facts are
    /// never physically deleted, so time-travel queries (`/cord`, `facts_as_of`,
    /// `entity_history`) still show them, now closed.
    ///
    /// **Provenance unit = the episode's transaction(s).** Every episode write
    /// goes through one [`transact`](Store::transact) stamped
    /// `source = "episode:{name}"` (see `episode::ingest_episode` →
    /// `rdf::ingest_rdf`). Selecting active facts by that transaction source is
    /// *complete* — it covers the episode activity node, its generated entities,
    /// the bare relationship triples (edges), and any reified confidence
    /// statements — whereas `prov:wasGeneratedBy` only links entity nodes.
    ///
    /// **Shared-IRI safety.** Idempotent assertion (see `transact`) means each
    /// active `(e, a, v)` belongs to exactly one owning transaction. Retracting
    /// episode X therefore closes only the facts X's transaction actually wrote;
    /// facts about shared entities (e.g. `quipu-server`, `kotare`) asserted by
    /// other episodes or write paths stay active. Re-ingests of the same episode
    /// produce multiple transactions that all share the source tag, so every one
    /// of the episode's currently-active contributions is caught.
    ///
    /// **Identity is not collateral (aegis-arup).** Episode scope is not
    /// attribute-aware — `rdfs:label` and `rdf:type` are ordinary facts — so a
    /// naive scope-only retraction strips the name and type off any node whose
    /// identity this episode declared, while edges from other episodes keep it
    /// alive: a GHOST, present to predicate queries and invisible to every label
    /// scan and type query. This path therefore applies
    /// [`OrphanPolicy::Preserve`] by default: identity facts are kept ACTIVE for
    /// entities that retain surviving references, and removed with the rest for
    /// entities that leave the graph entirely. Use
    /// [`retract_episode_with_policy`](Store::retract_episode_with_policy) to
    /// pick `Refuse` or the legacy `Allow`, and to see which entities were
    /// affected.
    ///
    /// **Idempotent.** Retracting an episode with no active facts (already
    /// retracted, or never ingested) is a no-op: returns `(NOOP_TX, [])`. A
    /// second retraction after a preserving one is also a no-op — the only facts
    /// left in scope are the preserved identity triples, which are preserved
    /// again.
    ///
    /// Returns `(tx_id, retracted_facts)`. `tx_id` is the retraction
    /// transaction, or [`crate::episode::NOOP_TX`] when nothing was retracted.
    pub fn retract_episode(
        &mut self,
        episode_name: &str,
        timestamp: &str,
        actor: Option<&str>,
    ) -> Result<(i64, Vec<Fact>)> {
        let outcome = self.retract_episode_with_policy(
            episode_name,
            timestamp,
            actor,
            OrphanPolicy::default(),
        )?;
        Ok((outcome.tx_id, outcome.retracted))
    }

    /// [`retract_episode`](Store::retract_episode) with an explicit ghost-node
    /// policy and a full report of what the retraction did to node identity
    /// (aegis-arup).
    ///
    /// Episode scope alone is *not* attribute-aware: `rdfs:label` and `rdf:type`
    /// are ordinary facts, so retracting the episode that declared a node's
    /// identity strips its name and type while edges asserted by OTHER episodes
    /// survive — leaving a node that answers predicate queries but is invisible
    /// to every label scan and type query the read path uses. See
    /// [`OrphanPolicy`] for the three contracts and which one is the default.
    ///
    /// Whatever the policy, the outcome names the affected entities: the API can
    /// no longer return an identical `{"retracted": N}` for a clean cleanup and
    /// a mutilation.
    pub fn retract_episode_with_policy(
        &mut self,
        episode_name: &str,
        timestamp: &str,
        actor: Option<&str>,
        policy: OrphanPolicy,
    ) -> Result<RetractEpisodeOutcome> {
        let source_tag = format!("episode:{episode_name}");

        // Currently-active asserted facts written by this episode's
        // transaction(s). Join keeps it precise: a fact is in scope only if its
        // own owning tx carried the episode source tag.
        let facts = {
            let mut stmt = self.conn.prepare(
                "SELECT f.e, f.a, f.v, f.tx, f.valid_from, f.valid_to, f.op \
                 FROM facts f JOIN transactions t ON f.tx = t.id \
                 WHERE t.source = ?1 AND f.op = 1 AND f.valid_to IS NULL \
                 ORDER BY f.e, f.a",
            )?;
            Self::collect_facts(&mut stmt, params![source_tag])?
        };

        if facts.is_empty() {
            return Ok(RetractEpisodeOutcome {
                tx_id: crate::episode::NOOP_TX,
                retracted: Vec::new(),
                preserved_identity: Vec::new(),
                orphans: Vec::new(),
                policy,
            });
        }

        let orphans = self.identity_orphans(&facts, &source_tag)?;

        if policy == OrphanPolicy::Refuse && !orphans.is_empty() {
            let mut names: Vec<String> = orphans
                .iter()
                .map(|o| {
                    let iri = self
                        .resolve(o.entity)
                        .unwrap_or_else(|_| o.entity.to_string());
                    let missing = match (o.lost_label, o.lost_type) {
                        (true, true) => "rdfs:label + rdf:type",
                        (true, false) => "rdfs:label",
                        _ => "rdf:type",
                    };
                    format!("{iri} (loses {missing})")
                })
                .collect();
            names.sort();
            return Err(crate::error::Error::InvalidValue(format!(
                "retracting episode '{episode_name}' would orphan the identity of {} node(s) that \
                 keep surviving references — they would become unlabelled/untyped ghosts, \
                 invisible to label scans and rdf:type queries: {}. Re-run with \
                 on_orphan=preserve to keep their identity, or on_orphan=allow to accept the \
                 ghosts (and re-post identity yourself).",
                orphans.len(),
                names.join(", ")
            )));
        }

        // Under Preserve, identity facts for at-risk entities stay ACTIVE: a node
        // that survives the retraction keeps its name and type. A node with no
        // surviving references is not at risk and is removed whole.
        let preserved_identity: Vec<Fact> = if policy == OrphanPolicy::Preserve {
            let (label_id, type_id) = self.identity_predicate_ids()?;
            facts
                .iter()
                .filter(|f| {
                    orphans.iter().any(|o| {
                        o.entity == f.entity
                            && ((o.lost_label && Some(f.attribute) == label_id)
                                || (o.lost_type && Some(f.attribute) == type_id))
                    })
                })
                .cloned()
                .collect()
        } else {
            Vec::new()
        };

        let retracted: Vec<Fact> = facts
            .into_iter()
            .filter(|f| {
                !preserved_identity.iter().any(|p| {
                    p.entity == f.entity && p.attribute == f.attribute && p.value == f.value
                })
            })
            .collect();

        if retracted.is_empty() {
            return Ok(RetractEpisodeOutcome {
                tx_id: crate::episode::NOOP_TX,
                retracted,
                preserved_identity,
                orphans,
                policy,
            });
        }

        let datums: Vec<Datum> = retracted
            .iter()
            .map(|f| Datum {
                entity: f.entity,
                attribute: f.attribute,
                value: f.value.clone(),
                valid_from: f.valid_from.clone(),
                valid_to: None,
                op: Op::Retract,
            })
            .collect();

        // Stamp the retraction tx with a distinct source so it is traceable and
        // never re-selected as one of the episode's own assertions.
        let tag = format!("retract-episode:{episode_name}");
        // aegis-gxfm: refuse, naming the nodes, if what is left of a node still
        // typed by another writer misses a value a reject shape requires.
        self.enforce_retraction_shapes(&datums, 0, Some(&source_tag), actor, Some(&tag))?;
        let tx_id = self.transact_to_graph_scoped(
            &datums,
            timestamp,
            actor,
            Some(&tag),
            0,
            Some(&source_tag),
        )?;
        Ok(RetractEpisodeOutcome {
            tx_id,
            retracted,
            preserved_identity,
            orphans,
            policy,
        })
    }

    /// Build the retractions needed to replace a producer-owned episode
    /// snapshot, without committing them. The caller combines these datums with
    /// the replacement assertions (`replacement`, which the plan reads to keep
    /// renamed nodes to one label; see [`Self::plan_source_replacement`]) in
    /// one transaction.
    pub(crate) fn plan_episode_replacement(
        &self,
        episode_name: &str,
        graph: i64,
        replacement: &[Datum],
    ) -> Result<Vec<Datum>> {
        let source_tag = format!("episode:{episode_name}");
        self.plan_source_replacement(&source_tag, graph, replacement)
    }

    /// Build the retractions needed to atomically replace all current facts
    /// owned by one stable transaction source.
    ///
    /// Episodes use `episode:<name>`; complete Turtle producers use
    /// `snapshot:<producer-key>`. Keeping the planner source-based makes
    /// replacement a store primitive rather than an episode-only convention.
    pub(crate) fn plan_source_retraction(
        &self,
        source_tag: &str,
        graph: i64,
    ) -> Result<Vec<Datum>> {
        self.plan_source_replacement(source_tag, graph, &[])
    }

    /// Build the retractions for replacing `source_tag`'s facts with
    /// `replacement` (the new payload's assertions).
    ///
    /// ## Why the replacement has to be seen here (aegis-p9q)
    ///
    /// Label retention below protects a node another producer references
    /// from becoming unnameable. It used to be decided from the OLD facts
    /// alone, so an owner that RENAMED such a node kept its old label too:
    /// the caller only cancels retractions whose exact `(e, a, v)` is
    /// re-asserted, and a renamed value never matches. The node ended with
    /// two current labels. When the replacement asserts an `rdfs:label` for
    /// the entity, the node stays named and the old label is retracted;
    /// retention applies only when the new payload leaves the node unnamed.
    pub(crate) fn plan_source_replacement(
        &self,
        source_tag: &str,
        graph: i64,
        replacement: &[Datum],
    ) -> Result<Vec<Datum>> {
        let facts = {
            let mut stmt = self.conn.prepare(SOURCE_RETRACTION_SQL)?;
            Self::collect_facts(&mut stmt, params![source_tag, graph])?
        };
        // Keep a label for nodes still referenced by another producer, so a
        // disappearing inventory item does not leave an unnameable dangling
        // reference. Types are deliberately not preserved: for snapshot
        // producers, a type assertion is often the inventory membership fact
        // readers count, and retaining it would make removal invisible.
        let orphans = self.identity_orphans(&facts, source_tag)?;
        let (label_id, _) = self.identity_predicate_ids()?;
        let relabelled: std::collections::BTreeSet<i64> = replacement
            .iter()
            .filter(|d| d.op == Op::Assert && Some(d.attribute) == label_id)
            .map(|d| d.entity)
            .collect();
        Ok(facts
            .into_iter()
            .filter(|f| {
                !orphans.iter().any(|o| {
                    o.entity == f.entity
                        && o.lost_label
                        && Some(f.attribute) == label_id
                        && !relabelled.contains(&o.entity)
                })
            })
            .map(|f| Datum {
                entity: f.entity,
                attribute: f.attribute,
                value: f.value,
                valid_from: f.valid_from,
                valid_to: None,
                op: Op::Retract,
            })
            .collect())
    }

    /// Does `entity` carry an active `predicate` fact from outside `source_tag`?
    pub(super) fn has_surviving_predicate(
        &self,
        entity: i64,
        predicate: Option<i64>,
        source_tag: &str,
    ) -> Result<bool> {
        let Some(predicate) = predicate else {
            return Ok(false);
        };
        let mut stmt = self.conn.prepare(
            "SELECT 1 FROM facts f JOIN transactions t ON f.tx = t.id \
             WHERE f.op = 1 AND f.valid_to IS NULL AND f.g = 0 \
               AND f.e = ?1 AND f.a = ?2 \
               AND (t.source IS NULL OR t.source <> ?3) \
             LIMIT 1",
        )?;
        Ok(stmt.exists(params![entity, predicate, source_tag])?)
    }
}

/// Build retraction datums for `facts`, at most ONE per distinct `(e, a, v)`.
///
/// The store is append-only, so one logical triple can be backed by MANY fact
/// rows — every re-assert from a different transaction adds another. `facts` is
/// therefore NOT deduplicated, and mapping it 1:1 onto retraction datums put
/// several rows with the same `(e, a, v)` into a single transaction. That
/// violates `facts`' PRIMARY KEY `(e, a, v, tx)`, so retraction failed outright
/// with a UNIQUE constraint error — on exactly the entities most worth
/// retracting, because being old and re-asserted is what creates the duplicates.
///
/// Measured on the live graph (aegis-a0ne), counting only what `entity_facts`
/// actually returns (`op = 1 AND valid_to IS NULL`): 86 duplicate groups over
/// 29 of 972 entities (3.0%), worst single group 132 rows. The affected set is
/// the graph's most-referenced nodes — graphiti (+273 redundant rows), kotare
/// (+123), bobbin, traefik, dolt — i.e. retraction failed precisely on the
/// entities most likely to need correcting. `luvu` carried 29 rows of one
/// `rdf:type` value, 2 of another, and 32 `rdfs:label` rows.
///
/// Retracting a triple once is also the correct SEMANTICS — the duplicate rows
/// are one statement, not N — so this both fixes the crash and states the
/// intent. Dedupe is linear because `Value` is only `PartialEq`; per-entity
/// fact counts are small.
pub(super) fn retraction_datums(facts: &[Fact]) -> Vec<Datum> {
    let mut datums: Vec<Datum> = Vec::with_capacity(facts.len());
    for f in facts {
        let already = datums
            .iter()
            .any(|d| d.entity == f.entity && d.attribute == f.attribute && d.value == f.value);
        if already {
            continue;
        }
        datums.push(Datum {
            entity: f.entity,
            attribute: f.attribute,
            value: f.value.clone(),
            valid_from: f.valid_from.clone(),
            valid_to: None,
            op: Op::Retract,
        });
    }
    datums
}
