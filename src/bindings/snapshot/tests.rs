use super::*;
use serde_json::json;

fn replica() -> (Engine, String, String) {
    let source = crate::bindings::tests::record_source();
    let mut engine = Engine::open_in_memory().unwrap();
    let pages = crate::bindings::tests::feed_of(&source);
    for page in &pages {
        engine
            .replica_apply_frame("quipu.changes", page, 10)
            .unwrap();
    }
    let progress = engine.replica_progress();
    let expected = json!({"store_id":progress["store_id"], "log_epoch":progress["log_epoch"], "scope":"consumer-retained/all"}).to_string();
    (engine, expected, pages.last().unwrap().clone())
}

#[test]
fn snapshot_roundtrip_retains_facts_cursor_and_read_only_but_not_freshness() {
    let (mut engine, expected, page) = replica();
    let query = json!({"query":"SELECT ?s ?p ?o WHERE { ?s ?p ?o }"});
    let before = engine.invoke("quipu_query", &query).unwrap();
    let snapshot = engine
        .replica_export_snapshot(&expected, MAX_SNAPSHOT_BYTES)
        .unwrap();
    let mut reopened = Engine::replica_open_snapshot(
        &snapshot.bytes,
        &snapshot.receipt,
        &expected,
        MAX_SNAPSHOT_BYTES,
    )
    .unwrap();
    assert_eq!(reopened.replica_progress(), engine.replica_progress());
    #[cfg(feature = "shacl")]
    assert!(reopened.store.shacl_config_mut().validate_on_write);
    assert_eq!(reopened.invoke("quipu_query", &query).unwrap(), before);
    assert_eq!(reopened.replica_freshness(20)["bounded"], false);
    assert_eq!(
        reopened.replica_freshness(20)["last_frame_age_ms"],
        serde_json::Value::Null
    );
    assert_eq!(
        reopened
            .replica_apply_frame("quipu.changes", &page, 30)
            .unwrap()["kind"],
        "duplicate"
    );
    assert_eq!(
        reopened.invoke("quipu_knot", &json!({})).unwrap_err().code,
        "read_only_replica"
    );
}

#[test]
fn failed_first_export_does_not_bind_scope() {
    let (mut engine, expected, _) = replica();
    let progress = engine.replica_progress();
    assert!(engine.replica_export_snapshot(&expected, 1).is_err());
    assert!(engine.store.conn.is_autocommit());
    assert_eq!(engine.replica_progress(), progress);

    let other = expected.replace("consumer-retained/all", "different-scope");
    let snapshot = engine
        .replica_export_snapshot(&other, MAX_SNAPSHOT_BYTES)
        .unwrap();
    let reopened = Engine::replica_open_snapshot(
        &snapshot.bytes,
        &snapshot.receipt,
        &other,
        MAX_SNAPSHOT_BYTES,
    )
    .unwrap();
    assert_eq!(reopened.replica_progress(), progress);
    assert!(
        engine
            .replica_export_snapshot(&expected, MAX_SNAPSHOT_BYTES)
            .is_err()
    );
}

#[test]
fn snapshots_refuse_wrong_source_scope_receipt_and_bytes() {
    let (mut engine, expected, _) = replica();
    let snapshot = engine
        .replica_export_snapshot(&expected, MAX_SNAPSHOT_BYTES)
        .unwrap();
    for field in ["store_id", "log_epoch", "scope"] {
        let mut wrong: serde_json::Value = serde_json::from_str(&expected).unwrap();
        wrong[field] = json!("wrong");
        assert!(
            Engine::replica_open_snapshot(
                &snapshot.bytes,
                &snapshot.receipt,
                &wrong.to_string(),
                MAX_SNAPSHOT_BYTES
            )
            .is_err()
        );
    }
    for field in ["source_tx", "coverage", "engine_version", "extra"] {
        let mut wrong: serde_json::Value = serde_json::from_str(&snapshot.receipt).unwrap();
        wrong[field] = json!(123);
        assert!(
            Engine::replica_open_snapshot(
                &snapshot.bytes,
                &wrong.to_string(),
                &expected,
                MAX_SNAPSHOT_BYTES
            )
            .is_err()
        );
    }
    let mut bytes = snapshot.bytes.clone();
    bytes[100] ^= 1;
    assert!(
        Engine::replica_open_snapshot(&bytes, &snapshot.receipt, &expected, MAX_SNAPSHOT_BYTES)
            .is_err()
    );
    assert!(
        Engine::replica_open_snapshot(
            &snapshot.bytes[..100],
            &snapshot.receipt,
            &expected,
            MAX_SNAPSHOT_BYTES
        )
        .is_err()
    );
    assert!(
        Engine::replica_open_snapshot(&snapshot.bytes, &snapshot.receipt, &expected, 100).is_err()
    );
    assert!(engine.replica_export_snapshot(&expected, 1).is_err());
    assert!(
        engine
            .replica_export_snapshot(&expected, MAX_SNAPSHOT_BYTES + 1)
            .is_err()
    );
}

