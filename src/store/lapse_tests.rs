use super::*;
use crate::store::Datum;
use crate::types::Op;

const XSD_DATE_TIME: &str = "http://www.w3.org/2001/XMLSchema#dateTime";
const STALE: &str = "http://example.org/pr/stale";
const ACTIVE: &str = "http://example.org/pr/active";

fn deadline(store: &Store, entity: &str, at: &str, op: Op, when: &str) -> Datum {
    Datum {
        entity: store.intern(entity).unwrap(),
        attribute: store.intern(EXPIRES_AT).unwrap(),
        value: Value::Typed {
            lexical: at.into(),
            datatype: XSD_DATE_TIME.into(),
        },
        valid_from: when.into(),
        valid_to: (op == Op::Retract).then(|| when.into()),
        op,
    }
}

fn set_deadline(store: &mut Store, entity: &str, at: &str, when: &str) {
    let d = deadline(store, entity, at, Op::Assert, when);
    store.transact(&[d], when, Some("test"), None).unwrap();
}

fn refresh(store: &mut Store, entity: &str, old: &str, new: &str, when: &str) {
    let ds = [
        deadline(store, entity, old, Op::Retract, when),
        deadline(store, entity, new, Op::Assert, when),
    ];
    store.transact(&ds, when, Some("test"), None).unwrap();
}

