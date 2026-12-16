//! Disposable native producer controls; no runtime enrollment.
use super::*;
use crate::store::attested_write::census_observer::{TEST_OBSERVER, tests::FIXED};
use crate::store::attested_write::tests::{proposal, ready, sign};
use crate::verdict_schemes::webauthn_tests::Authenticator;
use std::sync::Arc;

struct Armed;
impl Armed {
    fn new(observer: Arc<Observer>) -> Self {
        TEST_OBSERVER.with(|s| assert!(s.replace(Some(observer)).is_none()));
        Self
    }
}
impl Drop for Armed {
    fn drop(&mut self) {
        TEST_OBSERVER.with(|s| s.replace(None));
        FIXED.with(|s| s.set(false));
        input::COPY_INPUT.with(|s| s.set(false));
    }
}

fn take(observer: &Observer) -> Capture {
    let Read::Capture(capture) = observer.try_take_native() else {
        panic!("missing native record")
    };
    assert_eq!(capture.evidence_tier(), "capture-observed");
    assert_eq!(capture.unclassified_reason(), "preimage-not-materialized");
    let report = serde_json::to_value(capture.report()).unwrap();
    assert_eq!(report["evidence_tier"], "capture-observed");
    assert_eq!(report["unclassified_reason"], "preimage-not-materialized");
    assert_eq!(report["base_unknown"], true);
    assert_eq!(report["profile_unknown"], true);
    *capture
}

fn committed() -> (Store, Capture) {
    let auth = Authenticator::es256();
    let mut store = ready(&auth);
    let challenge = store.attest_challenge(&proposal("owned-value")).unwrap();
    let observer = Arc::new(Observer::prepare_native_capture(&store, 7).unwrap());
    let _armed = Armed::new(observer.clone());
    store
        .attest_commit(&challenge.nonce, &sign(&auth, &challenge, 1).as_assertion())
        .unwrap();
    let capture = take(&observer);
    assert!(Arc::ptr_eq(
        &capture.scope,
        observer.native.scope.as_ref().unwrap()
    ));
    (store, capture)
}

#[test]
fn native_record_verifies_but_does_not_promote_missing_preimages() {
    let (store, capture) = committed();
    capture.verify_receipt(&store, 7).unwrap();
    assert_eq!(capture.generation(), 7);
    assert!(matches!(capture.completion(), Completion::NativeRelease(tx) if tx > 0));
    assert!(
        capture
            .incoming()
            .iter()
            .any(|d| matches!(&d.value, Value::Str(s) if s == "owned-value"))
    );
    assert!(capture.verify_receipt(&store, 8).is_err());
    assert!(
        capture
            .verify_receipt(&Store::open_in_memory_test_ns().unwrap(), 7)
            .is_err()
    );
    store.mint_log_epoch("disposable drift control").unwrap();
    assert!(capture.verify_receipt(&store, 7).is_err());
}

#[test]
fn committed_identity_mismatches_refuse_and_do_not_pin_a_read() {
    let (store, mut capture) = committed();
    let hash = capture.content_hash.clone();
    capture.content_hash = "changed".into();
    assert!(capture.verify_receipt(&store, 7).is_err());
    assert!(store.conn.is_autocommit());
    capture.content_hash = hash;
    let completion = capture.completion;
    capture.completion = Completion::NativeRelease(i64::MAX);
    assert!(capture.verify_receipt(&store, 7).is_err());
    capture.completion = completion;
    capture.principal = Some(crate::transaction_auth::Identity {
        principal: "urn:example:unrelated".into(),
        credential_id: None,
        auth_class: "control".into(),
        attestation: Default::default(),
    });
    assert!(capture.verify_receipt(&store, 7).is_err());
    capture.principal = None;
    capture.verify_receipt(&store, 7).unwrap();
    capture.graph = "urn:example:other-graph".into();
    assert!(capture.verify_receipt(&store, 7).is_err());
}