#[test]
fn export_refuses_unestablished_or_partial_replica_and_scope_relabelling() {
    let (mut engine, expected, _) = replica();
    let Err(error) = Engine::open_in_memory()
        .unwrap()
        .replica_export_snapshot(&expected, MAX_SNAPSHOT_BYTES)
    else {
        panic!("ordinary writable store must refuse");
    };
    assert!(error.to_string().contains("not a read-only replica"));
    engine
        .store
        .conn
        .execute_batch("SAVEPOINT partial")
        .unwrap();
    assert!(
        engine
            .replica_export_snapshot(&expected, MAX_SNAPSHOT_BYTES)
            .is_err()
    );
    engine
        .store
        .conn
        .execute_batch("ROLLBACK TO partial; RELEASE partial")
        .unwrap();
    engine
        .replica_export_snapshot(&expected, MAX_SNAPSHOT_BYTES)
        .unwrap();
    let other = expected.replace("consumer-retained/all", "different-scope");
    assert!(
        engine
            .replica_export_snapshot(&other, MAX_SNAPSHOT_BYTES)
            .is_err()
    );
}

#[test]
fn buffered_chunk_blocks_export_even_when_sqlite_is_autocommit() {
    let (mut engine, expected, _) = replica();
    let tx = engine.replica_progress()["source_tx"].as_i64().unwrap();
    let begin = json!({"source_tx":tx+1,"since":tx,"parts":1,"records":1,"digest":"pending"});
    assert_eq!(
        engine
            .replica_apply_frame("quipu.changes.begin", &begin.to_string(), 20)
            .unwrap()["kind"],
        "buffered"
    );
    assert!(engine.store.conn.is_autocommit());
    assert!(
        engine
            .replica_export_snapshot(&expected, MAX_SNAPSHOT_BYTES)
            .is_err()
    );
}

#[test]
fn coverage_only_empty_scope_and_large_integer_watermark_survive_without_freshness() {
    let mut engine = Engine::open_in_memory().unwrap();
    let applier = crate::applier::Applier::open(&engine.store).unwrap();
    engine.replica = Some(applier);
    // Fixture models an already-verified, persisted coverage-only boundary.
    // This does not claim that caller metadata authenticates a source.
    engine
        .store
        .conn
        .execute(
            "INSERT INTO replica_coverage VALUES (1,'s','e',9007199254740993)",
            [],
        )
        .unwrap();
    let expected = r#"{"store_id":"s","log_epoch":"e","scope":"empty"}"#;
    let snap = engine
        .replica_export_snapshot(expected, MAX_SNAPSHOT_BYTES)
        .unwrap();
    assert!(snap.receipt.contains("9007199254740993"));
    let reopened =
        Engine::replica_open_snapshot(&snap.bytes, &snap.receipt, expected, MAX_SNAPSHOT_BYTES)
            .unwrap();
    assert_eq!(reopened.replica_progress(), serde_json::Value::Null);
    assert_eq!(
        reopened.replica_freshness(1)["coverage"],
        json!(9007199254740993_i64)
    );
    assert_eq!(reopened.replica_freshness(1)["bounded"], false);
    for field in ["coverage", "source_tx"] {
        let mut missing: serde_json::Value = serde_json::from_str(&snap.receipt).unwrap();
        missing.as_object_mut().unwrap().remove(field);
        assert!(
            Engine::replica_open_snapshot(
                &snap.bytes,
                &missing.to_string(),
                expected,
                MAX_SNAPSHOT_BYTES
            )
            .is_err()
        );
    }
}

#[test]
fn reopened_replica_catches_up_through_the_same_applier() {
    let mut source = crate::bindings::tests::record_source();
    let mut engine = Engine::open_in_memory().unwrap();
    for p in crate::bindings::tests::feed_of(&source) {
        engine.replica_apply_frame("quipu.changes", &p, 1).unwrap();
    }
    let cursor = engine.replica_progress();
    let expected =
        json!({"store_id":cursor["store_id"],"log_epoch":cursor["log_epoch"],"scope":"all"})
            .to_string();
    let snap = engine
        .replica_export_snapshot(&expected, MAX_SNAPSHOT_BYTES)
        .unwrap();
    let mut reopened =
        Engine::replica_open_snapshot(&snap.bytes, &snap.receipt, &expected, MAX_SNAPSHOT_BYTES)
            .unwrap();
    let datum = crate::store::Datum {
        entity: source.intern("urn:r2").unwrap(),
        attribute: source.intern("urn:p").unwrap(),
        value: crate::types::Value::Int(42),
        valid_from: "2026-11-28T00:00:00Z".into(),
        valid_to: None,
        op: crate::types::Op::Assert,
    };
    source
        .transact(&[datum], "2026-11-28T00:00:00Z", None, None)
        .unwrap();
    let page = source
        .changes_after(
            cursor["source_tx"].as_i64().unwrap(),
            10,
            crate::store::changes::Capture::OldAndNewValues,
            None,
        )
        .unwrap()
        .to_json()
        .to_string();
    assert_eq!(
        reopened
            .replica_apply_frame("quipu.changes", &page, 2)
            .unwrap()["kind"],
        "applied"
    );
    assert_eq!(
        reopened.replica_progress()["source_tx"],
        source.latest_tx_id().unwrap()
    );
    assert_eq!(reopened.replica_freshness(3)["bounded"], false);
    let query = json!({"query":"SELECT ?s ?p ?o WHERE { ?s ?p ?o } ORDER BY ?s ?p ?o"});
    assert_eq!(
        reopened.invoke("quipu_query", &query).unwrap(),
        crate::tool_query(&source, &query).unwrap()
    );
    // A rejected persistence update leaves the old complete snapshot intact.
    let again =
        Engine::replica_open_snapshot(&snap.bytes, &snap.receipt, &expected, MAX_SNAPSHOT_BYTES)
            .unwrap();
    assert_eq!(again.replica_progress(), cursor);
}
