use super::*;
use crate::vector::KnowledgeVectorStore;

const NOW: &str = "2026-11-02T00:00:00Z";
const OLD: &str = "2026-09-10T00:00:00Z";
const INSIDE: &str = "2026-10-15T00:00:00Z";
const EDGE: &str = "2026-10-03T00:00:00Z";

fn populate(store: &Store) {
    // Entity 2 survives pruning and would become a misleading sole neighbour.
    store
        .embed_entity(1, "old", &[1.0, 0.0], "2026-09-01T00:00:00Z")
        .unwrap();
    store.close_embedding(1, "2026-09-23T00:00:00Z").unwrap();
    store
        .embed_entity(1, "middle", &[1.0, 0.0], "2026-09-23T00:00:00Z")
        .unwrap();
    store.close_embedding(1, "2026-10-23T00:00:00Z").unwrap();
    store
        .embed_entity(1, "current", &[0.0, 1.0], "2026-10-23T00:00:00Z")
        .unwrap();
    store
        .embed_entity(2, "neighbour", &[0.9, 0.1], "2026-01-01T00:00:00Z")
        .unwrap();
}
fn unknown<T: std::fmt::Debug>(result: Result<T>) {
    let error = result.unwrap_err();
    assert!(matches!(error, Error::CannotVerify(_)), "{error}");
    assert!(error.to_string().contains("embedding history UNKNOWN"));
}

#[test]
fn pruned_history_refuses_instead_of_returning_neighbour_on_every_sqlite_path() {
    let store = Store::open_in_memory().unwrap();
    populate(&store);
    assert_eq!(
        store.vector_search(&[1.0, 0.0], 2, Some(OLD)).unwrap()[0].text,
        "old"
    );
    assert_eq!(store.prune_superseded_vectors(30, NOW, 1).unwrap(), 1);
    unknown(store.vector_search(&[1.0, 0.0], 2, Some(OLD)));
    unknown(store.vector_search_filtered(&[1.0, 0.0], 2, None, Some(OLD)));
    unknown(store.vector_search_where(&[1.0, 0.0], 2, Some(OLD), &mut |_| Ok(true)));
    unknown(store.vector_search_batch(&[&[1.0, 0.0]], 2, Some(OLD)));
    unknown(store.vector_search_scoped_sqlite(&[1.0, 0.0], &[1, 2], 2, Some(OLD)));
    // Even an empty scope must not manufacture authoritative absence.
    unknown(store.vector_search_scoped_sqlite(&[1.0, 0.0], &[], 2, Some(OLD)));
    for at in [INSIDE, EDGE, "2026-10-02T20:00:00-04:00"] {
        let matches = store.vector_search(&[1.0, 0.0], 2, Some(at)).unwrap();
        assert_eq!(matches[0].text, "middle");
    }
    assert_eq!(
        store.vector_search(&[0.0, 1.0], 2, None).unwrap()[0].text,
        "current"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn history_boundary_survives_reopen_read_only_and_disabling_or_extending_retention() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let path = path.to_str().unwrap();
    {
        let store = Store::open(path).unwrap();
        populate(&store);
        store.prune_superseded_vectors(30, NOW, 1).unwrap();
    }
    let store = Store::open(path).unwrap();
    assert_eq!(store.prune_superseded_vectors(0, NOW, 5).unwrap(), 0);
    assert_eq!(store.prune_superseded_vectors(90, NOW, 5).unwrap(), 0);
    unknown(store.vector_search(&[1.0, 0.0], 2, Some(OLD)));
    let reader = Store::open_read_only(path).unwrap();
    unknown(reader.vector_search(&[1.0, 0.0], 2, Some(OLD)));
    assert_eq!(
        reader.vector_search(&[1.0, 0.0], 2, Some(INSIDE)).unwrap()[0].text,
        "middle"
    );
}

#[test]
fn failed_prune_rolls_back_coverage_and_disabled_prune_does_not_lose_history() {
    let store = Store::open_in_memory().unwrap();
    populate(&store);
    assert_eq!(store.prune_superseded_vectors(0, NOW, 1).unwrap(), 0);
    assert_eq!(store.prune_superseded_vectors(30, NOW, 0).unwrap(), 0);
    store.conn.execute_batch("CREATE TRIGGER refuse_prune BEFORE DELETE ON vectors BEGIN SELECT RAISE(ABORT, 'fixture'); END").unwrap();
    assert!(store.prune_superseded_vectors(30, NOW, 1).is_err());
    assert_eq!(
        store.vector_search(&[1.0, 0.0], 2, Some(OLD)).unwrap()[0].text,
        "old"
    );
    let rows: i64 = store
        .conn
        .query_row("SELECT count(*) FROM vector_retention_state", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn absent_or_malformed_metadata_refuses_rather_than_guessing() {
    let store = Store::open_in_memory().unwrap();
    populate(&store);
    store.prune_superseded_vectors(30, NOW, 1).unwrap();
    unknown(store.vector_search(&[1.0, 0.0], 2, Some("not-an-instant")));
    store
        .conn
        .execute_batch("DROP TABLE vector_retention_state")
        .unwrap();
    unknown(store.vector_search(&[1.0, 0.0], 2, Some(INSIDE)));
    assert!(store.vector_search(&[0.0, 1.0], 2, None).is_ok());
}

#[cfg(feature = "mcp")]
#[test]
fn semantic_tool_returns_unknown_even_when_a_neighbour_or_empty_scope_survives() {
    let store = Store::open_in_memory().unwrap();
    populate(&store);
    store.prune_superseded_vectors(30, NOW, 1).unwrap();
    for input in [
        serde_json::json!({"embedding":[1.0,0.0],"valid_at":OLD}),
        serde_json::json!({"embedding":[1.0,0.0],"valid_at":OLD,"group_ids":["urn:absent"]}),
    ] {
        unknown(crate::mcp::tools::tool_search(&store, &input));
        unknown(crate::mcp::tools::tool_hybrid_search(&store, &input));
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn schema_upgrade_is_additive_and_repeated_open_preserves_vectors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let path = path.to_str().unwrap();
    {
        let store = Store::open(path).unwrap();
        populate(&store);
        store
            .conn
            .execute_batch("DROP TABLE vector_retention_state")
            .unwrap();
    }
    for _ in 0..2 {
        let store = Store::open(path).unwrap();
        assert_eq!(
            store.vector_search(&[1.0, 0.0], 2, Some(OLD)).unwrap()[0].text,
            "old"
        );
        let rows: i64 = store
            .conn
            .query_row("SELECT count(*) FROM vectors", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 4);
    }
}

#[test]
fn a_prune_during_filtered_scan_is_detected_before_result_delivery() {
    let store = Store::open_in_memory().unwrap();
    populate(&store);
    // The real filtered scan invokes keep after scoring, before metadata fetch.
    // Delete then: a missing best match must not become a neighbour-only result.
    let mut pruned = false;
    unknown(
        store.vector_search_where(&[1.0, 0.0], 2, Some(OLD), &mut |_| {
            if !pruned {
                pruned = true;
                store.prune_superseded_vectors(30, NOW, 1)?;
            }
            Ok(true)
        }),
    );
    assert!(pruned);
}
