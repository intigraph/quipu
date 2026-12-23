use super::{tests::fixture, *};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn membership_skips_repeated_assertions_per_subject() {
    let s = fixture();
    let graph = s.registered_graph_id("urn:graph:a").unwrap().unwrap();
    let entity = s.lookup("urn:alpha").unwrap().unwrap();
    let attr = s.intern("urn:repeated").unwrap();
    let tx: i64 = s
        .conn
        .query_row("SELECT min(id) FROM transactions", [], |r| r.get(0))
        .unwrap();
    s.conn
        .execute(
            "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<50000)
         INSERT INTO facts(e,a,v,g,tx,valid_from,op)
         SELECT ?1,?2,CAST(?5 || x AS BLOB),?3,?4,'2026-01-01',1 FROM n",
            rusqlite::params![
                entity,
                attr,
                graph,
                tx,
                crate::Value::Str("repeat:".into()).to_bytes()
            ],
        )
        .unwrap();
    let scope = GraphScope::parse(&s, &json!({"graph":"urn:graph:a"})).unwrap();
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
    let actual = scope.entities(&s, None).unwrap();
    let work = steps.load(Ordering::SeqCst);
    s.conn.progress_handler(0, None::<fn() -> bool>).unwrap();
    let expected = s
        .conn
        .prepare("SELECT DISTINCT e FROM facts WHERE g=?1 AND op=1 AND valid_to IS NULL")
        .unwrap()
        .query_map([graph], |r| r.get::<_, i64>(0))
        .unwrap()
        .collect::<std::result::Result<std::collections::HashSet<_>, _>>()
        .unwrap();
    assert_eq!(actual, expected);
    assert_eq!(actual.len(), 1);
    println!("membership VM callbacks (100 steps): {work}");
    assert!(work < 20, "membership walked repeated assertions: {work}");
}

#[test]
fn current_membership_work_does_not_grow_with_closed_history() {
    let s = fixture();
    // An entity with only closed assertions forces negative membership to
    // traverse its entire history unless current visibility uses the index.
    let closed = s.intern("urn:closed").unwrap();
    let tx: i64 = s
        .conn
        .query_row("SELECT min(id) FROM transactions", [], |r| r.get(0))
        .unwrap();
    let a = s.intern("urn:history").unwrap();
    for g in [0, s.registered_graph_id("urn:graph:a").unwrap().unwrap()] {
        s.conn
            .execute(
                "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<20000)
             INSERT INTO facts(e,a,v,g,tx,valid_from,valid_to,op)
             SELECT ?1,?2,CAST(?5 || x AS BLOB),?3,?4,'2025-01-01','2025-02-01',1 FROM n",
                rusqlite::params![
                    closed,
                    a,
                    g,
                    tx,
                    crate::Value::Str(format!("{g}:")).to_bytes()
                ],
            )
            .unwrap();
    }
    let scope = GraphScope::parse(
        &s,
        &json!({"graphs":[crate::schema::ROOT_GRAPH_IRI,"urn:graph:a"]}),
    )
    .unwrap();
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
    let entities = scope.entities(&s, None).unwrap();
    assert_eq!(entities.len(), 2);
    assert!(!entities.contains(&closed));
    assert!(!scope.contains(&s, closed, None).unwrap());
    let current = steps.load(Ordering::SeqCst);
    // Positive control: the old combined current/as-of predicate has to visit
    // all the closed rows. Measure VM work rather than wall-clock timing.
    let _: i64 = s.conn.query_row(
        "SELECT count(DISTINCT e) FROM facts WHERE g=0 AND op=1 AND
         ((?1 IS NULL AND valid_to IS NULL) OR (?1 IS NOT NULL AND valid_from<=?1 AND (valid_to IS NULL OR valid_to>?1)))",
        [None::<&str>], |r| r.get(0),
    ).unwrap();
    let control = steps.load(Ordering::SeqCst) - current;
    s.conn.progress_handler(0, None::<fn() -> bool>).unwrap();
    println!("100-step callbacks: current={current}, old predicate={control}");
    assert!(
        control > 1000,
        "the positive control must see closed history"
    );
    assert!(
        current < 20,
        "current membership scanned closed history: {current}"
    );

    assert!(
        scope
            .entities(&s, Some("2025-01-15"))
            .unwrap()
            .contains(&closed)
    );
    assert!(scope.contains(&s, closed, Some("2025-01-15")).unwrap());
    assert!(!scope.contains(&s, closed, Some("2025-02-01")).unwrap());
    assert!(
        !scope
            .entities(&s, Some("2025-02-01"))
            .unwrap()
            .contains(&closed)
    );
}

#[test]
fn probes_reuse_plans_but_rebind_graph_entity_and_time() {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    let s = fixture();
    let alpha = s.lookup("urn:alpha").unwrap().unwrap();
    let root = s.lookup("urn:root").unwrap().unwrap();
    let graph = s.registered_graph_id("urn:graph:a").unwrap().unwrap();
    let reads = Arc::new(AtomicUsize::new(0));
    let observed = reads.clone();
    s.conn
        .authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(
                ctx.action,
                AuthAction::Read {
                    table_name: "facts",
                    ..
                }
            ) {
                observed.fetch_add(1, Ordering::Relaxed);
            }
            Authorization::Allow
        }))
        .unwrap();
    assert!(GraphScope::has_fact(&s, alpha, graph, None).unwrap());
    assert!(GraphScope::has_fact(&s, alpha, graph, Some(tests::AT)).unwrap());
    let prepared = reads.load(Ordering::Relaxed);
    assert!(prepared > 0);
    assert!(!GraphScope::has_fact(&s, root, graph, None).unwrap());
    assert!(!GraphScope::has_fact(&s, alpha, 0, None).unwrap());
    assert!(!GraphScope::has_fact(&s, alpha, graph, Some("2000-01-01T00:00:00Z")).unwrap());
    assert_eq!(reads.load(Ordering::Relaxed), prepared);
}
