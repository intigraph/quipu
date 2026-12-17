use super::*;

#[test]
fn shared_rank_matches_independent_eager_hits_and_rejects_changed_snapshot() {
    let (_dir, writer) = fixture();
    let path = writer.conn.path().unwrap();
    let graph = GraphScope::parse_keyword(&writer, &json!({"graph":"urn:memory:directives"}))
        .unwrap()
        .ids[0];
    assert_ne!(graph, 0);
    let ids = [0, graph];
    let batch = crate::lexical::shared::Batch::start(path, &ids).unwrap();
    let read = |store: &Store, g, limit| {
        let hits = store
            .keyword_search_hits_in_graphs("dinosaur names", limit, None, None, &[g])
            .unwrap();
        assert!(!hits.is_empty());
        hits.into_iter()
            .map(|h| (h.matched.score.to_bits(), format!("{h:?}")))
            .collect::<Vec<_>>()
    };
    for g in ids {
        let mut reader = Store::open_read_only(path).unwrap();
        let snapshot = reader.conn.unchecked_transaction().unwrap();
        reader.latest_tx_id().unwrap();
        let attached = batch.attach(&reader).unwrap();
        if g != 0 {
            assert_eq!(read(&reader, g, 2), read(&writer, g, 2));
        }
        assert_eq!(read(&reader, g, 1), read(&writer, g, 1));
        drop(attached);
        assert!(reader.rank_batch.borrow().is_none());
        snapshot.rollback().unwrap();
    }
    writer.intern("urn:test:after").unwrap();
    let fresh = Store::open_read_only(path).unwrap();
    let _snapshot = fresh.conn.unchecked_transaction().unwrap();
    fresh.latest_tx_id().unwrap();
    assert!(batch.attach(&fresh).is_none());
}

#[test]
fn four_graph_rank_opens_one_cursor() {
    use crate::lexical::shared::counts;
    let (_dir, mut store) = fixture();
    for graph in ["urn:graph:a", "urn:graph:b"] {
        add(&mut store, Some(graph), graph, "dinosaur names");
    }
    while !store.backfill_lexical_batch(100).unwrap().complete {}
    let request = json!({"graphs":[ROOT,"urn:memory:directives","urn:graph:a","urn:graph:b"],"mode":"hybrid","query":"dinosaur names","embedding":[1.0,0.0],"limit":1});
    let path = store.conn.path().unwrap();
    counts::reset(path);
    let response = crate::tool_search(&store, &request).unwrap();
    assert_eq!(response["search_scope"]["partial"], false, "{response}");
    assert_eq!(counts::finish(path), [0, 1]);
}
