//! The respace column classification: every column of every table quipu
//! creates, and whether it carries term identity. Split from
//! `store/respace.rs` for the file-size ratchet — the module docs there
//! explain why the LIVE schema is iterated and this table only consulted.
//! Public paths are unchanged (`respace` re-exports both items).

/// How a stored column relates to term identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermIdKind {
    /// Holds a term id directly. Remapped arithmetically.
    ///
    /// [`ROOT_GRAPH`](crate::schema::ROOT_GRAPH) (`0`) is exempt wherever it can appear: it is a reserved
    /// sentinel naming the default committed graph, not an interned term, and
    /// it means the same thing in every space. Shifting it would invent a graph
    /// id that no `terms` row backs.
    Id,
    /// Holds a `Value` blob. `Value::Ref` embeds a term id; every other variant
    /// is opaque payload and is left exactly as it is.
    RefBlob,
    /// Carries no term identity — remapping it would corrupt the store.
    ///
    /// Note what is deliberately here: `facts.tx` and `graphs.labels_tx` are
    /// transaction ids, `term_spaces.space` is a space number, `events.subject`
    /// and `dataset_members.graph_iri` are IRIs. Several are integers that look
    /// exactly like term ids and are not.
    None,
}

/// Every column of every table quipu creates, and whether it carries term
/// identity.
///
/// Kept in schema order (`schema::INIT_SQL`, then the `migrate_*` functions,
/// then `vector::VECTORS_SQL`) so it reads against the DDL side by side.
///
/// This is **not** the list respace iterates. Respace iterates the live
/// schema and consults this; the difference is the whole point, because a
/// column that exists in the database and not here is the failure case, and a
/// list that drives the work can never notice it.
pub const COLUMN_CLASSIFICATION: &[(&str, &str, TermIdKind)] = &[
    ("share_fluent_carriers", "share_id", TermIdKind::None),
    ("share_fluent_carriers", "manifest", TermIdKind::None),
    ("fluent_pending_configs", "id", TermIdKind::None),
    ("fluent_pending_configs", "request", TermIdKind::None),
    ("fluent_config_receipts", "g", TermIdKind::Id),
    ("fluent_config_receipts", "e", TermIdKind::Id),
    ("fluent_config_receipts", "tx", TermIdKind::None),
    ("fluent_config_receipts", "request", TermIdKind::None),
    ("fluent_config_receipts", "approval", TermIdKind::None),
    // -- schema::INIT_SQL --
    ("terms", "id", TermIdKind::Id),
    ("terms", "iri", TermIdKind::None),
    ("transactions", "id", TermIdKind::None),
    ("transactions", "timestamp", TermIdKind::None),
    ("transactions", "actor", TermIdKind::None),
    ("transactions", "source", TermIdKind::None),
    ("transaction_auth", "tx", TermIdKind::None),
    ("transaction_auth", "principal", TermIdKind::None),
    ("transaction_auth", "credential_id", TermIdKind::None),
    ("transaction_auth", "auth_class", TermIdKind::None),
    ("transaction_auth", "attested_session", TermIdKind::None),
    // Native fluent type encoding and transaction-local writer permits.
    ("fluent_type_codes", "id", TermIdKind::Id),
    ("fluent_type_codes", "value", TermIdKind::RefBlob),
    ("fluent_write_permits", "tx", TermIdKind::None),
    ("fluent_write_permits", "g", TermIdKind::Id),
    ("fluent_write_permits", "e", TermIdKind::Id),
    ("fluent_origin_receipts", "g", TermIdKind::Id),
    ("fluent_origin_receipts", "e", TermIdKind::Id),
    ("fluent_origin_receipts", "tx", TermIdKind::None),
    ("fluent_origin_receipts", "proof", TermIdKind::None),
    // Gateway identifiers, counters and JSON are not interned term IDs.
    // Respacing clears this receiver-local authority instead of remapping it.
    ("attest_gateway_grants", "id", TermIdKind::None),
    ("attest_gateway_grants", "revision", TermIdKind::None),
    ("attest_gateway_grants", "principal", TermIdKind::None),
    ("attest_gateway_grants", "credential_id", TermIdKind::None),
    ("attest_gateway_grants", "proposal_sha256", TermIdKind::None),
    ("attest_gateway_grants", "valid_from", TermIdKind::None),
    ("attest_gateway_grants", "valid_until", TermIdKind::None),
    ("attest_gateway_grants", "revoked", TermIdKind::None),
    ("attest_gateway_grants", "payload", TermIdKind::None),
    ("attest_gateway_uses", "grant_id", TermIdKind::None),
    ("attest_gateway_uses", "revision", TermIdKind::None),
    ("attest_gateway_uses", "nonce", TermIdKind::None),
    ("attest_gateway_uses", "consumed", TermIdKind::None),
    ("writer_grants", "id", TermIdKind::None),
    ("writer_grants", "revision", TermIdKind::None),
    ("writer_grants", "payload", TermIdKind::None),
    ("writer_grant_initializations", "id", TermIdKind::None),
    (
        "writer_grant_initializations",
        "route_binding",
        TermIdKind::None,
    ),
    // Master-local changeset authority and receipts contain text/JSON and tx
    // identifiers, never interned term IDs. Owned copies clear these rows.
    ("client_changeset_grants", "id", TermIdKind::None),
    ("client_changeset_grants", "revision", TermIdKind::None),
    ("client_changeset_grants", "payload", TermIdKind::None),
    (
        "client_changeset_receipts",
        "operation_id",
        TermIdKind::None,
    ),
    ("client_changeset_receipts", "receipt", TermIdKind::None),
    ("writer_graph_instances", "g", TermIdKind::Id),
    ("writer_graph_instances", "generation", TermIdKind::None),
    ("transaction_declarations", "tx", TermIdKind::None),
    ("transaction_declarations", "declarations", TermIdKind::None),
    // OWL receipts contain semantic digests and transaction IDs, never term IDs.
    ("owl_batch_receipts", "batch", TermIdKind::None),
    ("owl_batch_receipts", "digest", TermIdKind::None),
    ("owl_batch_receipts", "tx", TermIdKind::None),
    ("store_identity", "id", TermIdKind::None),
    ("store_identity", "store_id", TermIdKind::None),
    ("log_epoch", "id", TermIdKind::None),
    ("log_epoch", "epoch", TermIdKind::None),
    ("log_epoch", "minted_at", TermIdKind::None),
    ("log_epoch", "reason", TermIdKind::None),
    // Local search-default intent contains no interned term identifiers.
    ("search_default_policy", "id", TermIdKind::None),
    ("search_default_policy", "policy", TermIdKind::None),
    ("facts", "e", TermIdKind::Id),
    ("facts", "a", TermIdKind::Id),
    ("facts", "v", TermIdKind::RefBlob),
    ("facts", "g", TermIdKind::Id),
    ("search_graph_members", "g", TermIdKind::Id),
    ("search_graph_members", "e", TermIdKind::Id),
    ("facts", "tx", TermIdKind::None),
    ("facts", "valid_from", TermIdKind::None),
    ("facts", "valid_to", TermIdKind::None),
    ("facts", "op", TermIdKind::None),
    // Co-owners of a current fact (`store/claim_owners.rs`): the same term
    // columns as `facts`; tx and times are not term ids.
    ("claim_owners", "e", TermIdKind::Id),
    ("claim_owners", "a", TermIdKind::Id),
    ("claim_owners", "v", TermIdKind::RefBlob),
    ("claim_owners", "g", TermIdKind::Id),
    ("claim_owners", "tx", TermIdKind::None),
    ("claim_owners", "valid_from", TermIdKind::None),
    ("claim_owners", "valid_to", TermIdKind::None),
    ("claim_owners", "retracted_tx", TermIdKind::None),
    ("graphs", "g", TermIdKind::Id),
    ("graphs", "class", TermIdKind::None),
    ("graphs", "parent_branch", TermIdKind::Id),
    ("graphs", "created_at", TermIdKind::None),
    ("graph_creators", "g", TermIdKind::Id),
    ("graph_creators", "actor", TermIdKind::None),
    ("shapes", "name", TermIdKind::None),
    ("shapes", "turtle", TermIdKind::None),
    ("shapes", "loaded_at", TermIdKind::None),
    // C1 master-local state holds textual IRIs/JSON, hashes and tx IDs.
    ("shape_mapping_state", "mapping", TermIdKind::None),
    ("shape_mapping_state", "tx", TermIdKind::None),
    ("shape_mapping_state", "digest", TermIdKind::None),
    ("shape_mapping_state", "model", TermIdKind::None),
    ("shape_mapping_state", "operations", TermIdKind::None),
    ("shape_mapping_state", "status", TermIdKind::None),
    ("shape_mapping_state", "actor", TermIdKind::None),
    ("shape_mapping_state", "authority", TermIdKind::None),
    ("shape_mapping_state", "timestamp", TermIdKind::None),
    ("shape_mapping_state", "record", TermIdKind::None),
    ("shape_mapping_state", "valid_to", TermIdKind::None),
    ("shape_mapping_pins", "mapping", TermIdKind::None),
    ("shape_mapping_pins", "registry", TermIdKind::None),
    ("shape_mapping_pins", "name", TermIdKind::None),
    ("shape_mapping_pins", "valid_from", TermIdKind::None),
    ("shape_mapping_pins", "digest", TermIdKind::None),
    ("proposals", "id", TermIdKind::None),
    ("proposals", "kind", TermIdKind::None),
    ("proposals", "target", TermIdKind::None),
    ("proposals", "diff", TermIdKind::None),
    ("proposals", "rationale", TermIdKind::None),
    ("proposals", "proposer", TermIdKind::None),
    ("proposals", "trigger_ref", TermIdKind::None),
    ("proposals", "status", TermIdKind::None),
    ("proposals", "decided_by", TermIdKind::None),
    ("proposals", "decided_at", TermIdKind::None),
    ("proposals", "decision_note", TermIdKind::None),
    ("proposals", "created_at", TermIdKind::None),
    // The program names IRIs as strings, never as term ids (aegis-esd).
    ("proposal_migrations", "proposal_id", TermIdKind::None),
    ("proposal_migrations", "program", TermIdKind::None),
    ("ontologies", "name", TermIdKind::None),
    ("ontologies", "turtle", TermIdKind::None),
    ("ontologies", "loaded_at", TermIdKind::None),
    // `events.subject` and every id inside `events.payload` are RESOLVED IRIs,
    // not term ids — `store::events` calls `resolve_cached` before writing
    // either. Checked, because an integer-bearing JSON payload is exactly where
    // a term id would hide from this table.
    ("events", "offset", TermIdKind::None),
    ("events", "type", TermIdKind::None),
    ("events", "ts", TermIdKind::None),
    ("events", "subject", TermIdKind::None),
    ("events", "group_id", TermIdKind::None),
    ("events", "tx_id", TermIdKind::None),
    ("events", "payload", TermIdKind::None),
    // Review identifiers and payloads are text/JSON, never dictionary IDs.
    ("import_reviews", "share_id", TermIdKind::None),
    ("import_reviews", "state", TermIdKind::None),
    ("import_reviews", "first_seen", TermIdKind::None),
    ("import_reviews", "updated_at", TermIdKind::None),
    ("import_reviews", "notice_policy", TermIdKind::None),
    ("import_reviews", "payload", TermIdKind::None),
    ("consumers", "consumer_id", TermIdKind::None),
    ("consumers", "committed_offset", TermIdKind::None),
    ("consumers", "filter", TermIdKind::None),
    ("consumers", "updated_at", TermIdKind::None),
    ("subscriptions", "id", TermIdKind::None),
    ("subscriptions", "consumer_id", TermIdKind::None),
    ("subscriptions", "types", TermIdKind::None),
    ("subscriptions", "sparql_ask", TermIdKind::None),
    ("subscriptions", "mode", TermIdKind::None),
    ("subscriptions", "webhook_url", TermIdKind::None),
    ("subscriptions", "batch_size", TermIdKind::None),
    ("subscriptions", "batch_window_s", TermIdKind::None),
    ("subscriptions", "created_at", TermIdKind::None),
    ("push_deliveries", "delivery_id", TermIdKind::None),
    ("push_deliveries", "consumer_id", TermIdKind::None),
    ("push_deliveries", "sub_id", TermIdKind::None),
    ("push_deliveries", "from_offset", TermIdKind::None),
    ("push_deliveries", "to_offset", TermIdKind::None),
    ("push_deliveries", "state", TermIdKind::None),
    ("push_deliveries", "attempts", TermIdKind::None),
    ("push_deliveries", "next_attempt_at", TermIdKind::None),
    ("push_deliveries", "last_error", TermIdKind::None),
    ("push_deliveries", "updated_at", TermIdKind::None),
    ("lapse_marks", "entity", TermIdKind::None),
    ("lapse_marks", "expires_at", TermIdKind::None),
    ("lapse_marks", "fact_tx", TermIdKind::None),
    ("lapse_marks", "fact_v", TermIdKind::RefBlob),
    ("lapse_marks", "event_offset", TermIdKind::None),
    ("schema_terms", "term", TermIdKind::None),
    ("schema_terms", "kind", TermIdKind::None),
    ("schema_terms", "first_offset", TermIdKind::None),
    // Denial quarantine (GS6). IRIs and digests, never term ids — `graph` and
    // `verdict` are IRIs precisely so an entry means the same thing in any
    // space. `post_digest` IS computed over this store's term ids, so a
    // respaced copy replays its denials as "post-state differs"; that is the
    // digest being honest about a store whose ids moved, not a column respace
    // should rewrite. `base_tx` is a transaction id, like `facts.tx`.
    ("denial_quarantine", "id", TermIdKind::None),
    ("denial_quarantine", "verdict", TermIdKind::None),
    ("denial_quarantine", "attempt", TermIdKind::None),
    ("denial_quarantine", "graph", TermIdKind::None),
    ("denial_quarantine", "base_tx", TermIdKind::None),
    ("denial_quarantine", "at", TermIdKind::None),
    ("denial_quarantine", "actor", TermIdKind::None),
    ("denial_quarantine", "source", TermIdKind::None),
    ("denial_quarantine", "chain", TermIdKind::None),
    ("denial_quarantine", "gate_now", TermIdKind::None),
    ("denial_quarantine", "rules_digest", TermIdKind::None),
    ("denial_quarantine", "post_digest", TermIdKind::None),
    ("denial_quarantine", "retention", TermIdKind::None),
    ("denial_quarantine", "verifier", TermIdKind::None),
    ("denial_quarantine", "seal", TermIdKind::None),
    ("denial_quarantine", "purged_at", TermIdKind::None),
    ("quarantine_deltas", "attempt", TermIdKind::None),
    ("quarantine_deltas", "delta", TermIdKind::None),
    ("term_spaces", "space", TermIdKind::None),
    ("term_spaces", "db", TermIdKind::None),
    ("term_spaces", "local", TermIdKind::None),
    // -- Store::migrate_graph_labels (quipu #65) --
    // `trust_chain` is TEXT holding the chain's IRI, deliberately not interned,
    // precisely to stay off this surface. `labels_tx` is a transaction id.
    ("graphs", "fresh_rank", TermIdKind::None),
    ("graphs", "durability_rank", TermIdKind::None),
    ("graphs", "trust_rank", TermIdKind::None),
    ("graphs", "trust_chain", TermIdKind::None),
    ("graphs", "policy", TermIdKind::None),
    ("graphs", "labels_tx", TermIdKind::None),
    ("graphs", "labels_valid_to", TermIdKind::None),
    // Kind and lifecycle are TEXT tokens (`archive`, `frozen`), never ids.
    ("graphs", "data_kind", TermIdKind::None),
    ("graphs", "lifecycle", TermIdKind::None),
    // The frozen-pack registry: IRIs, paths and hashes as TEXT; `space` is a
    // term-SPACE number, not a term id, so nothing here carries term identity.
    ("frozen_packs", "id", TermIdKind::None),
    ("frozen_packs", "graph_iri", TermIdKind::None),
    ("frozen_packs", "alias", TermIdKind::None),
    ("frozen_packs", "path", TermIdKind::None),
    ("frozen_packs", "space", TermIdKind::None),
    ("frozen_packs", "content_hash", TermIdKind::None),
    ("frozen_packs", "frozen_at", TermIdKind::None),
    ("frozen_packs", "thawed_at", TermIdKind::None),
    // -- attach::migrate_graph_source (quipu #75) --
    // TEXT holding an attachment ALIAS, not a term id. Added by #75 — and this
    // entry exists because respace REFUSED to run until it did, one hour after
    // the gate was built, in the ordinary course of building the next issue.
    // That is the acceptance-5 mechanism working on its author.
    ("graphs", "source", TermIdKind::None),
    // -- Store::migrate_datasets (quipu #69) --
    // Members are graph IRIs, not term ids, for the same reason.
    ("datasets", "name", TermIdKind::None),
    ("datasets", "created_at", TermIdKind::None),
    ("dataset_members", "dataset", TermIdKind::None),
    ("dataset_members", "graph_iri", TermIdKind::None),
    ("dataset_members", "ord", TermIdKind::None),
    // -- Store::migrate_pendant_repos (aegis-koxp0u) --
    // Repository, pack key, snapshot and graph names are IRIs/keys stored as
    // text; members is JSON of the same; tombstones are N-Triples text. None
    // holds a term id, so a respace never touches them.
    ("pendant_repo_pointers", "repo", TermIdKind::None),
    ("pendant_repo_pointers", "slot", TermIdKind::None),
    ("pendant_repo_pointers", "snapshot", TermIdKind::None),
    ("pendant_repo_pointers", "members", TermIdKind::None),
    ("pendant_repo_pointers", "moved_at", TermIdKind::None),
    ("pendant_repo_graphs", "repo", TermIdKind::None),
    ("pendant_repo_graphs", "pack_key", TermIdKind::None),
    ("pendant_repo_graphs", "graph", TermIdKind::None),
    ("pendant_repo_graphs", "share_id", TermIdKind::None),
    ("pendant_repo_graphs", "composed_at", TermIdKind::None),
    ("pendant_repo_tombstones", "repo", TermIdKind::None),
    ("pendant_repo_tombstones", "pack_key", TermIdKind::None),
    ("pendant_repo_tombstones", "statement", TermIdKind::None),
    ("pendant_repo_tombstones", "recorded_at", TermIdKind::None),
    // -- Store::migrate_bitemporal_registries (quipu #71) --
    ("shapes", "valid_from", TermIdKind::None),
    ("shapes", "valid_to", TermIdKind::None),
    ("shapes", "tx", TermIdKind::None),
    ("shapes", "digest", TermIdKind::None),
    ("shapes", "digest_backfill_error", TermIdKind::None),
    ("ontologies", "valid_from", TermIdKind::None),
    ("ontologies", "valid_to", TermIdKind::None),
    ("ontologies", "tx", TermIdKind::None),
    ("ontologies", "digest", TermIdKind::None),
    ("ontologies", "digest_backfill_error", TermIdKind::None),
    // -- Store::migrate_query_registry (quipu #79) --
    ("queries", "name", TermIdKind::None),
    ("queries", "description", TermIdKind::None),
    ("queries", "template", TermIdKind::None),
    ("queries", "dataset", TermIdKind::None),
    ("queries", "valid_from", TermIdKind::None),
    ("queries", "valid_to", TermIdKind::None),
    ("queries", "tx", TermIdKind::None),
    ("query_params", "name", TermIdKind::None),
    ("query_params", "valid_from", TermIdKind::None),
    ("query_params", "ord", TermIdKind::None),
    ("query_params", "param", TermIdKind::None),
    ("query_params", "kind", TermIdKind::None),
    ("query_params", "required", TermIdKind::None),
    ("query_params", "default_val", TermIdKind::None),
    ("query_params", "description", TermIdKind::None),
    // -- Store::migrate_pending_share_queries (aegis-9ofqqs) --
    // A share id, the sealed queries.ttl text, a store id, a namespace and a
    // timestamp: all TEXT, none a term id.
    ("pending_share_queries", "share_id", TermIdKind::None),
    ("pending_share_queries", "member", TermIdKind::None),
    ("pending_share_queries", "store_id", TermIdKind::None),
    ("pending_share_queries", "namespace", TermIdKind::None),
    ("pending_share_queries", "replace", TermIdKind::None),
    ("pending_share_queries", "staged_at", TermIdKind::None),
    // -- Store::migrate_retraction_tx (quipu #83) --
    ("facts", "retracted_tx", TermIdKind::None),
    // -- Store::migrate_graph_events (event-push design §4) --
    // `graph` is the IRI as TEXT, like `events.subject`; never a term id.
    ("graph_events", "offset", TermIdKind::None),
    ("graph_events", "graph", TermIdKind::None),
    ("graph_events", "type", TermIdKind::None),
    ("graph_events", "ts", TermIdKind::None),
    ("graph_events", "subject", TermIdKind::None),
    ("graph_events", "group_id", TermIdKind::None),
    ("graph_events", "tx_id", TermIdKind::None),
    ("graph_events", "payload", TermIdKind::None),
    ("graph_consumers", "consumer_id", TermIdKind::None),
    ("graph_consumers", "graph", TermIdKind::None),
    ("graph_consumers", "committed_offset", TermIdKind::None),
    ("graph_consumers", "updated_at", TermIdKind::None),
    // -- Store::migrate_event_prune_floor --
    // Offsets and event-type names; no term ids.
    ("event_prune_floor", "type", TermIdKind::None),
    ("event_prune_floor", "through_offset", TermIdKind::None),
    ("event_history_floor", "id", TermIdKind::None),
    ("event_history_floor", "unknown_through", TermIdKind::None),
    // -- Store::migrate_forks (quipu-gp5) --
    // `g` is the fork graph's term id; `parent_branch` matches
    // `graphs.parent_branch` (v1 only writes ROOT `0`, the exempt sentinel).
    // `fork_tx` is a TRANSACTION id, like `facts.tx` — an integer that looks
    // exactly like a term id and is not.
    ("forks", "name", TermIdKind::None),
    ("forks", "g", TermIdKind::Id),
    ("forks", "parent_branch", TermIdKind::Id),
    ("forks", "fork_tx", TermIdKind::None),
    ("forks", "created_at", TermIdKind::None),
    ("forks", "status", TermIdKind::None),
    // -- protected Decision Deck state: text/JSON, counters and tx IDs;
    // no dictionary IDs are embedded in any of these payloads. --
    ("deck_config", "id", TermIdKind::None),
    ("deck_config", "data", TermIdKind::None),
    ("deck_config", "enabled", TermIdKind::None),
    ("deck_credentials", "id", TermIdKind::None),
    ("deck_credentials", "data", TermIdKind::None),
    ("deck_credentials", "revoked", TermIdKind::None),
    ("deck_credentials", "sign_count", TermIdKind::None),
    ("deck_requests", "id", TermIdKind::None),
    ("deck_requests", "revision", TermIdKind::None),
    ("deck_requests", "data", TermIdKind::None),
    ("deck_challenges", "nonce", TermIdKind::None),
    ("deck_challenges", "data", TermIdKind::None),
    ("deck_challenges", "consumed", TermIdKind::None),
    ("deck_receipts", "nonce", TermIdKind::None),
    ("deck_receipts", "request", TermIdKind::None),
    ("deck_receipts", "revision", TermIdKind::None),
    ("deck_receipts", "data", TermIdKind::None),
    ("deck_receipts", "tx", TermIdKind::None),
    // -- attested-write state: text/JSON, counters and tx IDs; no
    // dictionary IDs are embedded in any of these payloads. --
    ("attest_switch", "id", TermIdKind::None),
    ("attest_switch", "enabled", TermIdKind::None),
    ("attest_signers", "id", TermIdKind::None),
    ("attest_signers", "data", TermIdKind::None),
    ("attest_signers", "revoked", TermIdKind::None),
    ("attest_signers", "sign_count", TermIdKind::None),
    ("attest_graphs", "iri", TermIdKind::None),
    ("attest_challenges", "nonce", TermIdKind::None),
    ("attest_challenges", "data", TermIdKind::None),
    ("attest_challenges", "consumed", TermIdKind::None),
    ("attest_receipts", "nonce", TermIdKind::None),
    ("attest_receipts", "data", TermIdKind::None),
    ("attest_receipts", "tx", TermIdKind::None),
    // -- session attestation registry (aegis-c9c44) --
    // Server-protected identity state, deliberately outside the interned term
    // space: a session id, an agent URN, hex key material, an introducer name
    // and epoch seconds are all opaque values, and remapping any of them as a
    // term id would corrupt a credential. Nothing here references `graphs(g)`
    // or a transaction, so there is no `Id` column to miss.
    ("attestation_bindings", "session", TermIdKind::None),
    ("attestation_bindings", "agent", TermIdKind::None),
    ("attestation_bindings", "public_key", TermIdKind::None),
    ("attestation_bindings", "key_id", TermIdKind::None),
    ("attestation_bindings", "introducer", TermIdKind::None),
    ("attestation_bindings", "issued_at_epoch", TermIdKind::None),
    ("attestation_bindings", "expires_at_epoch", TermIdKind::None),
    ("attestation_bindings", "revoked", TermIdKind::None),
    ("attestation_bindings", "allow_write", TermIdKind::None),
    ("attestation_bindings", "require_v2", TermIdKind::None),
    ("attestation_nonces", "session", TermIdKind::None),
    ("attestation_nonces", "nonce", TermIdKind::None),
    ("attestation_nonces", "consumed_at_epoch", TermIdKind::None),
    // The decision is stored as its IRI text, not a term id, so nothing moves.
    ("decision_nonces", "nonce", TermIdKind::None),
    ("decision_nonces", "decision", TermIdKind::None),
    // The verdict is an IRI's text and `tx` a transaction id; neither is a term id.
    ("decision_nonces", "verdict", TermIdKind::None),
    ("decision_nonces", "tx", TermIdKind::None),
    // Trust-root amendment nonces (aegis-kzt0ql.9.4): IRIs as text, no term ids.
    ("registry_amendment_nonces", "nonce", TermIdKind::None),
    (
        "registry_amendment_nonces",
        "registration",
        TermIdKind::None,
    ),
    ("registry_amendment_nonces", "amendment", TermIdKind::None),
    ("decision_nonces", "consumed_at", TermIdKind::None),
    // -- resumable snapshot upload staging (aegis-tzhyzq) --
    // Content addresses, producer keys, metadata and raw Turtle bytes are all
    // deliberately external to the interned term-id space.
    ("snapshot_uploads", "upload_id", TermIdKind::None),
    ("snapshot_uploads", "snapshot", TermIdKind::None),
    ("snapshot_uploads", "content_hash", TermIdKind::None),
    ("snapshot_uploads", "total_parts", TermIdKind::None),
    ("snapshot_uploads", "total_bytes", TermIdKind::None),
    ("snapshot_uploads", "timestamp", TermIdKind::None),
    ("snapshot_uploads", "actor", TermIdKind::None),
    ("snapshot_uploads", "source", TermIdKind::None),
    ("snapshot_uploads", "graph", TermIdKind::None),
    ("snapshot_uploads", "created_at", TermIdKind::None),
    ("snapshot_uploads", "expires_at", TermIdKind::None),
    ("snapshot_upload_parts", "upload_id", TermIdKind::None),
    ("snapshot_upload_parts", "part_number", TermIdKind::None),
    ("snapshot_upload_parts", "part_hash", TermIdKind::None),
    ("snapshot_upload_parts", "byte_count", TermIdKind::None),
    ("snapshot_upload_parts", "payload", TermIdKind::None),
    // -- vector::VECTORS_SQL --
    // `entity_id` IS a term id: `embedding::build_entity_text` feeds it straight
    // to `Store::entity_facts`, i.e. it is a `facts.e`. Nothing in #74's scope,
    // its acceptance amendment, or any comment in the store named this column —
    // it was found by enumerating the schema, which is the argument for
    // enumerating the schema.
    ("vectors", "entity_id", TermIdKind::Id),
    ("vectors", "text", TermIdKind::None),
    ("vectors", "embedding", TermIdKind::None),
    ("vectors", "valid_from", TermIdKind::None),
    ("vectors", "valid_to", TermIdKind::None),
    ("vector_cache_state", "id", TermIdKind::None),
    ("vector_cache_state", "epoch", TermIdKind::None),
    ("vector_cache_state", "high_water", TermIdKind::None),
    // Singleton key and Julian-day coverage boundary, neither a term ID.
    ("vector_retention_state", "id", TermIdKind::None),
    (
        "vector_retention_state",
        "retained_from_jd",
        TermIdKind::None,
    ),
];
