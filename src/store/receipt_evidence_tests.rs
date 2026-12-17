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
