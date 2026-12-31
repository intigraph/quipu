//! Which store tables a reconstruction share carries, and which it must not.
//!
//! The contract is `docs/design/standard-share-artifact.md`, section
//! "Reconstruction completeness" (aegis-9f899e): a share is lossless with
//! respect to a set it DECLARES, rather than lossless full stop.
//!
//! The declaration lives here, in code, for the reason the doc gives — for the
//! [`Disposition::Excluded`] group it is a security boundary, not a convenience,
//! and a boundary that exists only in prose is one a later contributor
//! "completes".

/// Forward-compatible receiver review schema contract.
///
/// This release recognizes upgraded stores without creating review state on
/// startup. The lifecycle writer can execute this contract when activated.
pub const IMPORT_REVIEW_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS import_reviews (
    share_id TEXT PRIMARY KEY,
    state TEXT NOT NULL,
    first_seen TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    notice_policy TEXT,
    payload TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_import_reviews_pending ON import_reviews(state, first_seen);
"#;

/// What a reconstruction does with one store table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// Serialized into the share and restored verbatim.
    Content,
    /// Not serialized; rebuilt on unpack from a pinned, declared recipe.
    Regenerated,
    /// The change feed. Serialized; reader POSITION is not.
    Log,
    /// Never carried. See [`DECLARED`] for the reason on each one.
    Excluded,
}

