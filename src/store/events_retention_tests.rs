use crate::Store;
use crate::episode::{Episode, ingest_episode};
use crate::namespace::DEFAULT_BASE_NS;

const CUTOFF: &str = "2026-07-01T00:00:00Z";

fn ingest(store: &mut Store, name: &str, ts: &str) {
    let episode: Episode = serde_json::from_value(serde_json::json!({
        "name": name,
        "nodes": [{"name": format!("{name}-entity"), "type": "T"}],
    }))
    .unwrap();
    ingest_episode(store, &episode, ts, DEFAULT_BASE_NS).unwrap();
}

fn ts_count(store: &Store, ts: &str) -> i64 {
    store
        .conn
        .query_row("SELECT COUNT(*) FROM events WHERE ts = ?1", [ts], |r| {
            r.get(0)
        })
        .unwrap()
}

#[test]
fn an_offset_timestamp_inside_the_window_is_kept() {
    // 2026-06-30T23:00:00-05:00 is 2026-07-01T04:00:00Z, after the cutoff.
    // As text it sorts before "2026-07-01T00:00:00Z", so a text comparison
    // deletes it.
    let mut store = Store::open_in_memory().unwrap();
    let inside = "2026-06-30T23:00:00-05:00";
    let outside = "2026-06-30T17:00:00-05:00"; // 22:00Z, before the cutoff
    ingest(&mut store, "inside", inside);
    ingest(&mut store, "outside", outside);
    assert!(ts_count(&store, inside) > 0 && ts_count(&store, outside) > 0);
    store.prune_events(CUTOFF).unwrap();
    assert!(
        ts_count(&store, inside) > 0,
        "in-window offset row was deleted"
    );
    assert_eq!(ts_count(&store, outside), 0);
}

#[test]
fn an_unparseable_timestamp_is_kept() {
    let mut store = Store::open_in_memory().unwrap();
    ingest(&mut store, "reactive", "reactive");
    ingest(&mut store, "old", "2026-01-01T00:00:00Z");
    store.prune_events(CUTOFF).unwrap();
    assert!(ts_count(&store, "reactive") > 0);
    assert_eq!(ts_count(&store, "2026-01-01T00:00:00Z"), 0);
}

#[test]
fn a_batch_deletes_at_most_its_limit_oldest_instants_first() {
    let mut store = Store::open_in_memory().unwrap();
    for day in 1..=5 {
        ingest(
            &mut store,
            &format!("old-{day}"),
            &format!("2026-01-0{day}T00:00:00Z"),
        );
    }
    ingest(&mut store, "new", "2026-08-01T00:00:00Z");
    let total: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
        .unwrap();
    let first_old = ts_count(&store, "2026-01-01T00:00:00Z");
    assert!(first_old > 0);
    let n = store.prune_events_batch(CUTOFF, 1).unwrap();
    assert_eq!(n, 1);
    assert_eq!(ts_count(&store, "2026-01-01T00:00:00Z"), first_old - 1);
    let rest = store.prune_events(CUTOFF).unwrap();
    let kept = ts_count(&store, "2026-08-01T00:00:00Z");
    assert_eq!(1 + rest as i64 + kept, total);
    assert_eq!(store.prune_events_batch(CUTOFF, 100).unwrap(), 0);
}

#[test]
fn a_zero_limit_deletes_nothing() {
    let mut store = Store::open_in_memory().unwrap();
    ingest(&mut store, "old", "2026-01-01T00:00:00Z");
    assert_eq!(store.prune_events_batch(CUTOFF, 0).unwrap(), 0);
    assert!(ts_count(&store, "2026-01-01T00:00:00Z") > 0);
}

#[test]
fn the_oldest_retained_event_moves_with_the_prune() {
    let mut store = Store::open_in_memory().unwrap();
    assert_eq!(store.oldest_retained_event_ts().unwrap(), None);
    ingest(&mut store, "old", "2026-01-01T00:00:00Z");
    ingest(&mut store, "new", "2026-08-01T00:00:00Z");
    assert_eq!(
        store.oldest_retained_event_ts().unwrap().as_deref(),
        Some("2026-01-01T00:00:00Z")
    );
    store.prune_events(CUTOFF).unwrap();
    assert_eq!(
        store.oldest_retained_event_ts().unwrap().as_deref(),
        Some("2026-08-01T00:00:00Z")
    );
}

