use super::*;
use crate::store::attested_write::census_observer::{Observer, TEST_OBSERVER};
use crate::store::attested_write::tests::{proposal, ready, sign};
use crate::verdict_schemes::webauthn_tests::Authenticator;
use std::sync::Arc;

pub(super) fn private_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

struct Armed;
impl Drop for Armed {
    fn drop(&mut self) {
        TEST_OBSERVER.with(|s| s.replace(None));
    }
}

fn batch(n: usize) -> (Store, Vec<Capture>) {
    let auth = Authenticator::es256();
    let mut store = ready(&auth);
    let observer = Arc::new(Observer::prepare_native_capture(&store, 7).unwrap());
    TEST_OBSERVER.with(|s| assert!(s.replace(Some(observer.clone())).is_none()));
    let _armed = Armed;
    let mut captures = Vec::new();
    for i in 0..n {
        let mut p = proposal("private native value");
        p.datums[0].s = format!("urn:example:slot:{i}");
        p.expect[1].s = p.datums[0].s.clone();
        let challenge = store.attest_challenge(&p).unwrap();
        store
            .attest_commit(
                &challenge.nonce,
                &sign(&auth, &challenge, (i + 1) as u32).as_assertion(),
            )
            .unwrap();
        let super::super::Read::Capture(capture) = observer.try_take_native() else {
            panic!("capture");
        };
        captures.push(*capture);
    }
    (store, captures)
}

pub(super) fn binding(store: &Store) -> Binding {
    Binding {
        store_id: store.store_id().unwrap(),
        log_epoch: store.log_epoch().unwrap(),
        generation: 7,
        source_revision: "0123456789012345678901234567890123456789".into(),
    }
}

#[test]
fn coalesced_wake_reopen_and_lost_ack_are_exactly_once() {
    let (store, captures) = batch(3);
    let dir = private_dir();
    let path = dir.path().join("sink.db");
    let refs: Vec<_> = captures.iter().collect();
    let mut sink = Ledger::open(&path, binding(&store)).unwrap();
    assert_eq!(sink.consume(&store, &refs).unwrap(), Outcome::Committed(3));
    let position = sink.position().unwrap();
    drop(sink); // committed, but the producer never receives an acknowledgement
    let mut sink = Ledger::open(&path, binding(&store)).unwrap();
    assert_eq!(sink.consume(&store, &refs).unwrap(), Outcome::Committed(0));
    assert_eq!(sink.position().unwrap(), position);
    assert_eq!(
        sink.totals().unwrap(),
        Totals {
            receipts: 3,
            unclassified: 3,
            ..Totals::default()
        }
    );
    let payload: Vec<u8> = sink
        .conn
        .query_row("SELECT payload FROM records LIMIT 1", [], |r| r.get(0))
        .unwrap();
    let text = String::from_utf8(payload).unwrap();
    assert!(text.contains("capture-observed"));
    assert!(text.contains("preimage-not-materialized"));
    assert!(!text.contains("private native value"));
    assert!(store.conn.is_autocommit());
}

#[test]
fn missing_capture_is_ambiguous_not_a_complete_enrolled_gap() {
    let (store, captures) = batch(3);
    let dir = private_dir();
    let mut sink = Ledger::open(&dir.path().join("sink.db"), binding(&store)).unwrap();
    assert_eq!(
        sink.consume(&store, &[&captures[0]]).unwrap(),
        Outcome::Committed(3)
    );
    assert_eq!(
        sink.totals().unwrap(),
        Totals {
            receipts: 3,
            unclassified: 1,
            ambiguous: 2,
            quarantined: 0
        }
    );
    // A late capture does not rewrite an already retained ambiguous disposition.
    assert_eq!(
        sink.consume(&store, &[&captures[1]]).unwrap(),
        Outcome::Quarantined
    );
    assert_eq!(sink.totals().unwrap().ambiguous, 2);
}

#[test]
fn changed_native_payload_is_quarantined_without_cursor_or_aggregate_change() {
    let (store, mut captures) = batch(1);
    let dir = private_dir();
    let mut sink = Ledger::open(&dir.path().join("sink.db"), binding(&store)).unwrap();
    sink.consume(&store, &[&captures[0]]).unwrap();
    let position = sink.position().unwrap();
    Arc::make_mut(&mut captures[0].incoming)[0].value =
        crate::types::Value::Str("tampered private bytes".into());
    assert_eq!(
        sink.consume(&store, &[&captures[0]]).unwrap(),
        Outcome::Quarantined
    );
    assert_eq!(
        sink.consume(&store, &[&captures[0]]).unwrap(),
        Outcome::Quarantined
    );
    assert_eq!(sink.position().unwrap(), position);
    assert_eq!(
        sink.totals().unwrap(),
        Totals {
            receipts: 1,
            unclassified: 1,
            quarantined: 1,
            ambiguous: 0
        }
    );
}