#[test]
fn rollback_is_capture_observed_but_never_a_committed_identity() {
    let auth = Authenticator::es256();
    let mut store = ready(&auth);
    let challenge = store.attest_challenge(&proposal("owned-value")).unwrap();
    store.governance_config_mut().enforce_authority = true;
    store.set_principal_chain(vec!["nobody".into()]);
    let observer = Arc::new(Observer::prepare_native_capture(&store, 1).unwrap());
    let _armed = Armed::new(observer.clone());
    assert!(
        store
            .attest_commit(&challenge.nonce, &sign(&auth, &challenge, 1).as_assertion())
            .is_err()
    );
    let capture = take(&observer);
    assert_eq!(capture.completion(), Completion::RolledBack);
    assert!(capture.verify_receipt(&store, 1).is_err());
    assert!(store.attest_receipt(&challenge.nonce).unwrap().is_none());
}

#[test]
fn native_queue_overflow_and_contention_keep_native_success_and_count_loss() {
    let auth = Authenticator::es256();
    let mut store = ready(&auth);
    let observer = Arc::new(Observer::prepare_native_capture(&store, 1).unwrap());
    let _armed = Armed::new(observer.clone());
    for n in 0..=CAPACITY {
        let mut proposed = proposal("bounded");
        proposed.datums[0].s = format!("urn:example:slot:{n}");
        proposed.expect[1].s = proposed.datums[0].s.clone();
        let c = store.attest_challenge(&proposed).unwrap();
        store
            .attest_commit(&c.nonce, &sign(&auth, &c, (n + 1) as u32).as_assertion())
            .unwrap();
        // Drain the independent legacy observations so its drops cannot hide
        // or duplicate the native queue's one overflow gap.
        while matches!(observer.try_take(), super::super::Read::Observation(_)) {}
    }
    assert_eq!(observer.health().dropped, 1);
    for _ in 0..CAPACITY {
        take(&observer).verify_receipt(&store, 1).unwrap();
    }
    assert!(matches!(observer.try_take_native(), Read::Empty));
    let lock = observer.native.rows.lock().unwrap();
    assert!(matches!(observer.try_take_native(), Read::Unavailable));
    let c = store.attest_challenge(&proposal("still-commits")).unwrap();
    store
        .attest_commit(&c.nonce, &sign(&auth, &c, 100).as_assertion())
        .unwrap();
    assert_eq!(observer.health().dropped, 2);
    drop(lock);
    assert!(store.attest_verify_receipt(&c.nonce).unwrap());
}

#[test]
fn default_observer_is_not_native_enrollment() {
    let auth = Authenticator::es256();
    let mut store = ready(&auth);
    let c = store.attest_challenge(&proposal("no-enrollment")).unwrap();
    let observer = Arc::new(Observer::default());
    let _armed = Armed::new(observer.clone());
    store
        .attest_commit(&c.nonce, &sign(&auth, &c, 1).as_assertion())
        .unwrap();
    assert!(matches!(observer.try_take_native(), Read::Empty));
    assert!(Observer::prepare_native_capture(&store, 0).is_err());
}

#[test]
fn graph_capacity_is_only_a_hint_and_metadata_remains_bounded() {
    let (store, original) = committed();
    let (mut receipt, _) = store.attest_receipt(&original.nonce).unwrap().unwrap();
    let observer = Arc::new(Observer::prepare_native_capture(&store, 7).unwrap());
    let _armed = Armed::new(observer.clone());
    receipt.challenge.proposal.graph = format!("urn:example:{}", "g".repeat(256));
    let (_, pending) = capture(&receipt, Vec::new(), &mut Prepared::new());
    assert_eq!(pending.unwrap().0.graph, receipt.challenge.proposal.graph);
    receipt.challenge.proposal.graph = "g".repeat(4096);
    assert!(
        capture(&receipt, Vec::new(), &mut Prepared::new())
            .1
            .is_none()
    );
    assert_eq!(observer.health().dropped, 1);
}