fn insert_raw(store: &Store, table: &str, ts: &str, n: usize) {
    let sql = if table == "graph_events" {
        "INSERT INTO graph_events (graph, type, ts, tx_id, payload) VALUES ('urn:g', 't', ?1, 0, '{}')"
    } else {
        "INSERT INTO events (type, ts, tx_id, payload) VALUES ('t', ?1, 0, '{}')"
    };
    let mut stmt = store.conn.prepare(sql).unwrap();
    for _ in 0..n {
        stmt.execute([ts]).unwrap();
    }
}

fn count(store: &Store, table: &str) -> i64 {
    store
        .conn
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

#[test]
fn a_literal_now_timestamp_still_inserts_and_is_kept() {
    // SQLite refuses julianday('now') inside an index, which would refuse
    // the insert itself; the index maps it to NULL instead.
    let store = Store::open_in_memory().unwrap();
    insert_raw(&store, "events", "now", 1);
    for ts in ["NOW", "subsec", "SUBSECOND", "now\0suffix"] {
        insert_raw(&store, "events", ts, 1);
    }
    insert_raw(&store, "graph_events", "now", 1);
    insert_raw(&store, "events", "2026-01-01T00:00:00Z", 1);
    store.prune_events(CUTOFF).unwrap();
    assert_eq!(count(&store, "events"), 5);
    assert_eq!(count(&store, "graph_events"), 1);
}

fn plan(store: &Store, sql: &str) -> String {
    let mut stmt = store
        .conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap();
    let rows = stmt
        .query_map(rusqlite::params![CUTOFF, i64::MAX, 500], |r| {
            r.get::<_, String>(3)
        })
        .unwrap();
    rows.map(Result::unwrap).collect::<Vec<_>>().join("\n")
}

#[test]
fn both_prune_statements_walk_the_instant_index_without_a_sort() {
    let store = Store::open_in_memory().unwrap();
    for (sql, index) in [
        (super::root_prune_sql(), super::EVENTS_INSTANT_INDEX),
        (super::graph_prune_sql(), super::GRAPH_EVENTS_INSTANT_INDEX),
    ] {
        let p = plan(&store, &sql);
        // SQLite can report a covering index when no table lookup is needed.
        assert!(
            p.lines().any(|line| line.starts_with("SEARCH ")
                && line.contains(&format!("INDEX {index} (<expr><?)"))),
            "{p}"
        );
        assert!(
            !p.contains("TEMP B-TREE"),
            "prune sorts its candidates: {p}"
        );
        assert!(
            !p.contains("SCAN events") && !p.contains("SCAN graph_events"),
            "{p}"
        );
    }
}

#[test]
fn the_last_batch_of_a_pass_does_not_scan_the_retained_log() {
    // Compare identical partial deletes with and without a retained tail.
    // Absolute VM instruction counts vary with SQLite versions and indexes.
    let steps = |retained| {
        let store = Store::open_in_memory().unwrap();
        insert_raw(&store, "events", "2026-01-01T00:00:00Z", 100);
        insert_raw(&store, "events", "2026-08-01T00:00:00Z", retained);
        let mut stmt = store.conn.prepare(&super::root_prune_sql()).unwrap();
        let n = stmt
            .execute(rusqlite::params![CUTOFF, i64::MAX, 500])
            .unwrap();
        assert_eq!(n, 100);
        assert_eq!(count(&store, "events"), retained as i64);
        stmt.get_status(rusqlite::StatementStatus::VmStep)
    };
    let small = steps(0);
    let large = steps(5_000);
    assert!(large < small * 2, "VM steps grew from {small} to {large}");
}

#[test]
fn out_of_order_timestamps_are_still_all_pruned() {
    // Instant order, not offset order: an old row written after new ones is
    // deleted, and every new row is kept, in both logs.
    let store = Store::open_in_memory().unwrap();
    for table in ["events", "graph_events"] {
        insert_raw(&store, table, "2026-08-01T00:00:00Z", 3);
        insert_raw(&store, table, "2026-01-01T00:00:00Z", 3);
        insert_raw(&store, table, "2026-06-30T17:00:00-05:00", 2);
        insert_raw(&store, table, "2026-06-30T23:00:00-05:00", 2);
    }
    assert_eq!(store.prune_events_batch(CUTOFF, 4).unwrap(), 4);
    assert_eq!(store.prune_events(CUTOFF).unwrap(), 6);
    assert_eq!(count(&store, "events"), 5);
    assert_eq!(count(&store, "graph_events"), 5);
}

/// Every retained `(table, offset, ts)`, in the order a prune visits rows
/// that share one instant: ROOT first, then named graphs, each by offset.
fn retained(store: &Store) -> Vec<(&'static str, i64, String)> {
    let mut out = Vec::new();
    for table in ["events", "graph_events"] {
        let mut stmt = store
            .conn
            .prepare(&format!(
                "SELECT \"offset\", ts FROM {table} ORDER BY \"offset\""
            ))
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((table, r.get(0)?, r.get(1)?)))
            .unwrap();
        out.extend(rows.map(Result::unwrap));
    }
    out
}

