//! Context selection must not read a hot subject's unrelated history.
use super::*;
use crate::{Datum, Op};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const TS: &str = "2026-12-01T00:00:00Z";

#[test]
fn context_lookup_bounds_unrelated_subject_facts() {
    let mut store = Store::open_in_memory().unwrap();
    let graph = store.graph_create("urn:test:destination").unwrap();
    let other = store.graph_create("urn:test:other").unwrap();
    let entity = store.intern("urn:test:subject").unwrap();
    let rdf_type = store.intern(RDF_TYPE).unwrap();
    let class = store.intern("urn:test:Class").unwrap();
    let label = store.intern("urn:test:label").unwrap();
    let unrelated = store.intern("urn:test:unrelated").unwrap();
    let datum = |attribute, value| Datum {
        entity,
        attribute,
        value,
        valid_from: TS.into(),
        valid_to: None,
        op: Op::Assert,
    };
    store
        .transact_to_graph(
            &[
                datum(rdf_type, Value::Ref(class)),
                datum(label, Value::Str("destination".into())),
            ],
            TS,
            None,
            None,
            graph,
        )
        .unwrap();
    store
        .transact_to_graph(
            &[datum(label, Value::Str("root".into()))],
            TS,
            None,
            None,
            0,
        )
        .unwrap();
    store
        .transact_to_graph(
            &[
                datum(label, Value::Str("foreign".into())),
                datum(
                    rdf_type,
                    Value::Ref(store.intern("urn:test:Foreign").unwrap()),
                ),
            ],
            TS,
            None,
            None,
            other,
        )
        .unwrap();
    let tx = store.latest_tx_id().unwrap();
    store
        .conn
        .execute(
            "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<10000) \
         INSERT INTO facts(e,a,v,g,tx,valid_from,op) SELECT ?1,?2,CAST(?6 || x AS BLOB),?3,?4,?5,1 FROM n",
            rusqlite::params![entity, unrelated, graph, tx, TS, Value::Str("unrelated-".into()).to_bytes()],
        )
        .unwrap();
    let iris = BTreeSet::from(["urn:test:subject".into(), "urn:test:missing".into()]);
    let paths = BTreeSet::from(["urn:test:label".into(), "urn:test:unknown".into()]);
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    store
        .conn
        .progress_handler(
            1000,
            Some(move || counter.fetch_add(1, Ordering::Relaxed) >= 20),
        )
        .unwrap();
    let types = store_type_context_in_graph(&store, &iris, graph);
    let properties = store_property_context_in_graph(&store, &iris, &paths, graph);
    let history = store.attribute_history_in_graph(entity, label, graph);
    store
        .conn
        .progress_handler(0, None::<fn() -> bool>)
        .unwrap();
    assert_eq!(
        types.unwrap(),
        format!("<urn:test:subject> <{RDF_TYPE}> <urn:test:Class> .\n")
    );
    let properties = properties.unwrap();
    assert_eq!(properties.lines().count(), 2);
    assert!(properties.contains("\"destination\""));
    assert!(properties.contains("\"root\""));
    assert!(!properties.contains("foreign"));
    assert_eq!(history.unwrap().len(), 1);
    assert!(calls.load(Ordering::Relaxed) < 20);
    store
        .with_write_reference_graphs(graph, &[graph], |store| {
            let properties = store_property_context_in_graph(store, &iris, &paths, graph)?;
            assert_eq!(properties.lines().count(), 1);
            assert!(properties.contains("\"destination\""));
            Ok(())
        })
        .unwrap();
}

#[test]
fn repair_and_debt_skip_duplicate_claims_without_losing_page_boundaries() {
    let store = Store::open_in_memory().unwrap();
    let graph = store.graph_create("urn:test:claims").unwrap();
    let entity = store.intern("urn:test:focus").unwrap();
    let first = store.intern("urn:test:first").unwrap();
    let second = store.intern("urn:test:second").unwrap();
    store.conn.execute_batch("BEGIN").unwrap();
    store
        .conn
        .execute_batch(
            "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<10000)
         INSERT INTO transactions(timestamp, source)
         SELECT '2026-12-01T00:00:00Z', 'repeated' FROM n;",
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO facts(e,a,v,g,tx,valid_from,op)
         SELECT ?1,?2,?3,?4,id,timestamp,1 FROM transactions WHERE source='repeated'",
            rusqlite::params![entity, first, Value::Str("middle".into()).to_bytes(), graph],
        )
        .unwrap();
    let tx = store.latest_tx_id().unwrap();
    for i in 0..140 {
        store
            .conn
            .execute(
                "INSERT INTO facts(e,a,v,g,tx,valid_from,op) VALUES(?1,?2,?3,?4,?5,?6,1)",
                rusqlite::params![
                    entity,
                    if i == 139 { second } else { first },
                    Value::Str(format!("{}{i}", if i < 70 { "a" } else { "z" })).to_bytes(),
                    graph,
                    tx,
                    TS
                ],
            )
            .unwrap();
    }
    store.conn.execute_batch("COMMIT").unwrap();
    let expected: Vec<_> = store
        .entity_facts_in_graph(entity, graph)
        .unwrap()
        .into_iter()
        .map(|f| (f.attribute, f.value))
        .collect();
    assert_eq!(expected.len(), 141);
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    store
        .conn
        .progress_handler(
            1000,
            Some(move || counter.fetch_add(1, Ordering::Relaxed) >= 30),
        )
        .unwrap();
    let all = claim_values::visible(&store, entity, graph, None);
    let one = claim_values::visible(&store, entity, graph, Some(&[first]));
    store
        .conn
        .progress_handler(0, None::<fn() -> bool>)
        .unwrap();
    assert_eq!(all.unwrap(), expected);
    assert_eq!(one.unwrap(), expected[..140]);
}
