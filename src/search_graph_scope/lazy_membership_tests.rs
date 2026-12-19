use super::{tests::fixture, *};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const SUBJECTS: i64 = 20_000;
const FIRST: i64 = 10_000_000;

/// Many current ROOT subjects, as in a production-size default graph.
fn broad_root() -> Store {
    let s = fixture();
    let tx: i64 = s
        .conn
        .query_row("SELECT min(id) FROM transactions", [], |r| r.get(0))
        .unwrap();
    let a = s.intern("urn:lazy-membership").unwrap();
    s.conn
        .execute(
            "WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<?1-1)
             INSERT INTO facts(e,a,v,g,tx,valid_from,valid_to,op)
             SELECT ?2+x,?3,CAST(x AS BLOB),0,?4,'2025-01-01',NULL,1 FROM n",
            rusqlite::params![SUBJECTS, FIRST, a, tx],
        )
        .unwrap();
    s
}

fn steps(s: &Store, work: impl FnOnce()) -> usize {
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = steps.clone();
    s.conn
        .progress_handler(
            100,
            Some(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                false
            }),
        )
        .unwrap();
    work();
    s.conn.progress_handler(0, None::<fn() -> bool>).unwrap();
    steps.load(Ordering::SeqCst)
}

#[test]
fn early_hits_do_not_read_every_root_subject() {
    let s = broad_root();
    let scope = GraphScope::parse(&s, &json!({"graph": crate::schema::ROOT_GRAPH_IRI})).unwrap();
    assert_eq!(scope.ids, vec![0]);
    let mut membership = scope.membership(None);
    let lazy = steps(&s, || {
        for entity in FIRST..FIRST + 50 {
            assert!(membership.contains(&s, entity).unwrap());
        }
    });
    assert!(!membership.materialized());
    // Positive control: a legacy reader materializes through the fact index.
    s.conn
        .execute_batch("SAVEPOINT legacy; DROP TRIGGER search_members_insert")
        .unwrap();
    let mut eager = std::collections::HashSet::new();
    let control = steps(&s, || eager = scope.entities(&s, None).unwrap());
    s.conn
        .execute_batch("ROLLBACK TO legacy; RELEASE legacy")
        .unwrap();
    assert_eq!(eager, scope.entities(&s, None).unwrap());
    assert!(eager.len() as i64 >= SUBJECTS);
    println!("100-step callbacks: lazy={lazy}, materialized={control}");
    assert!(control > 1000, "positive control must read every subject");
    assert!(lazy * 20 < control, "lazy={lazy} materialized={control}");
}

#[test]
fn long_misses_materialize_and_answer_identically() {
    let s = broad_root();
    let scope = GraphScope::parse(&s, &json!({"graph": "urn:graph:a"})).unwrap();
    for at in [None, Some("2025-06-01"), Some("2024-01-01")] {
        let eager = scope.entities(&s, at).unwrap();
        let mut membership = scope.membership(at);
        let alpha = s.lookup("urn:alpha").unwrap().unwrap();
        let root = s.lookup("urn:root").unwrap().unwrap();
        let walk = (FIRST..FIRST + MEMBERSHIP_PROBES as i64 + 10).chain([
            alpha,
            root,
            FIRST + SUBJECTS + 1,
        ]);
        for (seen, entity) in walk.enumerate() {
            assert_eq!(
                membership.contains(&s, entity).unwrap(),
                eager.contains(&entity),
                "entity {entity} at {at:?}"
            );
            assert_eq!(membership.materialized(), seen >= MEMBERSHIP_PROBES);
        }
        assert!(membership.materialized());
    }
}