#[test]
fn batches_smaller_than_a_group_of_equal_instants_converge_on_one_large_pass() {
    // One expired instant, 2026-06-30T22:00:00Z, in spellings whose text
    // order differs from their offset order. One spelling repeats, so a
    // delete keyed on `ts` rather than on the row would overshoot.
    const TIED: [&str; 6] = [
        "2026-07-01T03:30:00+05:30",
        "2026-06-30T22:00:00Z",
        "2026-06-30T22:00:00Z",
        "2026-06-30T17:00:00-05:00",
        "2026-07-01T00:00:00+02:00",
        "2026-06-30T22:00:00+00:00",
    ];
    // 04:00Z, inside the window although its text sorts before the cutoff.
    const FRESH: &str = "2026-06-30T23:00:00-05:00";
    let seeded = || {
        let store = Store::open_in_memory().unwrap();
        for table in ["events", "graph_events"] {
            for (i, ts) in TIED.into_iter().enumerate() {
                if i == 2 {
                    insert_raw(&store, table, FRESH, 1);
                }
                insert_raw(&store, table, ts, 1);
            }
        }
        store
    };
    let expired = 2 * TIED.len();

    let single = seeded();
    let before = retained(&single);
    assert_eq!(before.len(), expired + 2);
    assert_eq!(single.prune_events_batch(CUTOFF, 100).unwrap(), expired);
    let expected = retained(&single);
    let kept: Vec<_> = expected.iter().map(|(t, _, ts)| (*t, &**ts)).collect();
    assert_eq!(kept, [("events", FRESH), ("graph_events", FRESH)]);

    // Limits that do and do not divide the group, all smaller than it.
    for limit in 1..TIED.len() {
        let store = seeded();
        assert_eq!(retained(&store), before);
        let mut deleted = 0;
        // A drain needs every full batch plus the short one that ends it.
        for call in 0..=expired / limit {
            let n = store.prune_events_batch(CUTOFF, limit).unwrap();
            assert_eq!(n, limit.min(expired - deleted), "limit {limit} call {call}");
            deleted += n;
            // Exactly the first `deleted` tied rows are gone, no others.
            let mut seen = 0;
            let mut want = before.clone();
            want.retain(|row| {
                let tied = row.2 != FRESH;
                seen += usize::from(tied);
                !tied || seen > deleted
            });
            assert_eq!(retained(&store), want, "limit {limit} call {call}");
        }
        assert_eq!(deleted, expired, "limit {limit} did not drain the group");
        assert_eq!(retained(&store), expected, "limit {limit}");
        assert_eq!(store.prune_events_batch(CUTOFF, limit).unwrap(), 0);
    }
}

