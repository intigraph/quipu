//! Offline adversarial tests for the exact-receipt evidence reader.
use super::*;
use crate::Op;
use crate::store::Datum;
use crate::transaction_auth::{Identity, with_identity};

const GRAPH: &str = "urn:graph:evidence";
const RECEIPT: &str = "urn:p:receipt";
const RESULT: &str = "urn:p:result";
const REVISION: &str = "urn:p:targetRevision";
const TRUSTED: &str = "urn:crew:executor";
const T0: &str = "2026-12-01T00:00:00Z";
const T1: &str = "2026-12-02T00:00:00Z";
const NOW: &str = "2026-12-03T00:00:00Z";

fn who(principal: &str) -> Option<Identity> {
    Some(Identity {
        principal: principal.into(),
        credential_id: Some("cred".into()),
        auth_class: "named_bearer".into(),
        attestation: Default::default(),
    })
}

fn datum(store: &Store, e: &str, a: &str, v: &str, at: &str, op: Op) -> Datum {
    Datum {
        entity: store.intern(e).unwrap(),
        attribute: store.intern(a).unwrap(),
        value: Value::Str(v.into()),
        valid_from: at.into(),
        valid_to: None,
        op,
    }
}

fn write(store: &mut Store, writer: Option<&str>, graph: &str, rows: &[(&str, &str, &str)]) -> i64 {
    write_at(store, writer, graph, rows, T1, Op::Assert)
}

fn write_at(
    store: &mut Store,
    writer: Option<&str>,
    graph: &str,
    rows: &[(&str, &str, &str)],
    at: &str,
    op: Op,
) -> i64 {
    let datums: Vec<_> = rows
        .iter()
        .map(|(e, a, v)| datum(store, e, a, v, at, op))
        .collect();
    let g = if graph.is_empty() {
        0
    } else {
        store.graph_create(graph).unwrap()
    };
    with_identity(writer.and_then(who), || {
        store
            .transact_to_graph(&datums, at, Some(TRUSTED), None, g)
            .unwrap()
    })
}

