use super::{GraphScope, tests::fixture};
use std::collections::HashSet;

#[test]
#[ignore = "offline membership scale comparison; invoke explicitly"]
fn membership_seek_scale_comparison() {
    let s = fixture();
    let graph = s.registered_graph_id("urn:graph:a").unwrap().unwrap();
    let tx: i64 = s
        .conn
        .query_row("SELECT min(id) FROM transactions", [], |r| r.get(0))
        .unwrap();
    // 20,000 subjects, 50 assertions each. Raw ids are enough here: this
    // measures membership enumeration, without hydration or lexical indexing.
    s.conn
        .execute(
            "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<1000000)
         INSERT INTO facts(e,a,v,g,tx,valid_from,op)
         SELECT 1000000+(x-1)/50,1,CAST(?3 || x AS BLOB),?1,?2,'2026-01-01',1 FROM n",
            rusqlite::params![graph, tx, crate::Value::Str("scale:".into()).to_bytes()],
        )
        .unwrap();
    let scope = GraphScope {
        ids: vec![graph],
        explicit: true,
        prefix_excluded: 0,
        omitted: Default::default(),
        all: false,
    };
    for run in 0..6 {
        let start = std::time::Instant::now();
        let old: HashSet<i64> = s
            .conn
            .prepare("SELECT DISTINCT e FROM facts WHERE g=?1 AND op=1 AND valid_to IS NULL")
            .unwrap()
            .query_map([graph], |r| r.get(0))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        let before = start.elapsed();
        let start = std::time::Instant::now();
        let new = scope.entities(&s, None).unwrap();
        let after = start.elapsed();
        assert_eq!(old, new);
        println!(
            "run={run} facts=1000002 subjects={} before_us={} after_us={}",
            new.len(),
            before.as_micros(),
            after.as_micros()
        );
    }
}

#[test]
fn membership_matches_distinct_across_graphs_and_temporal_boundaries() {
    let s = fixture();
    let a = s.registered_graph_id("urn:graph:a").unwrap().unwrap();
    let b = s.registered_graph_id("urn:graph:b").unwrap().unwrap();
    let attr = s.intern("urn:differential").unwrap();
    let tx: i64 = s
        .conn
        .query_row("SELECT min(id) FROM transactions", [], |r| r.get(0))
        .unwrap();
    for n in 0..60 {
        let entity = s.intern(&format!("urn:differential:{n}")).unwrap();
        for (plane, g) in [0, a, b].into_iter().enumerate() {
            if n % 3 == plane {
                continue;
            }
            for replica in 0..(n % 7) {
                s.conn.execute(
                    "INSERT INTO facts(e,a,v,g,tx,valid_from,valid_to,op) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                    rusqlite::params![entity, attr, crate::Value::Str(format!("{g}:{replica}")).to_bytes(), g, tx,
                        "2025-01-01", (n % 3 == 0).then_some("2026-01-01"), i64::from(n % 5 != 0)],
                ).unwrap();
            }
        }
    }
    for ids in [
        vec![0],
        vec![a],
        vec![b],
        vec![0, a, b],
        vec![a, b],
        vec![-1],
    ] {
        let scope = GraphScope {
            ids,
            explicit: true,
            prefix_excluded: 0,
            omitted: Default::default(),
            all: false,
        };
        for at in [None, Some("2025-12-31"), Some("2026-01-01")] {
            let mut expected = HashSet::new();
            for id in &scope.ids {
                let mut stmt = s
                    .conn
                    .prepare(
                        "SELECT DISTINCT e FROM facts WHERE g=?1 AND op=1 AND
                     ((?2 IS NULL AND valid_to IS NULL) OR
                      (?2 IS NOT NULL AND valid_from<=?2 AND (valid_to IS NULL OR valid_to>?2)))",
                    )
                    .unwrap();
                for entity in stmt
                    .query_map(rusqlite::params![id, at], |r| r.get::<_, i64>(0))
                    .unwrap()
                {
                    expected.insert(entity.unwrap());
                }
            }
            assert_eq!(
                scope.entities(&s, at).unwrap(),
                expected,
                "{:?} at {at:?}",
                scope.ids
            );
        }
    }
}
