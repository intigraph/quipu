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
    let batch = crate::lexical::shared::Batches::start(path, &ids).unwrap();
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
        let reader = Store::open_read_only(path).unwrap();
        let version = batch.version().unwrap();
        let snapshot = reader.conn.unchecked_transaction().unwrap();
        reader.latest_tx_id().unwrap();
        let attached = batch.attach(&reader, version).unwrap();
        if g != 0 {
            assert_eq!(read(&reader, g, 2), read(&writer, g, 2));
        }
        assert_eq!(read(&reader, g, 1), read(&writer, g, 1));
        drop(attached);
        assert!(reader.rank_batch.borrow().is_none());
        snapshot.rollback().unwrap();
    }
    let version = batch.version().unwrap();
    writer.intern("urn:test:after").unwrap();
    let fresh = Store::open_read_only(path).unwrap();
    let _snapshot = fresh.conn.unchecked_transaction().unwrap();
    fresh.latest_tx_id().unwrap();
    assert!(batch.attach(&fresh, version).is_none());
    use crate::search_outcome::{
        Operation,
        observation::{Call, Surface},
    };
    let call = Call::new(Surface::Http, Operation::Search);
    call.scope(|| crate::metrics::search_phases::run(true, || read(&fresh, graph, 1)));
    assert_eq!(call.keyword_path(), "fts_independent");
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
    use crate::search_outcome::{
        Operation,
        observation::{Call, Surface},
    };
    let call = Call::new(Surface::Http, Operation::Search);
    let response = call
        .scope(|| crate::metrics::search_phases::run(true, || crate::tool_search(&store, &request)))
        .unwrap();
    assert_eq!(call.keyword_path(), "fts_shared");
    assert_eq!(response["search_scope"]["partial"], false, "{response}");
    assert_eq!(counts::finish(path), [0, 1]);
}

#[test]
fn concurrent_readers_keep_ties_and_empty_buckets_separate() {
    use crate::lexical::shared::{Batches, counts};
    let (_dir, mut writer) = fixture();
    for n in (0..8).rev() {
        for graph in [None, Some("urn:memory:directives")] {
            add(&mut writer, graph, &format!("urn:tie:{n}"), "needle");
        }
    }
    add(&mut writer, Some("urn:empty"), "urn:other", "unrelated");
    while !writer.backfill_lexical_batch(100).unwrap().complete {}
    let path = writer.conn.path().unwrap();
    let ids = GraphScope::parse_keyword(
        &writer,
        &json!({"graphs":[ROOT,"urn:memory:directives","urn:empty"]}),
    )
    .unwrap()
    .ids;
    assert_eq!(ids.len(), 3);
    let read = |store: &Store, id| {
        store
            .keyword_search_hits_in_graphs("needle", 3, None, None, &[id])
            .unwrap()
            .into_iter()
            .map(|h| (h.matched.score.to_bits(), format!("{h:?}")))
            .collect::<Vec<_>>()
    };
    let expected = ids.iter().map(|&id| read(&writer, id)).collect::<Vec<_>>();
    assert_eq!(expected.iter().filter(|v| v.len() == 3).count(), 2);
    let batch = Batches::start(path, &ids).unwrap();
    counts::reset(path);
    std::thread::scope(|threads| {
        for (&id, want) in ids.iter().zip(expected) {
            let batch = batch.clone();
            threads.spawn(move || {
                let _deadline = crate::time::set_request_deadline(Some(
                    crate::time::Deadline::after_millis(30000),
                ));
                let reader = Store::open_read_only(path).unwrap();
                let version = batch.version().unwrap();
                let _snapshot = reader.conn.unchecked_transaction().unwrap();
                reader.latest_tx_id().unwrap();
                let _attached = batch.attach(&reader, version).unwrap();
                assert_eq!(read(&reader, id), want);
                assert!(reader.conn.prepare("SELECT rank_active(0)").is_err());
            });
        }
    });
    assert_eq!(counts::finish(path), [0, 1]);
}

#[test]
fn scoped_or_historical_reads_do_not_consume_a_shared_result() {
    use crate::lexical::shared::{Batches, counts};
    let (_dir, writer) = fixture();
    let path = writer.conn.path().unwrap();
    let id = GraphScope::parse_keyword(&writer, &json!({"graph":"urn:memory:directives"}))
        .unwrap()
        .ids[0];
    let batch = Batches::start(path, &[0, id]).unwrap();
    let reader = Store::open_read_only(path).unwrap();
    let version = batch.version().unwrap();
    assert!(batch.attach(&reader, version).is_none());
    let _snapshot = reader.conn.unchecked_transaction().unwrap();
    reader.latest_tx_id().unwrap();
    let _attached = batch.attach(&reader, version).unwrap();
    counts::reset(path);
    let query = "dinosaur names";
    reader.keyword_search_hits(query, 10, None, None).unwrap();
    let empty = std::collections::HashSet::new();
    assert!(
        reader
            .keyword_search_hits_in_graphs(query, 10, None, Some(&empty), &[id])
            .unwrap()
            .is_empty()
    );
    reader
        .keyword_search_hits_in_graphs(query, 10, Some(AT), None, &[id])
        .unwrap();
    reader
        .keyword_search_request((query, Some(&["title".to_string()])), 10, None, None, &[id])
        .unwrap();
    assert!(
        !reader
            .keyword_search_hits_in_graphs(query, 10, None, None, &[id])
            .unwrap()
            .is_empty()
    );
    assert_eq!(counts::finish(path), [3, 1]);
}