fn evidence(run: &str, result: &str, revision: &str) -> [(String, &'static str, String); 3] {
    let e = format!("urn:run:{run}");
    [
        (e.clone(), RECEIPT, format!("rcpt-{run}")),
        (e.clone(), RESULT, result.into()),
        (e, REVISION, revision.into()),
    ]
}

fn rows<'a>(owned: &'a [(String, &'static str, String)]) -> Vec<(&'a str, &'static str, &'a str)> {
    owned
        .iter()
        .map(|(e, a, v)| (e.as_str(), *a, v.as_str()))
        .collect()
}

fn seeded() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    write(
        &mut store,
        Some(TRUSTED),
        GRAPH,
        &rows(&evidence("1", "succeeded", "rev-a")),
    );
    store
}

fn ask(store: &Store, receipt: &str) -> ReceiptAnswer {
    ask_with(store, receipt, |_| {})
}

fn ask_with(
    store: &Store,
    receipt: &str,
    tune: impl FnOnce(&mut ReceiptEvidenceRequest<'_>),
) -> ReceiptAnswer {
    let trusted = [TRUSTED];
    let mut req = ReceiptEvidenceRequest {
        graph: GRAPH,
        receipt_attribute: RECEIPT,
        receipt,
        result_attribute: RESULT,
        revision_attribute: REVISION,
        trusted_writers: &trusted,
        fresh_from: T0,
        now: NOW,
        limits: ReceiptEvidenceLimits::default(),
    };
    tune(&mut req);
    store.receipt_evidence(&req).unwrap()
}

#[test]
fn unique_trusted_fresh_evidence_is_complete_at_the_pinned_head() {
    let store = seeded();
    let got = ask(&store, "rcpt-1").unwrap();
    assert_eq!(got.entity, "urn:run:1");
    assert_eq!(got.result, Value::Str("succeeded".into()));
    assert_eq!(got.target_revision, Value::Str("rev-a".into()));
    assert_eq!(got.principal, TRUSTED);
    assert_eq!(got.valid_from, T1);
    assert_eq!(got.head_tx, store.latest_tx_id().unwrap());
    assert!(got.tx <= got.head_tx);
}

#[test]
fn receipt_is_exact_and_graph_scoped_without_fallback() {
    let mut store = seeded();
    write(
        &mut store,
        Some(TRUSTED),
        "",
        &rows(&evidence("root", "succeeded", "r")),
    );
    write(
        &mut store,
        Some(TRUSTED),
        "urn:graph:other",
        &rows(&evidence("x", "succeeded", "r")),
    );
    assert_eq!(
        ask(&store, "rcpt-root"),
        Err(ReceiptRefusal::Absent),
        "no ROOT fallback"
    );
    assert_eq!(
        ask(&store, "rcpt-x"),
        Err(ReceiptRefusal::Absent),
        "no other graph"
    );
    assert_eq!(
        ask(&store, "rcpt-"),
        Err(ReceiptRefusal::Absent),
        "no prefix match"
    );
    assert_eq!(
        ask(&store, "RCPT-1"),
        Err(ReceiptRefusal::Absent),
        "no case folding"
    );
    let unknown = ask_with(&store, "rcpt-1", |r| r.graph = "urn:graph:missing");
    assert_eq!(unknown, Err(ReceiptRefusal::UnknownGraph));
    store.overlay_create("urn:graph:ov", 0).unwrap();
    let overlay = ask_with(&store, "rcpt-1", |r| r.graph = "urn:graph:ov");
    assert_eq!(overlay, Err(ReceiptRefusal::UnknownGraph));
}

#[test]
fn a_second_receipt_row_conflicts_even_when_newer_and_backdated() {
    let mut store = seeded();
    let dup = [
        ("urn:run:dup", RECEIPT, "rcpt-1"),
        ("urn:run:dup", RESULT, "failed"),
        ("urn:run:dup", REVISION, "rev-b"),
    ];
    write_at(&mut store, Some(TRUSTED), GRAPH, &dup, T0, Op::Assert);
    assert_eq!(
        ask(&store, "rcpt-1"),
        Err(ReceiptRefusal::Conflict(EvidenceSlot::Receipt))
    );
}

#[test]
fn a_newer_untrusted_result_conflicts_instead_of_winning() {
    let mut store = seeded();
    write(
        &mut store,
        Some("urn:crew:intruder"),
        GRAPH,
        &[("urn:run:1", RESULT, "failed")],
    );
    assert_eq!(
        ask(&store, "rcpt-1"),
        Err(ReceiptRefusal::Conflict(EvidenceSlot::Result))
    );
}

#[test]
fn a_newer_replacement_not_bound_to_the_receipt_is_split_provenance() {
    let mut store = seeded();
    write_at(
        &mut store,
        Some(TRUSTED),
        GRAPH,
        &[("urn:run:1", RESULT, "succeeded")],
        NOW,
        Op::Retract,
    );
    write_at(
        &mut store,
        Some(TRUSTED),
        GRAPH,
        &[("urn:run:1", RESULT, "failed")],
        NOW,
        Op::Assert,
    );
    assert_eq!(ask(&store, "rcpt-1"), Err(ReceiptRefusal::SplitProvenance));
}

#[test]
fn declared_actor_and_untrusted_credentials_are_not_provenance() {
    let mut store = Store::open_in_memory().unwrap();
    write(
        &mut store,
        None,
        GRAPH,
        &rows(&evidence("spoof", "succeeded", "r")),
    );
    write(
        &mut store,
        Some("urn:crew:other"),
        GRAPH,
        &rows(&evidence("other", "succeeded", "r")),
    );
    assert_eq!(
        ask(&store, "rcpt-spoof"),
        Err(ReceiptRefusal::UntrustedWriter)
    );
    assert_eq!(
        ask(&store, "rcpt-other"),
        Err(ReceiptRefusal::UntrustedWriter)
    );
}

#[test]
fn freshness_refuses_stale_and_future_evidence() {
    let store = seeded();
    let stale = ask_with(&store, "rcpt-1", |r| r.fresh_from = "2026-12-02T00:00:01Z");
    assert_eq!(stale, Err(ReceiptRefusal::Stale));
    let future = ask_with(&store, "rcpt-1", |r| {
        r.fresh_from = "2026-11-01T00:00:00Z";
        r.now = "2026-12-01T23:59:59Z";
    });
    assert_eq!(future, Err(ReceiptRefusal::NotYetValid));
    let loose = ask_with(&store, "rcpt-1", |r| r.now = "2026-12-03T00:00:00+00:00");
    assert!(matches!(loose, Err(ReceiptRefusal::InvalidRequest(_))));
}

#[test]
fn missing_slots_are_explicitly_incomplete() {
    let mut store = Store::open_in_memory().unwrap();
    write(
        &mut store,
        Some(TRUSTED),
        GRAPH,
        &[("urn:run:9", RECEIPT, "rcpt-9")],
    );
    let no_term = ask(&store, "rcpt-9");
    assert_eq!(
        no_term,
        Err(ReceiptRefusal::Incomplete(EvidenceSlot::Result))
    );
    write(
        &mut store,
        Some(TRUSTED),
        GRAPH,
        &rows(&evidence("8", "succeeded", "r")),
    );
    write(
        &mut store,
        Some(TRUSTED),
        GRAPH,
        &[
            ("urn:run:7", RECEIPT, "rcpt-7"),
            ("urn:run:7", RESULT, "ok"),
        ],
    );
    assert_eq!(
        ask(&store, "rcpt-7"),
        Err(ReceiptRefusal::Incomplete(EvidenceSlot::Revision))
    );
}

#[test]
fn oversized_values_refuse_before_decoding() {
    let mut store = Store::open_in_memory().unwrap();
    let big = "x".repeat(5000);
    write(
        &mut store,
        Some(TRUSTED),
        GRAPH,
        &rows(&evidence("big", &big, "r")),
    );
    let bytes = Err(ReceiptRefusal::OverBudget(EvidenceBound::Bytes));
    assert_eq!(ask(&store, "rcpt-big"), bytes);
    let small = ask_with(&store, "rcpt-1", |r| r.limits.max_total_bytes = 8);
    assert!(matches!(small, Err(ReceiptRefusal::Absent)));
    let seeded = seeded();
    assert_eq!(
        ask_with(&seeded, "rcpt-1", |r| r.limits.max_total_bytes = 8),
        bytes
    );
}

#[test]
fn decoy_rows_exhaust_work_and_time_bounds_then_release_the_handler() {
    let mut store = seeded();
    let decoys: Vec<_> = (0..3000).map(|i| format!("urn:decoy:{i}")).collect();
    let decoy_rows: Vec<_> = decoys
        .iter()
        .map(|e| (e.as_str(), "urn:p:mentions", "rcpt-1"))
        .collect();
    write(&mut store, Some(TRUSTED), GRAPH, &decoy_rows);
    let work = ask_with(&store, "rcpt-1", |r| r.limits.max_vm_steps = 1000);
    assert_eq!(work, Err(ReceiptRefusal::OverBudget(EvidenceBound::Work)));
    let time = ask_with(&store, "rcpt-1", |r| r.limits.max_millis = 0);
    assert_eq!(time, Err(ReceiptRefusal::OverBudget(EvidenceBound::Time)));
    let n: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM facts", [], |r| r.get(0))
        .unwrap();
    assert!(n > 3000, "the handler must not outlive the lookup");
    let unbounded = ask_with(&store, "rcpt-1", |r| r.limits.max_vm_steps = u64::MAX);
    assert!(unbounded.is_ok(), "{unbounded:?}");
}

#[test]
fn every_read_seeks_an_index_on_its_bound_keys() {
    let store = seeded();
    let plan = |sql: &str| -> String {
        let mut stmt = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        let args = rusqlite::params![vec![1u8], 1, 1, 1, 2];
        let n = stmt.parameter_count();
        let steps: Vec<String> = stmt
            .query_map(rusqlite::params_from_iter(args.iter().take(n)), |r| {
                r.get(3)
            })
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        steps.join(" | ")
    };
    let receipt = plan(RECEIPT_ROWS);
    assert!(
        receipt.contains("idx_active_vge") && receipt.contains("v=? AND g=?"),
        "{receipt}"
    );
    let slot = plan(SLOT_ROWS);
    assert!(
        slot.contains("idx_current_gea") && slot.contains("g=? AND e=? AND a=?"),
        "{slot}"
    );
    assert!(
        !receipt.contains("SCAN") && !slot.contains("SCAN facts"),
        "{receipt} / {slot}"
    );
}

thread_local! {
    static AFTER_PIN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        std::cell::RefCell::new(None);
}

/// Runs once, right after the lookup has pinned its snapshot head.
pub(super) fn after_pin() {
    if let Some(hook) = AFTER_PIN.with(|h| h.borrow_mut().take()) {
        hook();
    }
}

fn on_pin(hook: impl FnOnce() + 'static) {
    AFTER_PIN.with(|h| *h.borrow_mut() = Some(Box::new(hook)));
}

#[test]
fn aliased_attributes_never_let_one_row_fill_two_slots() {
    let mut store = Store::open_in_memory().unwrap();
    write(
        &mut store,
        Some(TRUSTED),
        GRAPH,
        &[("urn:run:9", RECEIPT, "rcpt-9")],
    );
    let aliased = Err(ReceiptRefusal::InvalidRequest(
        "evidence attributes resolve to one term",
    ));
    let all = ask_with(&store, "rcpt-9", |r| {
        r.result_attribute = RECEIPT;
        r.revision_attribute = RECEIPT;
    });
    assert_eq!(
        all, aliased,
        "one trusted row must not be result and revision"
    );
    let result = ask_with(&store, "rcpt-9", |r| r.result_attribute = RECEIPT);
    assert_eq!(result, aliased);
    let revision = ask_with(&store, "rcpt-9", |r| r.revision_attribute = RECEIPT);
    assert_eq!(revision, aliased);
    let seeded = seeded();
    let pair = ask_with(&seeded, "rcpt-1", |r| r.revision_attribute = RESULT);
    assert_eq!(pair, aliased, "result and revision aliased to each other");
}

fn file_stores() -> (tempfile::TempDir, Store, Store) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("evidence.db");
    let path = path.to_str().unwrap();
    let reader = Store::open(path).unwrap();
    let writer = Store::open(path).unwrap();
    (dir, reader, writer)
}

fn ask_during_write(reader: &Store, mut writer: Store) -> ReceiptAnswer {
    on_pin(move || {
        write(
            &mut writer,
            Some(TRUSTED),
            GRAPH,
            &rows(&evidence("1", "succeeded", "rev-a")),
        );
    });
    // The pinned read includes a second connection's disk commit. Allow for
    // slow filesystems so the assertion tests snapshot isolation.
    ask_with(reader, "rcpt-1", |r| r.limits.max_millis = 10_000)
}

#[test]
fn a_graph_registered_mid_call_is_outside_the_pinned_snapshot() {
    let (_dir, reader, writer) = file_stores();
    let head = reader.latest_tx_id().unwrap();
    let during = ask_during_write(&reader, writer);
    assert_eq!(during, Err(ReceiptRefusal::UnknownGraph));
    let after = ask(&reader, "rcpt-1").unwrap();
    assert!(after.head_tx > head, "the later call sees the later write");
}

#[test]
fn terms_interned_mid_call_are_outside_the_pinned_snapshot() {
    let (_dir, mut reader, writer) = file_stores();
    write(
        &mut reader,
        Some(TRUSTED),
        GRAPH,
        &[("urn:run:0", "urn:p:unrelated", "x")],
    );
    let head = reader.latest_tx_id().unwrap();
    let during = ask_during_write(&reader, writer);
    assert_eq!(during, Err(ReceiptRefusal::Absent));
    let after = ask(&reader, "rcpt-1").unwrap();
    assert!(after.head_tx > head);
}

#[test]
fn zero_time_and_tiny_work_refuse_a_unique_hit_without_decoys() {
    let store = seeded();
    let time = ask_with(&store, "rcpt-1", |r| r.limits.max_millis = 0);
    assert_eq!(time, Err(ReceiptRefusal::OverBudget(EvidenceBound::Time)));
    for steps in [0, 1, 8] {
        let work = ask_with(&store, "rcpt-1", |r| r.limits.max_vm_steps = steps);
        assert_eq!(
            work,
            Err(ReceiptRefusal::OverBudget(EvidenceBound::Work)),
            "{steps} steps"
        );
    }
    on_pin(|| std::thread::sleep(Duration::from_millis(40)));
    let late = ask_with(&store, "rcpt-1", |r| r.limits.max_millis = 20);
    assert_eq!(late, Err(ReceiptRefusal::OverBudget(EvidenceBound::Time)));
    assert!(ask(&store, "rcpt-1").is_ok(), "the handler is released");
}

#[test]
fn the_encoded_receipt_is_what_counts_against_the_cap() {
    let mut store = Store::open_in_memory().unwrap();
    let receipt = "r".repeat(64);
    let e = "urn:run:cap";
    let evidence = [
        (e, RECEIPT, receipt.as_str()),
        (e, RESULT, "ok"),
        (e, REVISION, "r"),
    ];
    write(&mut store, Some(TRUSTED), GRAPH, &evidence);
    let at_raw_cap = ask_with(&store, &receipt, |r| r.limits.max_value_bytes = 64);
    assert_eq!(
        at_raw_cap,
        Err(ReceiptRefusal::OverBudget(EvidenceBound::Bytes))
    );
    let total = ask_with(&store, &receipt, |r| r.limits.max_total_bytes = 64);
    assert_eq!(total, Err(ReceiptRefusal::OverBudget(EvidenceBound::Bytes)));
    let encoded = ask_with(&store, &receipt, |r| r.limits.max_value_bytes = 65);
    assert!(encoded.is_ok(), "{encoded:?}");
}

#[test]
fn a_tiny_total_refuses_large_individually_allowed_values() {
    let mut store = Store::open_in_memory().unwrap();
    let (big_a, big_b) = ("a".repeat(3000), "b".repeat(3000));
    write(
        &mut store,
        Some(TRUSTED),
        GRAPH,
        &rows(&evidence("big", &big_a, &big_b)),
    );
    assert!(
        ask(&store, "rcpt-big").is_ok(),
        "each value fits on its own"
    );
    let bytes = Err(ReceiptRefusal::OverBudget(EvidenceBound::Bytes));
    for total in [16, 3000, 3008, 6008] {
        let got = ask_with(&store, "rcpt-big", |r| r.limits.max_total_bytes = total);
        assert_eq!(got, bytes, "total {total}");
    }
    let exact = ask_with(&store, "rcpt-big", |r| r.limits.max_total_bytes = 6011);
    assert!(
        exact.is_ok(),
        "receipt 9 + 3001 + 3001 fits exactly: {exact:?}"
    );
}

#[test]
fn an_unfinished_select_cannot_hide_a_committed_conflict() {
    let (_dir, reader, mut writer) = file_stores();
    let head = write(
        &mut writer,
        Some(TRUSTED),
        GRAPH,
        &rows(&evidence("1", "succeeded", "rev-a")),
    );
    let mut statement = reader.conn.prepare("SELECT e FROM facts").unwrap();
    let mut cursor = statement.query([]).unwrap();
    assert!(cursor.next().unwrap().is_some());
    assert_eq!(reader.latest_tx_id().unwrap(), head);
    write(
        &mut writer,
        Some(TRUSTED),
        GRAPH,
        &[("urn:run:1", RESULT, "failed")],
    );
    assert_eq!(reader.latest_tx_id().unwrap(), head);
    assert!(reader.conn.is_autocommit());
    assert!(matches!(
        ask(&reader, "rcpt-1"),
        Err(ReceiptRefusal::ActiveTransaction)
    ));
    drop(cursor);
    assert_eq!(
        ask(&reader, "rcpt-1"),
        Err(ReceiptRefusal::Conflict(EvidenceSlot::Result))
    );
}

#[test]
fn a_caller_snapshot_cannot_hide_a_committed_conflict() {
    let (_dir, reader, mut writer) = file_stores();
    let head = write(
        &mut writer,
        Some(TRUSTED),
        GRAPH,
        &rows(&evidence("1", "succeeded", "rev-a")),
    );
    let pinned = reader.conn.unchecked_transaction().unwrap();
    assert_eq!(reader.latest_tx_id().unwrap(), head);
    write(
        &mut writer,
        Some(TRUSTED),
        GRAPH,
        &[("urn:run:1", RESULT, "failed")],
    );
    assert_eq!(reader.latest_tx_id().unwrap(), head);
    assert!(matches!(
        ask(&reader, "rcpt-1"),
        Err(ReceiptRefusal::ActiveTransaction)
    ));
    pinned.rollback().unwrap();
    assert_eq!(
        ask(&reader, "rcpt-1"),
        Err(ReceiptRefusal::Conflict(EvidenceSlot::Result))
    );
}

#[test]
fn a_caller_write_transaction_cannot_supply_uncommitted_evidence() {
    let store = seeded();
    let pending = store.conn.unchecked_transaction().unwrap();
    let changed = store
        .conn
        .execute(
            "UPDATE facts SET v = ?1 WHERE v = ?2",
            params![
                Value::Str("pending".into()).to_bytes(),
                Value::Str("rcpt-1".into()).to_bytes()
            ],
        )
        .unwrap();
    assert_eq!(changed, 1);
    assert!(matches!(
        ask(&store, "pending"),
        Err(ReceiptRefusal::ActiveTransaction)
    ));
    pending.rollback().unwrap();
    assert_eq!(ask(&store, "pending"), Err(ReceiptRefusal::Absent));
    assert!(ask(&store, "rcpt-1").is_ok());
}

#[test]
fn a_second_literal_on_the_same_receipt_slot_conflicts() {
    for at in [T1, T0] {
        let mut store = seeded();
        write_at(
            &mut store,
            Some(TRUSTED),
            GRAPH,
            &[("urn:run:1", RECEIPT, "other")],
            at,
            Op::Assert,
        );
        for literal in ["rcpt-1", "other"] {
            assert_eq!(
                ask(&store, literal),
                Err(ReceiptRefusal::Conflict(EvidenceSlot::Receipt))
            );
        }
    }
}