fn lapses(store: &Store) -> Vec<(String, String)> {
    let types = [LAPSE_EVENT.to_string()];
    store
        .events_after(0, 1_000, Some(&types), None)
        .unwrap()
        .into_iter()
        .map(|e| {
            let payload: serde_json::Value = serde_json::from_str(&e.payload).unwrap();
            (
                e.subject.unwrap(),
                payload["expires_at"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// A stale PR fires within one bound window; an active PR does not; a
/// repeated sweep never repeats the alert.
#[test]
fn a_stale_entity_lapses_once_and_an_active_one_never() {
    let mut store = Store::open_in_memory().unwrap();
    // Both PRs carry a 48h bound from their last activity on 12-17.
    set_deadline(
        &mut store,
        STALE,
        "2026-12-19T10:00:00Z",
        "2026-12-17T10:00:00Z",
    );
    set_deadline(
        &mut store,
        ACTIVE,
        "2026-12-19T10:00:00Z",
        "2026-12-17T10:00:00Z",
    );
    // Inside the window nothing has lapsed.
    assert_eq!(
        store
            .emit_lapses("2026-12-19T09:59:59Z", 100)
            .unwrap()
            .emitted,
        0
    );
    // The active PR makes progress on 12-18, pushing its bound out.
    refresh(
        &mut store,
        ACTIVE,
        "2026-12-19T10:00:00Z",
        "2026-12-20T10:00:00Z",
        "2026-12-18T10:00:00Z",
    );
    // One window past the stale PR's last activity it fires; the active does not.
    let sweep = store.emit_lapses("2026-12-19T10:00:00Z", 100).unwrap();
    assert_eq!(
        sweep,
        LapseSweep {
            emitted: 1,
            unparseable: 0
        }
    );
    assert_eq!(
        lapses(&store),
        vec![(STALE.to_string(), "2026-12-19T10:00:00Z".to_string())]
    );
    // Later sweeps never repeat it.
    assert_eq!(
        store
            .emit_lapses("2026-12-19T12:00:00Z", 100)
            .unwrap()
            .emitted,
        0
    );
    assert_eq!(lapses(&store).len(), 1);
}

/// A refreshed deadline is a new fact, so it fires again once it too passes;
/// an offset is honoured when comparing instants.
#[test]
fn a_refreshed_deadline_that_passes_fires_again() {
    let mut store = Store::open_in_memory().unwrap();
    set_deadline(
        &mut store,
        STALE,
        "2026-12-19T10:00:00Z",
        "2026-12-17T10:00:00Z",
    );
    assert_eq!(
        store
            .emit_lapses("2026-12-19T10:00:00Z", 10)
            .unwrap()
            .emitted,
        1
    );
    refresh(
        &mut store,
        STALE,
        "2026-12-19T10:00:00Z",
        "2026-12-21T12:00:00+02:00",
        "2026-12-19T11:00:00Z",
    );
    assert_eq!(
        store
            .emit_lapses("2026-12-21T09:59:59Z", 10)
            .unwrap()
            .emitted,
        0
    );
    assert_eq!(
        store
            .emit_lapses("2026-12-21T10:00:00Z", 10)
            .unwrap()
            .emitted,
        1
    );
    assert_eq!(lapses(&store).len(), 2);
}

/// Unparseable values are counted, never guessed; `limit` bounds one sweep and
/// the next sweep picks up the rest; a store without the predicate is a no-op.
#[test]
fn sweeps_are_bounded_and_refuse_to_guess() {
    let mut store = Store::open_in_memory().unwrap();
    assert_eq!(
        store.emit_lapses("2026-12-19T10:00:00Z", 10).unwrap(),
        LapseSweep::default()
    );
    for i in 0..3 {
        let e = format!("http://example.org/branch/{i}");
        set_deadline(
            &mut store,
            &e,
            "2026-12-01T00:00:00Z",
            "2026-11-24T00:00:00Z",
        );
    }
    set_deadline(&mut store, ACTIVE, "next tuesday", "2026-11-24T00:00:00Z");
    let first = store.emit_lapses("2026-12-19T10:00:00Z", 2).unwrap();
    assert_eq!(
        first,
        LapseSweep {
            emitted: 2,
            unparseable: 1
        }
    );
    let second = store.emit_lapses("2026-12-19T10:00:00Z", 2).unwrap();
    assert_eq!(second.emitted, 1);
    assert_eq!(lapses(&store).len(), 3);
    assert!(store.emit_lapses("not a time", 2).is_err());
}

/// Fired facts are skipped by fact identity (tx, entity, value), not by entity
/// or tx alone: one transaction can carry a passed and a later deadline for one
/// entity, and the same instant for several entities, and each fires once.
#[test]
fn one_transaction_with_several_deadlines_fires_each_fact_once() {
    let mut store = Store::open_in_memory().unwrap();
    let when = "2026-12-17T10:00:00Z";
    let ds = [
        deadline(&store, STALE, "2026-12-19T10:00:00Z", Op::Assert, when),
        deadline(&store, STALE, "2026-12-21T10:00:00Z", Op::Assert, when),
        deadline(&store, ACTIVE, "2026-12-19T10:00:00Z", Op::Assert, when),
    ];
    store.transact(&ds, when, Some("test"), None).unwrap();
    assert_eq!(
        store
            .emit_lapses("2026-12-19T10:00:00Z", 10)
            .unwrap()
            .emitted,
        2
    );
    assert_eq!(
        store
            .emit_lapses("2026-12-20T10:00:00Z", 10)
            .unwrap()
            .emitted,
        0
    );
    assert_eq!(
        store
            .emit_lapses("2026-12-21T10:00:00Z", 10)
            .unwrap()
            .emitted,
        1
    );
    let mut fired = lapses(&store);
    fired.sort();
    assert_eq!(
        fired,
        vec![
            (ACTIVE.to_string(), "2026-12-19T10:00:00Z".to_string()),
            (STALE.to_string(), "2026-12-19T10:00:00Z".to_string()),
            (STALE.to_string(), "2026-12-21T10:00:00Z".to_string()),
        ]
    );
    let marks: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM lapse_marks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(marks, 3);
}

const START: &str = "2026-12-17T10:00:00Z";
const DUE: &str = "2026-12-19T10:00:00Z";

#[test]
fn concurrent_expiry_change_invalidates_the_sweep_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lapse.db");
    let mut store = Store::open(path.to_str().unwrap()).unwrap();
    set_deadline(&mut store, STALE, DUE, START);

    // Close the fact from another WAL writer while the sweep reads it.
    // A stale read snapshot cannot be upgraded to write the lapse mark.
    let writer = rusqlite::Connection::open(path).unwrap();
    store
        .conn
        .create_scalar_function(
            "close_fact",
            1,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8,
            move |ctx| {
                let changed = writer.execute(
                    "UPDATE facts SET valid_to = ?1 WHERE tx = ?2 AND valid_to IS NULL",
                    params![DUE, ctx.get::<i64>(0)?],
                )?;
                Ok(changed == 1)
            },
        )
        .unwrap();
    store
        .conn
        .execute_batch(
            "CREATE TEMP VIEW facts AS SELECT * FROM main.facts WHERE close_fact(tx) = 1",
        )
        .unwrap();

    let result = store.emit_lapses(DUE, 1);
    store.conn.execute_batch("DROP VIEW temp.facts").unwrap();
    assert!(store.conn.is_autocommit());
    assert!(
        matches!(&result, Err(crate::Error::Sqlite(e))
            if e.sqlite_extended_error_code() == Some(rusqlite::ffi::SQLITE_BUSY_SNAPSHOT)),
        "expected stale snapshot refusal, got {result:?}"
    );
    assert_eq!(store.emit_lapses(DUE, 1).unwrap().emitted, 0);
    assert!(lapses(&store).is_empty());
}

#[test]
fn failed_mark_update_rolls_back_and_retry_replays_once_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("retry.db");
    let path = path.to_str().unwrap();
    let mut store = Store::open(path).unwrap();
    set_deadline(&mut store, STALE, DUE, START);
    let fact_tx = store.latest_tx_id().unwrap();
    store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER fail_offset BEFORE UPDATE OF event_offset ON lapse_marks
         BEGIN SELECT RAISE(ABORT, 'offset fault'); END;",
        )
        .unwrap();
    let error = store.emit_lapses(DUE, 1).unwrap_err();
    assert!(error.to_string().contains("offset fault"));
    assert!(store.conn.is_autocommit());
    assert!(lapses(&store).is_empty());
    store
        .conn
        .execute_batch("DROP TRIGGER fail_offset")
        .unwrap();
    assert_eq!(store.emit_lapses(DUE, 1).unwrap().emitted, 1);
    let types = [LAPSE_EVENT.to_string()];
    let events = store.events_after(0, 10, Some(&types), None).unwrap();
    assert_eq!(events.len(), 1);
    let payload: serde_json::Value = serde_json::from_str(&events[0].payload).unwrap();
    assert_eq!(payload["fact_tx"], fact_tx);
    drop(store);

    let reopened = Store::open(path).unwrap();
    assert_eq!(reopened.emit_lapses(DUE, 1).unwrap().emitted, 0);
    assert!(reopened.conn.is_autocommit());
    let replay = reopened.events_after(0, 10, Some(&types), None).unwrap();
    assert_eq!(replay.len(), 1);
    assert_eq!(replay[0].offset, events[0].offset);
    assert_eq!(replay[0].payload, events[0].payload);
}

#[test]
fn selection_failure_and_empty_sweep_leave_the_callers_transaction_intact() {
    let mut store = Store::open_in_memory().unwrap();
    set_deadline(&mut store, STALE, DUE, START);
    store
        .conn
        .execute_batch("CREATE TEMP VIEW facts AS SELECT 1")
        .unwrap();
    assert!(store.emit_lapses(DUE, 1).is_err());
    assert!(store.conn.is_autocommit());

    store.conn.execute_batch("BEGIN").unwrap();
    assert!(store.emit_lapses(DUE, 1).is_err());
    assert!(!store.conn.is_autocommit());
    store.conn.execute_batch("DROP VIEW temp.facts").unwrap();
    assert_eq!(store.emit_lapses(START, 1).unwrap().emitted, 0);
    assert_eq!(store.emit_lapses(DUE, 1).unwrap().emitted, 1);
    store.conn.execute_batch("ROLLBACK").unwrap();
    assert!(lapses(&store).is_empty());
}

#[test]
fn ownership_refusal_precedes_selection_but_zero_limit_remains_a_noop() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("owned.db");
    let p = path.to_str().unwrap();
    drop(Store::open(p).unwrap());
    Store::adopt(p).unwrap();
    let mut store = Store::open(p).unwrap();
    set_deadline(&mut store, STALE, DUE, START);
    std::fs::remove_file(path.with_extension("db.ownership.json")).unwrap();
    assert_eq!(store.emit_lapses(DUE, 0).unwrap(), LapseSweep::default());
    assert!(store.emit_lapses(DUE, 1).is_err());
    assert!(store.conn.is_autocommit());
}

#[test]
fn deferred_constraint_failure_at_release_does_not_leave_a_transaction() {
    let mut store = Store::open_in_memory().unwrap();
    set_deadline(&mut store, STALE, DUE, START);
    store
        .conn
        .execute_batch(
            "PRAGMA foreign_keys = ON;
         CREATE TEMP TABLE parent(id INTEGER PRIMARY KEY);
         CREATE TEMP TABLE child(id INTEGER REFERENCES parent DEFERRABLE INITIALLY DEFERRED);
         CREATE TEMP TRIGGER fail_commit AFTER INSERT ON lapse_marks
         BEGIN INSERT INTO child VALUES (1); END;",
        )
        .unwrap();
    let error = store.emit_lapses(DUE, 1).unwrap_err();
    assert!(error.to_string().contains("FOREIGN KEY"));
    assert!(store.conn.is_autocommit());
    assert!(lapses(&store).is_empty());
    store
        .conn
        .execute_batch("DROP TRIGGER fail_commit")
        .unwrap();
    assert_eq!(store.emit_lapses(DUE, 1).unwrap().emitted, 1);
}

/// Each lapse carries its own event id beside `fact_tx`, so two lapses from
/// one transaction stay distinct, and the id is stable on every re-read.
#[test]
fn each_lapse_has_a_stable_event_id_beside_fact_tx() {
    let mut store = Store::open_in_memory().unwrap();
    let when = "2026-12-17T10:00:00Z";
    let ds = [
        deadline(&store, STALE, "2026-12-19T10:00:00Z", Op::Assert, when),
        deadline(&store, ACTIVE, "2026-12-19T10:00:00Z", Op::Assert, when),
    ];
    store.transact(&ds, when, Some("test"), None).unwrap();
    store.emit_lapses("2026-12-19T10:00:00Z", 10).unwrap();
    let read = |store: &Store| -> Vec<(String, i64)> {
        let types = [LAPSE_EVENT.to_string()];
        store
            .events_after(0, 10, Some(&types), None)
            .unwrap()
            .into_iter()
            .map(|e| {
                let p: serde_json::Value = serde_json::from_str(&e.payload).unwrap();
                (
                    p["event_id"].as_str().unwrap().to_string(),
                    p["fact_tx"].as_i64().unwrap(),
                )
            })
            .collect()
    };
    let first = read(&store);
    assert_eq!(first.len(), 2);
    assert_eq!(first[0].1, first[1].1, "one asserting transaction");
    assert_ne!(first[0].0, first[1].0, "distinct event ids");
    assert_eq!(first[0].0.len(), 36, "a UUID: {}", first[0].0);
    store.emit_lapses("2026-12-20T10:00:00Z", 10).unwrap();
    assert_eq!(read(&store), first, "stable across sweeps and reads");
}