#[test]
fn sink_statement_failure_rolls_back_record_cursor_gap_and_aggregate_together() {
    let (store, captures) = batch(3);
    let dir = private_dir();
    let path = dir.path().join("sink.db");
    let mut sink = Ledger::open(&path, binding(&store)).unwrap();
    sink.conn.execute_batch("CREATE TRIGGER fail_cursor BEFORE UPDATE ON cursor BEGIN SELECT RAISE(ABORT,'fixture sink failure'); END;").unwrap();
    assert!(sink.consume(&store, &[&captures[0]]).is_err());
    assert_eq!(sink.totals().unwrap(), Totals::default());
    assert_eq!(sink.position().unwrap(), Position::default());
    assert_eq!(
        sink.conn
            .query_row("SELECT COUNT(*) FROM records", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    sink.conn.execute_batch("DROP TRIGGER fail_cursor").unwrap();
    assert_eq!(
        sink.consume(&store, &[&captures[0]]).unwrap(),
        Outcome::Committed(3)
    );
}

#[test]
fn connection_death_before_commit_rolls_back_on_reopen() {
    let (store, _) = batch(1);
    let dir = private_dir();
    let path = dir.path().join("sink.db");
    let sink = Ledger::open(&path, binding(&store)).unwrap();
    sink.conn
        .execute_batch(
            "BEGIN IMMEDIATE;
        INSERT INTO records VALUES(1,'fixture-nonce',x'01','ambiguous-missing-capture');
        UPDATE cursor SET tx=1,nonce='fixture-nonce';
        UPDATE totals SET receipts=1,ambiguous=1;",
        )
        .unwrap();
    drop(sink); // connection dies with all three writes uncommitted
    let sink = Ledger::open(&path, binding(&store)).unwrap();
    assert_eq!(sink.position().unwrap(), Position::default());
    assert_eq!(sink.totals().unwrap(), Totals::default());
    assert_eq!(
        sink.conn
            .query_row("SELECT COUNT(*) FROM records", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn missing_or_changed_cursor_history_refuses_without_sink_changes() {
    let (store, captures) = batch(1);
    let dir = private_dir();
    let mut sink = Ledger::open(&dir.path().join("sink.db"), binding(&store)).unwrap();
    sink.consume(&store, &[&captures[0]]).unwrap();
    let totals = sink.totals().unwrap();
    store
        .conn
        .execute(
            "DELETE FROM attest_receipts WHERE nonce=?1",
            [&captures[0].nonce],
        )
        .unwrap();
    assert!(sink.consume(&store, &[]).is_err());
    assert_eq!(sink.totals().unwrap(), totals);
    assert!(store.conn.is_autocommit());
}

#[test]
fn missing_range_index_refuses_instead_of_falling_back_to_scan() {
    let (store, _) = batch(1);
    let dir = private_dir();
    let mut sink = Ledger::open(&dir.path().join("sink.db"), binding(&store)).unwrap();
    let plan:String = store.conn.query_row("EXPLAIN QUERY PLAN SELECT tx,nonce FROM attest_receipts INDEXED BY attest_receipts_source_order WHERE (tx,nonce)>(0,'') AND tx>0 ORDER BY tx,nonce LIMIT 64",[],|r|r.get(3)).unwrap();
    assert!(plan.contains("attest_receipts_source_order"));
    assert!(plan.contains("SEARCH"));
    store
        .conn
        .execute_batch("DROP INDEX attest_receipts_source_order")
        .unwrap();
    assert!(sink.consume(&store, &[]).is_err());
    assert_eq!(sink.totals().unwrap(), Totals::default());
}

#[test]
fn scope_generation_source_and_active_snapshot_mismatch_refuse() {
    let (store, captures) = batch(1);
    let dir = private_dir();
    let path = dir.path().join("sink.db");
    let mut sink = Ledger::open(&path, binding(&store)).unwrap();
    let mut changed = binding(&store);
    changed.generation = 8;
    assert!(Ledger::open(&path, changed).is_err());
    captures[0].verify_receipt(&store, 7).unwrap();
    sink.binding.generation = 8;
    assert!(sink.consume(&store, &[&captures[0]]).is_err());
    sink.binding.generation = 7;
    let snapshot = store.conn.unchecked_transaction().unwrap();
    assert!(sink.consume(&store, &[]).is_err());
    drop(snapshot);
    store.mint_log_epoch("fixture source drift").unwrap();
    assert!(sink.consume(&store, &[]).is_err());
    assert_eq!(sink.totals().unwrap(), Totals::default());
}

#[test]
fn stale_page_and_duplicate_capture_refuse() {
    let (store, captures) = batch(1);
    let dir = private_dir();
    let mut sink = Ledger::open(&dir.path().join("sink.db"), binding(&store)).unwrap();
    let page = source::read(&store, &binding(&store), Position::default(), &[]).unwrap();
    assert!(sink.consume(&store, &[&captures[0], &captures[0]]).is_err());
    sink.consume(&store, &[]).unwrap();
    assert!(sink.commit(&page).is_err());
    assert_eq!(sink.totals().unwrap().receipts, 1);
}

#[test]
fn physical_capacity_refuses_without_consuming_source_capture() {
    let (store, captures) = batch(64);
    let dir = private_dir();
    let mut sink = Ledger::open(&dir.path().join("sink.db"), binding(&store)).unwrap();
    let pages: i64 = sink
        .conn
        .query_row("PRAGMA page_count", [], |r| r.get(0))
        .unwrap();
    sink.conn
        .pragma_update(None, "max_page_count", pages)
        .unwrap();
    let refs: Vec<_> = captures.iter().collect();
    assert!(sink.consume(&store, &refs).is_err());
    assert_eq!(sink.totals().unwrap(), Totals::default());
    assert_eq!(sink.position().unwrap(), Position::default());
    assert_eq!(
        sink.conn
            .query_row("SELECT COUNT(*) FROM records", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    captures[0].verify_receipt(&store, 7).unwrap();
}

#[test]
fn foreign_database_is_not_modified_and_unsafe_paths_refuse() {
    let (store, _) = batch(1);
    let dir = private_dir();
    let path = dir.path().join("foreign.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE untouched(value); INSERT INTO untouched VALUES(7)")
        .unwrap();
    drop(conn);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let before = std::fs::read(&path).unwrap();
    assert!(Ledger::open(&path, binding(&store)).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    #[cfg(unix)]
    {
        let link = dir.path().join("link.db");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(Ledger::open(&link, binding(&store)).is_err());
    }
}

#[test]
fn forged_retained_hash_and_oversized_history_refuse_without_a_partial_page() {
    let (store, captures) = batch(1);
    let dir = private_dir();
    let mut sink = Ledger::open(&dir.path().join("sink.db"), binding(&store)).unwrap();
    let (mut receipt, _) = store.attest_receipt(&captures[0].nonce).unwrap().unwrap();
    receipt.content_hash = "not-the-signed-content".into();
    store
        .conn
        .execute(
            "UPDATE attest_receipts SET data=?1 WHERE nonce=?2",
            params![serde_json::to_vec(&receipt).unwrap(), captures[0].nonce],
        )
        .unwrap();
    assert!(sink.consume(&store, &[]).is_err());
    assert_eq!(sink.totals().unwrap(), Totals::default());
    store
        .conn
        .execute(
            "UPDATE attest_receipts SET data=zeroblob(4194305) WHERE nonce=?1",
            [&captures[0].nonce],
        )
        .unwrap();
    assert!(sink.consume(&store, &[]).is_err());
    assert_eq!(sink.position().unwrap(), Position::default());
}

#[test]
fn expired_source_budget_refuses_and_clears_sqlite_progress_handler() {
    let (store, _) = batch(1);
    assert!(source::expired_read(&store, &binding(&store)).is_err());
    assert!(store.conn.is_autocommit());
    // The expired handler must not poison the next request on this connection.
    let sum:i64 = store.conn.query_row("WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<10000) SELECT SUM(x) FROM n",[],|r|r.get(0)).unwrap();
    assert_eq!(sum, 50005000);
}

#[test]
fn bounded_pages_follow_pairs_not_one_wake_or_all_integer_transactions() {
    let (store, _) = batch(65);
    // Null-tx settlements do not belong to the positive-data cursor.
    store
        .conn
        .execute(
            "INSERT INTO attest_receipts VALUES('receipt-only',x'00',NULL)",
            [],
        )
        .unwrap();
    let dir = private_dir();
    let mut sink = Ledger::open(&dir.path().join("sink.db"), binding(&store)).unwrap();
    assert_eq!(sink.consume(&store, &[]).unwrap(), Outcome::Committed(64));
    assert_eq!(sink.consume(&store, &[]).unwrap(), Outcome::Committed(1));
    assert_eq!(sink.consume(&store, &[]).unwrap(), Outcome::Committed(0));
    assert_eq!(
        sink.totals().unwrap(),
        Totals {
            receipts: 65,
            ambiguous: 65,
            ..Totals::default()
        }
    );
}

pub(super) fn crash_point(phase: &str) {
    if std::env::var("QUIPU_SHADOW_LEDGER_CRASH_PHASE").as_deref() == Ok(phase) {
        std::process::exit(23); // no Rust destructors or SQLite connection close
    }
}

fn crash_binding() -> Binding {
    Binding {
        store_id: "fixture-store".into(),
        log_epoch: "fixture-epoch".into(),
        generation: 7,
        source_revision: "0123456789012345678901234567890123456789".into(),
    }
}

#[test]
fn process_death_fixture() {
    let Some(path) = std::env::var_os("QUIPU_SHADOW_LEDGER_CRASH_PATH") else {
        return;
    };
    let mut sink = Ledger::open(Path::new(&path), crash_binding()).unwrap();
    sink.commit(&Page {
        start: Position::default(),
        records: vec![Record {
            position: Position {
                tx: 17,
                nonce: "fixture-nonce".into(),
            },
            payload: b"fixture canonical record".to_vec(),
            kind: "ambiguous-missing-capture",
            context: None,
        }],
    })
    .unwrap();
    panic!("crash hook did not terminate fixture");
}

#[test]
fn abrupt_process_death_before_and_after_actual_commit_preserves_atomicity() {
    for phase in ["before", "after"] {
        let dir = private_dir();
        let path = dir.path().join("sink.db");
        drop(Ledger::open(&path, crash_binding()).unwrap());
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","store::attested_write::census_observer::native::durable::tests::process_death_fixture","--nocapture"])
            .env("QUIPU_SHADOW_LEDGER_CRASH_PATH",&path)
            .env("QUIPU_SHADOW_LEDGER_CRASH_PHASE",phase).status().unwrap();
        assert_eq!(status.code(), Some(23));
        let sink = Ledger::open(&path, crash_binding()).unwrap();
        let expected = i64::from(phase == "after");
        assert_eq!(sink.totals().unwrap().receipts, expected);
        assert_eq!(sink.totals().unwrap().ambiguous, expected);
        assert_eq!(sink.position().unwrap().tx, 17 * expected);
        assert_eq!(
            sink.conn
                .query_row("SELECT COUNT(*) FROM records", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            expected
        );
    }
}

thread_local! {
    static SINK_STATEMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn active_source_writer_refuses_before_even_reading_sink_cursor() {
    let (store, _) = batch(1);
    let dir = private_dir();
    let mut sink = Ledger::open(&dir.path().join("sink.db"), binding(&store)).unwrap();
    SINK_STATEMENTS.with(|n| n.set(0));
    sink.conn.trace_v2(
        rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
        Some(|event| {
            if matches!(event, rusqlite::trace::TraceEvent::Stmt(_, _)) {
                SINK_STATEMENTS.with(|n| n.set(n.get() + 1));
            }
        }),
    );
    store.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(sink.consume(&store, &[]).is_err());
    assert_eq!(SINK_STATEMENTS.with(std::cell::Cell::get), 0);
    store.conn.execute_batch("ROLLBACK").unwrap();
    sink.conn
        .trace_v2(rusqlite::trace::TraceEventCodes::empty(), None);
    assert_eq!(sink.consume(&store, &[]).unwrap(), Outcome::Committed(1));
}

#[test]
fn changed_retained_receipt_metadata_is_not_an_identical_replay() {
    let (store, captures) = batch(1);
    let dir = private_dir();
    let mut sink = Ledger::open(&dir.path().join("sink.db"), binding(&store)).unwrap();
    sink.consume(&store, &[&captures[0]]).unwrap();
    let (mut receipt, _) = store.attest_receipt(&captures[0].nonce).unwrap().unwrap();
    // Native identity and signed proposal stay identical; retained receipt
    // metadata still changed and must not silently deduplicate as equal bytes.
    receipt.recorded_at -= 1;
    store
        .conn
        .execute(
            "UPDATE attest_receipts SET data=?1 WHERE nonce=?2",
            params![serde_json::to_vec(&receipt).unwrap(), captures[0].nonce],
        )
        .unwrap();
    captures[0].verify_receipt(&store, 7).unwrap();
    assert_eq!(
        sink.consume(&store, &[&captures[0]]).unwrap(),
        Outcome::Quarantined
    );
    assert_eq!(sink.totals().unwrap().receipts, 1);
    assert_eq!(sink.totals().unwrap().quarantined, 1);
}

#[test]
fn lost_ack_replay_reserves_page_space_when_more_receipts_are_pending() {
    let (store, captures) = batch(65);
    let dir = private_dir();
    let mut sink = Ledger::open(&dir.path().join("sink.db"), binding(&store)).unwrap();
    let refs: Vec<_> = captures[..64].iter().collect();
    assert_eq!(sink.consume(&store, &refs).unwrap(), Outcome::Committed(64));
    // The first acknowledgement is lost, and receipt65 is already pending.
    assert_eq!(sink.consume(&store, &refs).unwrap(), Outcome::Committed(0));
    assert_eq!(
        sink.consume(&store, &[&captures[64]]).unwrap(),
        Outcome::Committed(1)
    );
    assert_eq!(
        sink.totals().unwrap(),
        Totals {
            receipts: 65,
            unclassified: 65,
            ..Totals::default()
        }
    );
}