#[test]
fn a_graph_consumer_still_holds_its_uncommitted_rows() {
    let store = Store::open_in_memory().unwrap();
    insert_raw(&store, "graph_events", "2026-01-01T00:00:00Z", 4);
    store
        .conn
        .execute(
            "INSERT INTO graph_consumers (consumer_id, graph, committed_offset) VALUES ('c', 'urn:g', 2)",
            [],
        )
        .unwrap();
    assert_eq!(store.prune_events(CUTOFF).unwrap(), 2);
    let min: i64 = store
        .conn
        .query_row("SELECT MIN(\"offset\") FROM graph_events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(min, 3);
}

/// Lock-hold bench on a realistic log: `cargo test --lib --release
/// prune_hold_bench -- --ignored --nocapture`. Prints the per-batch hold of
/// the previous rowid-scan statement and of the indexed one, with and
/// without a per-row AFTER DELETE trigger of the event-floor shape.
#[test]
#[ignore = "bench: checks the worst indexed batch with and without a trigger"]
fn prune_hold_bench() {
    const LEGACY: &str = "DELETE FROM events WHERE \"offset\" IN (\
         SELECT \"offset\" FROM events \
         WHERE \"offset\" <= ?2 AND julianday(ts) < julianday(?1) \
         ORDER BY \"offset\" LIMIT ?3)";
    let rows: usize = std::env::var("PRUNE_BENCH_ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1_000_000);
    let payload = "x".repeat(700);
    let report = |label: &str, sql: &str, trigger: bool, batch: usize| -> f64 {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bench.db");
        let store = Store::open(path.to_str().unwrap()).unwrap();
        if sql == LEGACY {
            store
                .conn
                .execute_batch("DROP INDEX idx_events_instant")
                .unwrap();
        }
        let tx = store.conn.unchecked_transaction().unwrap();
        {
            let mut ins = tx
                .prepare("INSERT INTO events (type, ts, tx_id, payload) VALUES ('fact.added', ?1, 0, ?2)")
                .unwrap();
            // 31 days of log, evenly spaced; the cutoff leaves one day eligible.
            for i in 0..rows {
                let off = i * 31 * 86_400 / rows;
                let (day, sec) = (off / 86_400, off % 86_400);
                let (month, dom) = if day < 30 {
                    (11, day + 1)
                } else {
                    (12, day - 29)
                };
                let ts = format!(
                    "2026-{month:02}-{dom:02}T{:02}:{:02}:{:02}Z",
                    sec / 3600,
                    sec / 60 % 60,
                    sec % 60
                );
                ins.execute(rusqlite::params![ts, payload]).unwrap();
            }
        }
        tx.commit().unwrap();
        if trigger {
            store.conn.execute_batch(
                "CREATE TABLE floor (type TEXT PRIMARY KEY, through_offset INTEGER NOT NULL);\
                 CREATE TRIGGER floor_t AFTER DELETE ON events BEGIN \
                   INSERT INTO floor (type, through_offset) VALUES (old.type, old.\"offset\") \
                   ON CONFLICT(type) DO UPDATE SET through_offset = MAX(through_offset, excluded.through_offset); END;",
            ).unwrap();
        }
        println!("{label} plan: {}", plan(&store, sql));
        let writer = parking_lot::FairMutex::new(store);
        let mut holds = Vec::new();
        let mut deleted = 0;
        let cutoff = "2026-11-02T00:00:00Z";
        loop {
            let guard = writer.lock();
            let t = std::time::Instant::now();
            let n = if sql == LEGACY {
                let safe: i64 = guard
                    .conn
                    .query_row(
                        "SELECT COALESCE(MIN(committed_offset), ?1) FROM consumers",
                        [i64::MAX],
                        |r| r.get(0),
                    )
                    .unwrap();
                guard
                    .conn
                    .execute(
                        sql,
                        rusqlite::params![cutoff, safe, i64::try_from(batch).unwrap()],
                    )
                    .unwrap()
            } else {
                guard.prune_events_batch(cutoff, batch).unwrap()
            };
            drop(guard);
            holds.push(t.elapsed().as_secs_f64() * 1000.0);
            deleted += n;
            if n < batch {
                break;
            }
        }
        assert_eq!(deleted, rows.div_ceil(31));
        let last = *holds.last().unwrap();
        let full = &holds[..holds.len() - 1];
        let max_full = full.iter().copied().fold(0.0, f64::max);
        let mean_full = full.iter().sum::<f64>() / full.len().max(1) as f64;
        println!(
            "{label:<28} rows={rows} batch={batch} batches={} full mean {mean_full:.1} ms max {max_full:.1} ms; last {last:.1} ms",
            holds.len()
        );
        last.max(max_full)
    };
    let indexed = super::root_prune_sql();
    report("legacy rowid scan", LEGACY, false, 2_000);
    report("indexed", &indexed, false, 2_000);
    let worst = report("indexed", &indexed, false, 500);
    report("legacy + per-row trigger", LEGACY, true, 2_000);
    let triggered = report("indexed + per-row trigger", &indexed, true, 500);
    assert!(triggered < 250.0, "triggered batch held {triggered:.1} ms");
    assert!(worst < 250.0, "one indexed batch held {worst:.1} ms");
}