#[test]
fn owned_values_survive_caller_mutation_and_byte_overflow_counts_a_gap() {
    let (store, original) = committed();
    let (receipt, _) = store.attest_receipt(&original.nonce).unwrap().unwrap();
    let observer = Arc::new(Observer::prepare_native_capture(&store, 7).unwrap());
    let _armed = Armed::new(observer.clone());
    let mut datums = original.incoming.as_ref().clone();
    let mut prepared = Prepared::new();
    let (nonce, hash, graph) = prepared.identity_buffers();
    let (write, pending) = capture(&receipt, datums.clone(), &mut prepared);
    let pending = pending.unwrap();
    assert_eq!(write.as_ref().as_ptr(), pending.0.incoming().as_ptr());
    assert_eq!(pending.0.graph.as_ptr(), graph);
    assert_eq!(pending.0.graph, receipt.challenge.proposal.graph);
    assert_eq!(pending.0.nonce.as_ptr(), nonce);
    assert_eq!(pending.0.content_hash.as_ptr(), hash);
    assert_eq!(pending.0.nonce, receipt.challenge.nonce);
    assert_eq!(pending.0.content_hash, receipt.content_hash);
    assert_eq!(
        format!("{:?}", write.as_ref()),
        format!("{:?}", original.incoming())
    );
    for d in &mut datums {
        d.value = Value::Str("changed caller buffer".into());
    }
    observer
        .native
        .finish(pending, original.completion, &observer.dropped);
    let owned = take(&observer);
    assert!(
        owned
            .incoming()
            .iter()
            .any(|d| matches!(&d.value, Value::Str(s) if s == "owned-value"))
    );
    datums[0].value = Value::Bytes(vec![0; 4 * 1024 * 1024]);
    assert!(capture(&receipt, datums, &mut Prepared::new()).1.is_none());
    assert_eq!(observer.health().dropped, 1);
    assert!(matches!(observer.try_take_native(), Read::Empty));
}

thread_local! {
    static SQL: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn trace(event: rusqlite::trace::TraceEvent<'_>) {
    if let rusqlite::trace::TraceEvent::Stmt(statement, _) = event {
        SQL.with(|s| s.borrow_mut().push(statement.expanded_sql().unwrap()));
    }
}

#[test]
fn actual_native_capture_preserves_exact_sql_bindings_and_return_bytes() {
    let auth = Authenticator::es256();
    FIXED.with(|s| s.set(true));
    let mut original = ready(&auth);
    let challenge = original
        .attest_challenge(&proposal("identical native input"))
        .unwrap();
    let signed = sign(&auth, &challenge, 1);
    let dir = tempfile::tempdir().unwrap();
    let mut results = Vec::new();
    let mut captures = Vec::new();
    for mode in [0, 1, 2] {
        let armed = mode != 0;
        input::COPY_INPUT.with(|s| s.set(mode == 1));
        let path = dir.path().join(format!("mode-{mode}.db"));
        original
            .conn
            .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
            .unwrap();
        let mut store = Store::open(path.to_str().unwrap()).unwrap();
        store.set_base_ns(crate::namespace::DEFAULT_BASE_NS);
        let observer = Arc::new(Observer::prepare_native_capture(&store, 1).unwrap());
        let _guard = armed.then(|| Armed::new(observer.clone()));
        FIXED.with(|s| s.set(true));
        SQL.with(|s| s.borrow_mut().clear());
        store.conn.trace_v2(
            rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
            Some(trace),
        );
        let receipt = store
            .attest_commit(&challenge.nonce, &signed.as_assertion())
            .unwrap();
        store
            .conn
            .trace_v2(rusqlite::trace::TraceEventCodes::empty(), None);
        results.push((
            SQL.with(std::cell::RefCell::take),
            serde_json::to_vec(&receipt).unwrap(),
        ));
        if armed {
            let capture = take(&observer);
            capture.verify_receipt(&store, 1).unwrap();
            captures.push(capture_bytes(&capture));
        } else {
            assert!(matches!(observer.try_take_native(), Read::Empty));
        }
    }
    FIXED.with(|s| s.set(false));
    assert!(!results[0].0.is_empty());
    assert_eq!(results[0], results[1]);
    assert_eq!(results[0], results[2]);
    assert_eq!(captures[0], captures[1]);
}

// Exact native input bytes plus identity and completion, independent of Arc/Vec
// ownership representation. The control compares old deep-copy and shared paths.
fn capture_bytes(capture: &Capture) -> Vec<u8> {
    let datums: Vec<_> = capture
        .incoming()
        .iter()
        .map(|d| {
            (
                d.entity,
                d.attribute,
                d.value.to_bytes(),
                &d.valid_from,
                &d.valid_to,
                d.op as i32,
            )
        })
        .collect();
    serde_json::to_vec(&(
        &capture.scope.store,
        &capture.scope.epoch,
        capture.scope.generation,
        &capture.nonce,
        &capture.content_hash,
        &capture.graph,
        &capture.principal,
        format!("{:?}", capture.completion),
        datums,
    ))
    .unwrap()
}