#[test]
fn shared_winners_keep_signed_documents_and_literal_evidence() {
    use crate::lexical::shared::{Batches, counts};
    let (_dir, mut writer) = fixture();
    let graph = GraphScope::parse_keyword(&writer, &json!({"graph":"urn:memory:directives"}))
        .unwrap()
        .ids[0];
    let data = r#"
        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
        <urn:literal> rdfs:label "fossil sample"@en, "fossil sample"@fr .
        <urn:long> rdfs:comment "a long account of fossil discoveries in the valley" .
    "#;
    crate::rdf::ingest_rdf_to_graph(
        &mut writer,
        data.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        AT,
        None,
        None,
        graph,
    )
    .unwrap();
    add(&mut writer, None, "urn:canonical", "fossil fossil");
    while !writer.backfill_lexical_batch(100).unwrap().complete {}
    let entity = writer.lookup("urn:canonical").unwrap().unwrap();
    writer.refresh_entity_lexical(entity, false).unwrap();
    assert!(writer.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM lexical_fts WHERE lexical_fts MATCH 'fossil' AND rowid<0)",
        [], |r| r.get::<_, bool>(0)).unwrap());
    let read = |store: &Store, id| {
        store
            .keyword_search_hits_in_graphs("fossil", 5, None, None, &[id])
            .unwrap()
    };
    let root = read(&writer, 0);
    let named = read(&writer, graph);
    assert_eq!(root.len(), 1);
    assert_eq!(named.len(), 2);
    assert!(named.iter().any(|h| h.language.is_some()));
    assert_ne!(named[0].matched.score, named[1].matched.score);
    let path = writer.conn.path().unwrap();
    let batch = Batches::start(path, &[0, graph]).unwrap();
    counts::reset(path);
    for (id, expected) in [(0, root), (graph, named)] {
        let reader = Store::open_read_only(path).unwrap();
        let version = batch.version().unwrap();
        let _snapshot = reader.conn.unchecked_transaction().unwrap();
        reader.latest_tx_id().unwrap();
        let _attachment = batch.attach(&reader, version).unwrap();
        let actual = read(&reader, id);
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
        for (hit, want) in actual.iter().zip(expected) {
            assert_eq!(hit.matched.score.to_bits(), want.matched.score.to_bits());
            assert!(!hit.matched_fields.is_empty());
            assert!(hit.snippet.contains("fossil"));
        }
    }
    assert_eq!(counts::finish(path), [0, 1]);
}

#[test]
fn readers_that_start_after_a_commit_share_a_new_rank_cursor() {
    use crate::lexical::shared::{Batches, counts};
    let (_dir, mut writer) = fixture();
    let graphs = ["urn:graph:a", "urn:graph:b", "urn:graph:c"];
    for graph in graphs {
        add(&mut writer, Some(graph), graph, "dinosaur names");
    }
    while !writer.backfill_lexical_batch(100).unwrap().complete {}
    let path = writer.conn.path().unwrap().to_owned();
    let mut ids = GraphScope::parse_keyword(&writer, &json!({"graphs": graphs}))
        .unwrap()
        .ids;
    ids.insert(0, 0);
    assert_eq!(ids.len(), 4);
    let batches = Batches::start(&path, &ids).unwrap();
    // One graph's answer as a shard reads it: with the shared cursor or alone.
    let read = |id: i64, share: bool| {
        let reader = Store::open_read_only(&path).unwrap();
        let version = batches.version().unwrap();
        let _snapshot = reader.conn.unchecked_transaction().unwrap();
        reader.latest_tx_id().unwrap();
        let _attached = share.then(|| batches.attach(&reader, version).expect("same state"));
        let hits = reader
            .keyword_search_hits_in_graphs("dinosaur names", 5, None, None, &[id])
            .unwrap();
        assert!(!hits.is_empty());
        format!("{hits:?}")
    };
    counts::reset(&path);
    let before = read(ids[0], true);
    assert_eq!(counts::finish(&path), [0, 1]);
    assert_eq!(before, read(ids[0], false));

    add(&mut writer, Some(graphs[1]), "urn:late", "dinosaur names");
    while !writer.backfill_lexical_batch(100).unwrap().complete {}
    counts::reset(&path);
    let shared: Vec<_> = ids[1..].iter().map(|&id| read(id, true)).collect();
    // One more cursor for the commit, not one for every graph after it.
    assert_eq!(counts::finish(&path), [0, 1]);
    let alone: Vec<_> = ids[1..].iter().map(|&id| read(id, false)).collect();
    assert_eq!(shared, alone);
    let late = writer.lookup("urn:late").unwrap().unwrap();
    let own = format!("entity_id: {late},");
    assert!(
        shared[1].contains(&own),
        "the commit is visible: {shared:?}"
    );
}
