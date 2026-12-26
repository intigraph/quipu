//! A `VALUES` list of exact subjects over a graph kept in its owner file.
//!
//! A listed name may be known only to the owner file, only to the main file,
//! to both under different ids, or to neither. Whichever it is, the composed
//! read looks up the listed subjects and never walks the owner's graph.
use super::*;
use crate::store::composition::{CompositionPool, Mount};
use std::sync::atomic::{AtomicU64, Ordering};

#[test]
fn a_subject_list_over_an_owner_file_costs_lookups() {
    const SUBJECTS: i64 = 5_000;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut main = file(root, "main", &[REFS]);
    write(&mut main, REFS, "<urn:main-only> <urn:p> <urn:o> .");
    let mut member = file(root, "member-input", &[APP]);
    write(
        &mut member,
        APP,
        "<urn:owner-only> <urn:p> <urn:o> . <urn:both> <urn:p> <urn:o> .",
    );
    member
        .conn
        .execute(
            "WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i+1<?1)
             INSERT INTO terms(iri) SELECT 'urn:bulk:' || i FROM n",
            [SUBJECTS],
        )
        .unwrap();
    // Ten facts for each bulk subject, shaped like one written fact.
    let text = |j: i64| crate::Value::Str(format!("value {j}")).to_bytes();
    for j in 0..10 {
        member
            .conn
            .execute(
                "INSERT INTO facts(e, a, v, g, tx, valid_from, op)
                 SELECT t.id, f.a, ?1, f.g, f.tx, f.valid_from, 1
                 FROM terms t, (SELECT f.* FROM facts f JOIN terms s ON s.id=f.e
                                WHERE s.iri='urn:owner-only') f
                 WHERE t.iri LIKE 'urn:bulk:%'",
                [text(j)],
            )
            .unwrap();
    }
    let member = respaced(root, "member", member, 3);
    let graph = member.lookup(APP).unwrap().unwrap();
    main.intern("urn:both").unwrap();
    assert_ne!(
        main.lookup("urn:both").unwrap(),
        member.lookup("urn:both").unwrap()
    );
    drop((main, member));

    let pool = CompositionPool::new(root.join("main.db").to_str().unwrap(), 1, 1).unwrap();
    let mut checkout = pool.checkout().unwrap();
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
    let mut store = checkout.take_store();
    // Reserve the single SQLite progress callback for the step count.
    store.search_config_mut().query_timeout_ms = 0;
    let run = |body: &str| {
        let ticks = Arc::new(AtomicU64::new(0));
        let seen = ticks.clone();
        let count = move || {
            seen.fetch_add(1, Ordering::Relaxed);
            false
        };
        store.conn.progress_handler(1, Some(count)).unwrap();
        let text = format!("SELECT ?s ?o FROM NAMED <{APP}> WHERE {{ {body} }}");
        let result = crate::sparql::query(&store, &text);
        store
            .conn
            .progress_handler(0, None::<fn() -> bool>)
            .unwrap();
        let mut names: Vec<String> = result
            .unwrap()
            .rows()
            .iter()
            .map(|row| match row["s"] {
                crate::Value::Ref(id) => store.resolve(id).unwrap(),
                ref other => panic!("{other:?}"),
            })
            .collect();
        names.sort();
        names.dedup();
        (names, ticks.load(Ordering::Relaxed))
    };

    let list =
        "VALUES ?s { <urn:owner-only> <urn:both> <urn:main-only> <urn:nobody> <urn:bulk:7> }";
    for body in [
        format!("{list} GRAPH <{APP}> {{ ?s ?p ?o }}"),
        format!("GRAPH <{APP}> {{ {list} ?s ?p ?o }}"),
        format!("{list} GRAPH ?g {{ ?s ?p ?o }}"),
        format!("{list} GRAPH <{APP}> {{ ?s <urn:p> ?o }}"),
        format!("{list} {{ ?s ?p ?o }} UNION {{ GRAPH ?g {{ ?s ?p ?o }} }}"),
        format!("{{ {{ ?s ?p ?o }} UNION {{ GRAPH ?g {{ ?s ?p ?o }} }} }} {list}"),
        format!("{{ SELECT ?s WHERE {{ {list} }} }} GRAPH ?g {{ ?s ?p ?o }}"),
        format!(
            "VALUES ?g {{ <{APP}> }} {list} {{ ?s ?p ?o }} UNION {{ GRAPH ?g {{ ?s ?p ?o }} }}"
        ),
    ] {
        let (names, steps) = run(&body);
        assert_eq!(
            names,
            ["urn:both", "urn:bulk:7", "urn:owner-only"],
            "{body}"
        );
        assert!(steps < 20_000, "{steps} steps: {body}");
    }
    // The step count can see a scan of the owner's graph.
    let (_, scan) = run(&format!("GRAPH <{APP}> {{ ?s ?p ?o }}"));
    assert!(scan > 200_000, "{scan}");
    checkout.restore(store);
}
