//! Cold composition work, including alias setup, measured in `SQLite` VM steps.
use super::*;
use crate::store::composition::{CompositionPool, Mount};
use std::sync::atomic::{AtomicUsize, Ordering};

fn work(n: usize, shared: bool, suffix: &str) -> usize {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let main = file(root, "main", &[REFS]);
    let mut member = file(root, "member-input", &[APP]);
    write(
        &mut member,
        APP,
        "<urn:z> <urn:p> <urn:o> . <urn:a> <urn:p> <urn:o> .",
    );
    let member = respaced(root, "member", member, 3);
    let graph = member.lookup(APP).unwrap().unwrap();
    let expected = main.intern("urn:a").unwrap();
    for (store, prefix) in [(&main, "m"), (&member, if shared { "m" } else { "r" })] {
        store
            .conn
            .execute_batch(&format!(
            "WITH RECURSIVE numbers(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM numbers WHERE i<{n})
             INSERT INTO terms(iri) SELECT 'urn:{prefix}:' || i FROM numbers;"
        ))
            .unwrap();
    }
    drop((main, member));
    let pool = CompositionPool::new(root.join("main.db").to_str().unwrap(), 1, 1).unwrap();
    let mut checkout = pool.checkout().unwrap();
    let mut store = checkout.take_store();
    // Reserve the single SQLite progress callback for exact instruction counts.
    store.search_config_mut().query_timeout_ms = 0;
    let ticks = Arc::new(AtomicUsize::new(0));
    let seen = ticks.clone();
    store
        .conn
        .progress_handler(
            1,
            Some(move || {
                seen.fetch_add(1, Ordering::Relaxed);
                false
            }),
        )
        .unwrap();
    checkout.restore(store);
    checkout
        .begin(&[Mount {
            store_id: "member".into(),
            alias: "set0".into(),
            path: root.join("member.db").to_str().unwrap().into(),
        }])
        .unwrap();
    checkout
        .compose(&[], &[("set0".into(), vec![graph], None)])
        .unwrap();
    let store = checkout.take_store();
    let result = crate::sparql::query(
        &store,
        &format!(
            "SELECT ?s FROM NAMED <{APP}> WHERE {{ GRAPH <{APP}> {{ ?s <urn:p> ?o }} }} {suffix}"
        ),
    )
    .unwrap();
    assert_eq!(result.rows().len(), 1);
    if suffix.starts_with("ORDER") {
        assert_eq!(result.rows()[0]["s"], crate::Value::Ref(expected));
    }
    store
        .conn
        .progress_handler(0, None::<fn() -> bool>)
        .unwrap();
    checkout.restore(store);
    ticks.load(Ordering::Relaxed)
}

#[test]
fn bounded_dictionary_work() {
    for (shared, suffix) in [
        (true, "LIMIT 1"),
        (false, "LIMIT 1"),
        (true, "ORDER BY ?s LIMIT 1"),
    ] {
        let small = work(10_000, shared, suffix);
        let large = work(100_000, shared, suffix);
        eprintln!("shared={shared} {suffix}: {small} -> {large} VM steps");
        assert!(small > 0 && large <= 2 * small);
    }
}

#[test]
fn slices_match_complete_authorized_answers() {
    let m = matrix();
    for (graphs, pattern, offset) in [
        (&[APP][..], format!("GRAPH <{APP}> {{ ?s ?p ?o }}"), 1),
        (
            &BOTH[..],
            format!("GRAPH <{REFS}> {{ ?s <urn:count> ?x }} GRAPH <{APP}> {{ ?s <urn:count> ?y }}"),
            0,
        ),
        (
            &BOTH[..],
            format!(
                "GRAPH <{REFS}> {{ ?s <urn:pointsTo> ?o }} GRAPH <{APP}> {{ ?o <urn:value> ?v }}"
            ),
            0,
        ),
        (
            &BOTH[..],
            "GRAPH ?g { ?s <urn:p> ?o FILTER(?o = <urn:o>) }".to_owned(),
            1,
        ),
    ] {
        let query = format!(
            "SELECT ?s {} WHERE {{ {pattern} }} ORDER BY DESC(?s)",
            named(graphs)
        );
        let full = rows(&run(&m, graphs, &query).unwrap());
        let slice = rows(&run(&m, graphs, &format!("{query} OFFSET {offset} LIMIT 1")).unwrap());
        assert_eq!(
            slice,
            full.into_iter().skip(offset).take(1).collect::<Vec<_>>(),
            "{query}"
        );
    }
}
