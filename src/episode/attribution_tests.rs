use super::{SAME_TX_ATTRIBUTION_SQL, same_tx_attribution};
use crate::{Store, Value};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const TS: &str = "2026-12-01T00:00:00Z";

fn transaction(store: &Store) -> i64 {
    store
        .conn
        .execute(
            "INSERT INTO transactions(timestamp,source) VALUES(?1,'episode:fixture')",
            [TS],
        )
        .unwrap();
    store.latest_tx_id().unwrap()
}

fn fact(store: &Store, e: i64, a: i64, v: &Value, g: i64, tx: i64, op: i32) {
    store
        .conn
        .execute(
            "INSERT INTO facts(e,a,v,g,tx,valid_from,op) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            rusqlite::params![e, a, v.to_bytes(), g, tx, TS, op],
        )
        .unwrap();
}

fn reference(store: &Store, e: i64, a: i64, g: i64, tx: i64) -> Option<i64> {
    let mut stmt = store.conn.prepare(SAME_TX_ATTRIBUTION_SQL).unwrap();
    let mut rows = stmt.query(rusqlite::params![e, a, tx, g]).unwrap();
    while let Some(row) = rows.next().unwrap() {
        if let Value::Ref(id) = Value::from_bytes(&row.get::<_, Vec<u8>>(0).unwrap()).unwrap() {
            return Some(id);
        }
    }
    None
}

#[test]
fn adaptive_attribution_matches_history_scan_in_both_graphs_and_tx_sizes() {
    let store = Store::open_in_memory().unwrap();
    let graph = store.graph_create("urn:graph:github").unwrap();
    let e = store.intern("urn:run").unwrap();
    let a = store
        .intern("http://www.w3.org/ns/prov#wasGeneratedBy")
        .unwrap();
    let other = store.intern("urn:other").unwrap();
    let small = transaction(&store);
    let bulk = transaction(&store);
    store.conn.execute_batch("BEGIN").unwrap();
    for tx in [small, bulk] {
        for g in [0, graph] {
            let live = store.intern(&format!("urn:episode:{g}:live")).unwrap();
            let retracted = store.intern(&format!("urn:episode:{g}:retracted")).unwrap();
            fact(&store, e, a, &Value::Ref(live), g, tx, 1);
            fact(
                &store,
                e,
                a,
                &Value::Str(format!("not a reference {g}")),
                g,
                tx,
                1,
            );
            fact(&store, e, a, &Value::Ref(retracted), g, tx, -1);
            fact(&store, other, a, &Value::Ref(live), g, tx, 1);
        }
    }
    for n in 0..1000 {
        fact(&store, other, a, &Value::Str(n.to_string()), graph, bulk, 1);
    }
    // Attribution is historical: closing a claim must not hide its writer.
    store
        .conn
        .execute(
            "UPDATE facts SET valid_to=?1 WHERE tx=?2 AND g=?3",
            rusqlite::params![TS, small, graph],
        )
        .unwrap();
    store.conn.execute_batch("COMMIT").unwrap();
    for tx in [small, bulk, bulk + 1] {
        for g in [0, graph] {
            for entity in [e, other] {
                assert_eq!(
                    same_tx_attribution(&store, entity, a, g, tx).unwrap(),
                    reference(&store, entity, a, g, tx),
                    "entity={entity}, graph={g}, tx={tx}",
                );
            }
        }
    }
}

fn work(store: &Store, read: impl FnOnce() -> Option<i64>) -> (Option<i64>, usize) {
    let steps = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&steps);
    store
        .conn
        .progress_handler(
            1,
            Some(move || {
                observed.fetch_add(1, Ordering::Relaxed);
                false
            }),
        )
        .unwrap();
    let result = read();
    store
        .conn
        .progress_handler(0, None::<fn() -> bool>)
        .unwrap();
    (result, steps.load(Ordering::Relaxed))
}

#[test]
fn small_tx_attribution_work_does_not_scan_the_subject_history() {
    let store = Store::open_in_memory().unwrap();
    let e = store.intern("urn:run").unwrap();
    let a = store
        .intern("http://www.w3.org/ns/prov#wasGeneratedBy")
        .unwrap();
    let bulk = transaction(&store);
    let small = transaction(&store);
    let mut last = (Vec::new(), 0);
    store.conn.execute_batch("BEGIN").unwrap();
    for n in 0..5000 {
        let id = store.intern(&format!("urn:episode:{n}")).unwrap();
        let value = Value::Ref(id);
        let bytes = value.to_bytes();
        if bytes > last.0 {
            last = (bytes, id);
        }
        fact(&store, e, a, &value, 0, bulk, 1);
    }
    fact(&store, e, a, &Value::Ref(last.1), 0, small, 1);
    store.conn.execute_batch("COMMIT").unwrap();
    let (old, old_steps) = work(&store, || reference(&store, e, a, 0, small));
    let (new, new_steps) = work(&store, || {
        same_tx_attribution(&store, e, a, 0, small).unwrap()
    });
    assert_eq!(new, Some(last.1));
    assert_eq!(new, old);
    assert!(
        new_steps * 10 < old_steps,
        "old={old_steps}, new={new_steps}"
    );
    assert!(
        new_steps < 1000,
        "small transaction used {new_steps} SQLite steps"
    );
}
