//! The ROOT visibility probe that a ROOT semantic search runs per candidate.
use crate::Store;

fn fact(store: &Store, entity: i64, graph: i64) {
    store
        .conn
        .execute(
            "INSERT OR IGNORE INTO transactions(id, timestamp) VALUES (?1 + 1000, '2026-01-01')",
            [graph],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO facts(e, a, v, g, tx, valid_from) VALUES (?1, ?1, 'v', ?2, ?2 + 1000, '2026-01-01')",
            rusqlite::params![entity, graph],
        )
        .unwrap();
}

#[test]
fn root_facts_win_and_named_facts_decide_without_an_origin_table() {
    let store = Store::open_in_memory().unwrap();
    let graph = store.intern("urn:g:named").unwrap();
    let [root, named, both, bare] = ["urn:e:root", "urn:e:named", "urn:e:both", "urn:e:bare"]
        .map(|iri| store.intern(iri).unwrap());
    fact(&store, root, 0);
    fact(&store, named, graph);
    fact(&store, both, graph);
    fact(&store, both, 0);
    assert!(!store.entity_is_named_graph_only(root).unwrap());
    assert!(store.entity_is_named_graph_only(named).unwrap());
    assert!(!store.entity_is_named_graph_only(both).unwrap());
    assert!(!store.entity_is_named_graph_only(bare).unwrap());
}

#[test]
fn a_recorded_origin_outlives_fact_cleanup_but_not_a_root_fact() {
    let store = Store::open_in_memory().unwrap();
    let graph = store.intern("urn:g:named").unwrap();
    let [kept, promoted] = ["urn:e:kept", "urn:e:promoted"].map(|iri| store.intern(iri).unwrap());
    // Probed before the origin table exists, then again after it is created.
    assert!(!store.entity_is_named_graph_only(kept).unwrap());
    fact(&store, kept, graph);
    fact(&store, promoted, graph);
    store.mark_named_search_embedding(kept).unwrap();
    store.mark_named_search_embedding(promoted).unwrap();
    store.conn.execute("DELETE FROM facts", []).unwrap();
    assert!(store.entity_is_named_graph_only(kept).unwrap());
    fact(&store, promoted, 0);
    assert!(!store.entity_is_named_graph_only(promoted).unwrap());
}