/// Every table a live store may hold, and what a reconstruction does with it.
///
/// Kept in one list rather than split per disposition so that adding a table
/// forces a choice to be made in one place, in front of the reasons.
pub const DECLARED: &[(&str, Disposition)] = &[
    // Local OWL resume/commit reconciliation belongs to this store generation;
    // importing it would authorize a foreign scratch cursor to skip assertions.
    // Receiver attempts are local execution authority, bound to this store/epoch.
    // A portable reconstruction must not import tickets or completion claims;
    // missing local evidence stays UNKNOWN, never permission to replay.
    ("knot_attempts", Disposition::Excluded),
    // Routed-update tickets and completion receipts are receiver-local
    // authority, bound to this store/epoch, just like knot attempts.
    ("update_attempts", Disposition::Excluded),
    ("owl_batch_receipts", Disposition::Excluded),
    ("owl_page_job", Disposition::Excluded),
    ("owl_page_queue", Disposition::Excluded),
    ("owl_page_all", Disposition::Excluded),
    // Host-local ownership enrollment is a fence, never portable authority.
    // Reconstructing it on another store would import an enrollment decision.
    ("ownership_handoff_enrollment", Disposition::Excluded),
    // Participant-commit journals and intents (aegis-n0wc.5) are this file's
    // local decision and fence state, bound to its store/epoch. Importing them
    // would forge a COMMIT/PUBLISHED decision or a fence for another store.
    ("participant_journal", Disposition::Excluded),
    ("participant_intents", Disposition::Excluded),
    // Offline set preparation pins this physical candidate file and epoch.
    // A reconstruction cannot inherit its recovery or admission evidence.
    ("graph_set_prepare", Disposition::Excluded),
    ("graph_set_prepare_chunks", Disposition::Excluded),
    ("dependency_pins", Disposition::Excluded),
    // Slice B: subclass-axiom pins are dependency pins for sh:class; the audit
    // rows are this participant's own post-commit judgement records.
    ("subclass_pins", Disposition::Excluded),
    ("participant_audit", Disposition::Excluded),
    // -- content ------------------------------------------------------------
    // `facts` is the WHOLE row — g, tx, valid_from, valid_to, op, retracted_tx —
    // not the (e,a,v) projection a current-facts export emits. That projection
    // is the entire gap 9f899e exists to close.
    ("facts", Disposition::Content),
    // Co-owners of current facts carry ownership and its audit, like `facts`.
    ("claim_owners", Disposition::Content),
    ("transactions", Disposition::Content),
    // Untrusted caller declarations are historical content, like actor/source.
    // Retaining them does not authenticate a transaction: the receiver's local
    // credential evidence in `transaction_auth` is explicitly excluded below.
    ("transaction_declarations", Disposition::Content),
    ("terms", Disposition::Content),
    ("graphs", Disposition::Content),
    // Original caller-declared creator provenance survives event retention.
    // Historical content, never receiver-local authentication or write authority.
    ("graph_creators", Disposition::Content),
    ("shapes", Disposition::Content),
    ("ontologies", Disposition::Content),
    ("queries", Disposition::Content),
    ("query_params", Disposition::Content),
    // The stored queries of a staged import, waiting on `import promote`
    // (aegis-9ofqqs). The staged graph they belong to travels as `graphs` +
    // `facts`, so the copy can promote it; dropping these would make that
    // promotion silently lose the share's queries.
    ("pending_share_queries", Disposition::Content),
    // Verified ancillary evidence is content, not receiver authority. Full-store
    // reconstruction preserves exact bytes; ordinary graph shares carry only
    // an explicitly selected carrier and never apply these mappings.
    ("share_alignment_members", Disposition::Content),
    // Pending opaque proofs are content, never receiver-local authority.
    ("share_fluent_carriers", Disposition::Content),
    ("fluent_pending_configs", Disposition::Content),
    // Verified authoring and compiled contract bytes are inert content, not
    // receiver authorization; reconstruct them together without reinterpreting.
    ("share_competency_members", Disposition::Content),
    ("datasets", Disposition::Content),
    ("dataset_members", Disposition::Content),
    // Pendant autoload repository state (aegis-koxp0u) travels with the datasets
    // it describes. Restored without it, a store would hold CURRENT/previous
    // datasets that no pointer owns, and its next commit would start over: the
    // local tombstones lost, every retracted statement back in CURRENT.
    ("pendant_repo_pointers", Disposition::Content),
    ("pendant_repo_graphs", Disposition::Content),
    ("pendant_repo_tombstones", Disposition::Content),
    ("forks", Disposition::Content),
    ("proposals", Disposition::Content),
    // The migration program a proposal carries (aegis-esd), keyed by proposal.
    ("proposal_migrations", Disposition::Content),
    ("term_spaces", Disposition::Content),
    ("schema_terms", Disposition::Content),
    // Fired-expiry marks travel with the events they suppress repeats of.
    ("lapse_marks", Disposition::Content),
    ("store_identity", Disposition::Content),
    // Whole-store reconstruction retains its explicit search-default intent.
    // RDF share imports carry facts, not this local policy, and preserve the
    // receiver's choice. This is retrieval configuration, not authorization.
    ("search_default_policy", Disposition::Content),
    // Digests of refused attempts, keyed by the verdicts they back (GS6). Hashes
    // and ids only — no refused content — and they are what lets a restored
    // copy still re-derive a denial from a presented delta, so they travel with
    // the verdict facts they belong to. A hash of low-entropy content can be
    // confirmed by guessing; that is the same exposure the verdict's own
    // evidence hash already has, not a new one.
    ("denial_quarantine", Disposition::Content),
    // -- regenerated --------------------------------------------------------
    // ~2.2 GB of floats at homelab scale, which rules out text. The pinned
    // embedding model and config are part of the declared set precisely because
    // regeneration is only reconstruction if the recipe travels.
    ("vectors", Disposition::Regenerated),
    // Optional current-vector mirror, rebuilt from authoritative vectors when
    // installed; its rows and maintenance triggers are never portable content.
    ("vectors_current", Disposition::Regenerated),
    ("named_search_entities", Disposition::Regenerated),
    // Derived ROOT fact text. Rebuild with the pinned FTS5 projection and
    // bounded search-index backfill, never carry SQLite physical rowids.
    ("lexical_fts", Disposition::Regenerated),
    ("entity_lexical_documents", Disposition::Regenerated),
    ("lexical_fts_data", Disposition::Regenerated),
    ("lexical_fts_idx", Disposition::Regenerated),
    ("lexical_fts_content", Disposition::Regenerated),
    ("lexical_fts_docsize", Disposition::Regenerated),
    ("lexical_fts_config", Disposition::Regenerated),
    // Current-state projections (aegis-tg5 F2): the installed definitions, plus
    // one `qp_proj_<name>` table each, whose names come from config and so are
    // not listed here. Both are derived from `facts` and rebuilt by the install
    // at server startup from `[[quipu.projections]]`; never carried.
    ("projection_defs", Disposition::Regenerated),
    // -- log ----------------------------------------------------------------
    ("events", Disposition::Log),
    // Named-graph events (event-push design §4), the same kind of log.
    ("graph_events", Disposition::Log),
    // What retention deleted from `events`. Carried with the log so the copy
    // never reports history complete that the source had already pruned.
    ("event_prune_floor", Disposition::Content),
    ("event_history_floor", Disposition::Content),
    // -- excluded -----------------------------------------------------------
    // Mutation epochs and physical rowid high-water marks invalidate this
    // database's derived vector cache, never portable content or authority.
    ("vector_cache_state", Disposition::Excluded),
    // Projection validity counters are evidence about THIS store's writes.
    // Carrying them would let a reconstruction reissue a source store's tokens;
    // the projection install reseeds them under a fresh epoch instead.
    ("projection_versions", Disposition::Excluded),
    // Local graph membership is rebuilt from facts on the next writer open.
    ("search_graph_members", Disposition::Excluded),
    // Coverage of THIS store's pruned embedding history. Reconstruction
    // regenerates vectors, so it must not inherit a foreign pruning boundary.
    ("vector_retention_state", Disposition::Excluded),
    // A TRUST REGISTRY. Carrying it would undo aegis-tadzdf by the back door:
    // `share_attestation.rs` refuses to let a bundle register its own producer
    // key at the front door ("quipu never self-registers"), and a share that
    // restored this table would grant exactly that, arriving labelled as
    // completeness rather than as an attestation.
    ("attestation_bindings", Disposition::Excluded),
    // Local evidence of possession of THIS server's credential. A foreign pack
    // must never install such claims as locally authenticated transactions.
    // Historical actor/source remain content, independently of this evidence.
    ("transaction_auth", Disposition::Excluded),
    // Native fluent guard metadata belongs to the receiving store. Rebuild
    // the type-code cache from its own canonical terms on open; a foreign
    // cache must never define which types its immutability guard protects.
    ("fluent_type_codes", Disposition::Excluded),
    // Exact native-record write authority exists only inside one transaction.
    // No reconstruction may install a producer's temporary append permits.
    ("fluent_write_permits", Disposition::Excluded),
    // Admission evidence is receiver-local; foreign receipts never grant writes.
    ("fluent_origin_receipts", Disposition::Excluded),
    ("fluent_config_receipts", Disposition::Excluded),
    // Local owner authority and registry-instance pins are never imported.
    ("writer_grants", Disposition::Excluded),
    ("writer_grant_initializations", Disposition::Excluded),
    ("writer_graph_instances", Disposition::Excluded),
    // Owner-issued changeset authority never travels in a share. Receipts bind
    // acceptance to this master lineage; importing one cannot admit a retry.
    ("client_changeset_grants", Disposition::Excluded),
    ("client_changeset_receipts", Disposition::Excluded),
    // Master-local lifecycle admission/receipt state. A foreign pack carries
    // mapping and audit RDF as content, but cannot authorize changes by
    // installing a protected writer's execution cache. Missing cache with an
    // existing mapping identity refuses new admission rather than overwriting.
    ("shape_mapping_state", Disposition::Excluded),
    ("shape_mapping_pins", Disposition::Excluded),
    // REPLAY STATE, and wrong in BOTH directions: carry spent nonces and a
    // legitimate re-import is refused as a replay; omit them silently and a
    // replay the origin had already spent is accepted on the copy. Excluding it
    // visibly is the only honest option.
    ("attestation_nonces", Disposition::Excluded),
    // Gateway proposal authority, its open challenges and its one commit belong
    // only to this native store, alongside the signed challenge's replay state.
    ("attest_gateway_grants", Disposition::Excluded),
    ("attest_gateway_uses", Disposition::Excluded),
    // The change log's epoch names ONE copy's history. A reconstruction is a
    // different copy, so it must not inherit the epoch: excluded, the restored
    // store mints its own on first open, and a follower holding a cursor into
    // the original sees the epoch change and re-bootstraps (local-sync-mode §5).
    ("log_epoch", Disposition::Excluded),
    // Migration restart coordinates and generations belong to this copy's
    // change-feed history. Reconstruction mints a new epoch and bootstraps
    // readers; it must not import another copy's migration cursor fences.
    ("member_migration_boundaries", Disposition::Excluded),
    // Local sticky authority must not travel as a restored placement grant.
    ("ownership_enforcement", Disposition::Excluded),
    // Mini-Quipu fork registry entries pin base cuts (store_id, log_epoch,
    // local_tx) of THIS home copy. A reconstruction mints its own identity and
    // epoch, so a carried entry would name a cut the copy never had and claim
    // forks it never issued. The mini marker is bound to the same identity:
    // a reconstruction is a new copy and must be re-forked, not inherit it.
    ("mini_quipu_forks", Disposition::Excluded),
    ("mini_quipu_marker", Disposition::Excluded),
    // A mini-Quipu file's own identity (fresh store_id + the registry entry it
    // was materialized from) and its read-only reference set. A share is a new
    // copy: carrying the identity would let it pass as that mini-Quipu, and
    // the reference set is meaningless without the identity it belongs to.
    ("mini_quipu_identity", Disposition::Excluded),
    ("mini_quipu_references", Disposition::Excluded),
    // Unbound proposal identity and writable graph boundaries belong to this
    // mini's fresh store identity. A reconstructed share is a different copy
    // and must not inherit proposal lifecycle authority or local write scope.
    ("mini_quipu_unbound", Disposition::Excluded),
    ("mini_quipu_proposal_graphs", Disposition::Excluded),
    // The home's merge-back receipts (R7 retry: merge id -> original tx ids),
    // keyed to registry entries that are themselves Excluded. A reconstruction
    // has new tx ids and no registry; importing a receipt must never answer a
    // retry as already-applied.
    ("mini_quipu_merges", Disposition::Excluded),
    // Writer fences bind one mini-Quipu identity and its exact local head;
    // retirement receipts bind that fork to THIS home's registry and merge ids.
    // A reconstructed copy has neither lineage, so it must not inherit a fence
    // or claim a retirement against foreign registry/transaction identities.
    ("mini_quipu_fence", Disposition::Excluded),
    ("mini_quipu_retirements", Disposition::Excluded),
    // Archive receipts prove promotion of one registered fork's frozen head.
    // A reconstructed store cannot claim that promotion.
    ("mini_quipu_promotions", Disposition::Excluded),
    // Refresh intents and writer fences bind the home registry and mini cut;
    // clean-head receipts identify local transactions in that same lineage.
    // A reconstruction must re-fork, not inherit recovery authority or heads
    // from a different home/mini identity and transaction history.
    ("mini_refresh_intents", Disposition::Excluded),
    ("mini_refresh_fence", Disposition::Excluded),
    ("mini_refresh_heads", Disposition::Excluded),
    // Owner-local lifecycle evidence and leases bind this registry lineage.
    // Reconstructed shares have a new identity and must not inherit them.
    ("mini_materializations", Disposition::Excluded),
    ("mini_recovery_holds", Disposition::Excluded),
    ("mini_recovery_leases", Disposition::Excluded),
    ("mini_registration_receipts", Disposition::Excluded),
    // A replica's cursor into ONE source's history (the shared applier,
    // aegis-s24.2). A share of the replica is a different copy with no cursor
    // of its own: carrying it would let the copy splice a feed it never
    // bootstrapped from. Excluded, like the epoch it is bound to.
    ("replica_progress", Disposition::Excluded),
    // Consumer-local retention scope for the binding's exact SQLite snapshot.
    // Portable shares reconstruct content, not a replica image/cursor; carrying
    // this label would import a different consumer's retention binding.
    ("binding_replica_scope", Disposition::Excluded),
    // A receiver's pinned bootstrap descriptor admits exactly its own source,
    // key and manifest. Copying it would admit a different reconstruction as
    // that receiver without independently establishing its trust contract.
    ("replica_bootstrap_admission", Disposition::Excluded),
    // Source-local logical replication generation and delivery journal. A
    // reconstruction has its own epoch and must explicitly initialize a new
    // journal; inheriting these would claim continuity with another source.
    ("store_replication_state", Disposition::Excluded),
    ("store_replication_changes", Disposition::Excluded),
    // The digests of the transactions that cursor applied, kept to tell an
    // exact redelivery from a changed one. They belong to the same cursor and
    // mean nothing without it: excluded with it.
    ("replica_applied_tx", Disposition::Excluded),
    // Why that cursor stopped (a history that disagreed with its source). It
    // belongs to the same replica and cursor: excluded with them.
    ("replica_stop", Disposition::Excluded),
    // The source-signed coverage watermark that cursor verified on the
    // replication stream. A claim about the same cursor: excluded with it.
    ("replica_coverage", Disposition::Excluded),
    // When the source committed the transaction at that watermark, the
    // proof behind the replica's staleness bound. The same cursor's claim:
    // excluded with it.
    ("replica_coverage_time", Disposition::Excluded),
    // The source, key and scope this replica's cursor was started against, so
    // a changed binding forces a rebuild. The same cursor's state: excluded
    // with it.
    ("replica_subscription", Disposition::Excluded),
    // Which source transaction each local transaction of the replica holds:
    // the same cursor's numbering, excluded with it.
    ("replica_tx_map", Disposition::Excluded),
    // Source lineages whose log ended while the replica followed them, so a
    // relay ends its children's sessions too. The same cursor's state:
    // excluded with it.
    ("replica_source_end", Disposition::Excluded),
    // When the follower's bootstrap first reached its primary's watermark on
    // that cursor's lineage, which makes it ready to serve reads (aegis-tnh).
    // A copy has not bootstrapped anything: excluded with the cursor.
    ("follow_caught_up", Disposition::Excluded),
    // That this replica was filled from a verified backup, and from which one.
    // The same cursor's state: excluded with it.
    ("replica_backup_start", Disposition::Excluded),
    // The HA profile's complete-cut pin and halt state qualify THIS replica's
    // cursor. A reconstructed copy has not completed that bootstrap: never
    // carry the marker as authority to serve eligible reads on the copy.
    ("ha_read_cut", Disposition::Excluded),
    // Spent SEALED-DECISION nonces (aegis-kzt0ql.9.3). Same replay reasoning as
    // attestation_nonces: carried, a legitimate re-attestation on the copy is
    // refused; omitted silently, a spent one is accepted again.
    ("decision_nonces", Disposition::Excluded),
    ("registry_amendment_nonces", Disposition::Excluded),
    // Decision Deck operator scope, enrolled keys, authoritative requests,
    // one-use challenge state and local admission witnesses. A share may
    // carry the projected historical graph facts, never authority to enroll,
    // curate or admit actions on the receiving store. File backups are a
    // separate trusted operation and retain these tables verbatim.
    ("deck_config", Disposition::Excluded),
    ("deck_credentials", Disposition::Excluded),
    ("deck_requests", Disposition::Excluded),
    ("deck_challenges", Disposition::Excluded),
    ("deck_receipts", Disposition::Excluded),
    // Attested-write switch, enrolled signers, attested-only graph list,
    // one-use challenges and admission receipts. A share may carry the written
    // facts and their provenance, never the authority to enroll, protect a
    // graph or admit a write on the receiving store.
    ("attest_switch", Disposition::Excluded),
    ("attest_signers", Disposition::Excluded),
    ("attest_graphs", Disposition::Excluded),
    ("attest_challenges", Disposition::Excluded),
    ("attest_receipts", Disposition::Excluded),
    // A READER's cursor. Restoring it resumes someone else's position.
    ("consumers", Disposition::Excluded),
    // The same, for named-graph event readers.
    ("graph_consumers", Disposition::Excluded),
    // Receiver-local review decisions and notice routes. A foreign pack must
    // not install its producer's review position or silence local notices.
    ("import_reviews", Disposition::Excluded),
    // Local derived-index cursor/highwater. A reconstructed store has its
    // own fact rowids and must start a new bounded backfill.
    ("lexical_progress", Disposition::Excluded),
    // Optional substring candidates are local derived acceleration, never RDF
    // content or an activation instruction. Physical rowids/cursors do not
    // survive reconstruction; receivers explicitly initialize and backfill.
    ("substring_progress", Disposition::Excluded),
    ("substring_facts", Disposition::Excluded),
    ("substring_fts", Disposition::Excluded),
    ("substring_fts_data", Disposition::Excluded),
    ("substring_fts_idx", Disposition::Excluded),
    ("substring_fts_content", Disposition::Excluded),
    ("substring_fts_docsize", Disposition::Excluded),
    ("substring_fts_config", Disposition::Excluded),
    // Webhook URLs. Restoring them aims a new store at another store's endpoints.
    ("subscriptions", Disposition::Excluded),
    // Delivery outbox for those subscriptions; local to this store's cursors.
    ("push_deliveries", Disposition::Excluded),
    // `path` is a producer-local filesystem path; restored verbatim it points at
    // files that do not exist on the consumer.
    ("frozen_packs", Disposition::Excluded),
    // In-flight multipart transfer scaffolding, meaningless off its own host.
    ("snapshot_uploads", Disposition::Excluded),
    ("snapshot_upload_parts", Disposition::Excluded),
    // THIS STORE's record of which packs IT loaded — `repository`,
    // `repository_sha`, `loaded_at`. Restored onto a consumer it asserts that
    // store loaded packs it never loaded, which is `consumers` and
    // `frozen_packs` again: someone else's local position, replayed as fact.
    //
    // It is also the table this audit was BLIND to until 2026-09-11, and the
    // reason is worth keeping next to the entry: `pack_loads` is created
    // LAZILY, by the unpack path (`pack_load.rs`), never by schema init. Every
    // fixture built with `Store::open_in_memory()` therefore has 24 tables and
    // no `pack_loads`, so the live-schema audit below could not see it, while
    // any store that has ever loaded a pack has 25. Measured: fresh store 24 /
    // no pack_loads; after one `quipu unpack`, 25 / present.
    ("pack_loads", Disposition::Excluded),
    // THE REFUSED CONTENT ITSELF. GS2 keeps a denied write out of the governed
    // graph; a pack carrying this table would hand that content to whoever
    // restores it, in a store that never refused anything. Sealed deltas stay
    // on the store that refused them — a restored copy can still re-derive a
    // denial, but only from a delta someone presents against the digest.
    ("quarantine_deltas", Disposition::Excluded),
];

/// What a reconstruction does with `table`, or `None` if it is undeclared.
///
/// `None` is the finding the audit test exists to surface: a table nobody has
/// classified is one a reconstruction silently drops.
#[must_use]
pub fn disposition(table: &str) -> Option<Disposition> {
    DECLARED
        .iter()
        .find(|(name, _)| *name == table)
        .map(|(_, d)| *d)
}

/// Table names carried into the share, in declaration order.
#[must_use]
pub fn carried() -> Vec<&'static str> {
    DECLARED
        .iter()
        .filter(|(_, d)| matches!(d, Disposition::Content | Disposition::Log))
        .map(|(name, _)| *name)
        .collect()
}

#[cfg(test)]
#[path = "share_completeness_tests.rs"]
mod tests;
