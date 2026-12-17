use super::super::tests::{binding, private_dir};
use super::*;
use crate::merge_core::Card;
use crate::store::attested_write::census_observer::{Observer, TEST_OBSERVER, native::Read};
use crate::store::attested_write::tests::{proposal, ready, sign};
use crate::verdict_schemes::webauthn_tests::Authenticator;
use std::sync::Arc;

const PREDICATES: [&str; 6] = [
    "dateModified",
    "version",
    "status",
    "actionStatus",
    "notes",
    "contentHash",
];
const PRINCIPAL: &str = "private-shared-principal";
const VALUE: &str = "private-incoming";
const TIME: &str = "2025-01-01T00:00:00Z";

fn fixture() -> (Store, Capture, Witness) {
    let auth = Authenticator::es256();
    let mut store = ready(&auth);
    let observer = Arc::new(Observer::prepare_native_capture(&store, 7).unwrap());
    let mut request = proposal(VALUE);
    let datum = request.datums.pop().unwrap();
    for predicate in PREDICATES {
        let mut d = datum.clone();
        d.p = format!("urn:fixture:{predicate}");
        request.datums.push(d);
    }
    request.expect[1].p.clone_from(&request.datums[0].p);
    let challenge = store.attest_challenge(&request).unwrap();
    let tx = store.latest_tx_id().unwrap();
    let identity = crate::transaction_auth::Identity {
        principal: PRINCIPAL.into(),
        credential_id: Some("private-key".into()),
        auth_class: "fixture".into(),
        attestation: Default::default(),
    };
    TEST_OBSERVER.with(|s| assert!(s.replace(Some(observer.clone())).is_none()));
    let result = crate::transaction_auth::with_identity(Some(identity), || {
        store.attest_commit(&challenge.nonce, &sign(&auth, &challenge, 1).as_assertion())
    });
    TEST_OBSERVER.with(|s| s.replace(None));
    result.unwrap();
    let Read::Capture(capture) = observer.try_take_native() else {
        panic!("capture")
    };
    let page = source::read(&store, &binding(&store), Position::default(), &[&capture]).unwrap();
    let record = &page.records[0];
    let now = crate::time::epoch_of_rfc3339(&record.context.as_ref().unwrap().timestamp).unwrap();
    let profile = Profile {
        digest: [1; 32],
        generation: 2,
        applicability: [3; 32],
    };
    let reservation = [4; 32];
    let mut slots = BTreeMap::new();
    for (i, d) in capture.incoming.iter().take(6).enumerate() {
        let old = "private-base";
        let other = "private-preimage";
        let (base, ours, bound) = match i {
            0 => (vec![VALUE], vec![VALUE], Some(1)),
            1 => (vec![old], vec![old], Some(1)),
            2 => (vec![old], vec![VALUE], Some(1)),
            3 => (vec![], vec![other], None),
            4 => (vec![old], vec![other], Some(1)),
            _ => (vec![old], vec![], Some(1)),
        };
        let term = |s: &str| hex::encode(crate::types::Value::Str(s.into()).to_bytes());
        slots.insert(
            (d.entity, d.attribute),
            Slot {
                profile: profile.clone(),
                bound: Bound::Known(bound),
                class_id: 11,
                ontology_id: if i == 5 { 13 } else { 12 },
                reservation,
                sides: Some(SlotInput {
                    base: base.into_iter().map(term).collect(),
                    ours: ours.into_iter().map(|s| (term(s), TIME.into())).collect(),
                    theirs: BTreeMap::from([(term(VALUE), d.valid_from.clone())]),
                    theirs_closed: BTreeMap::new(),
                    card: Card::Many(bound),
                }),
                previous_actor: "private-other-actor".into(),
                previous_principal: PRINCIPAL.into(),
                previous_time: now - 17,
            },
        );
    }
    let witness = Witness {
        record: Sha256::digest(&record.payload).into(),
        base: Some(RetainedBase {
            tx,
            reservation,
            digest: [5; 32],
        }),
        reservation,
        profile,
        graph: capture.graph.clone(),
        graph_id: store.lookup(&capture.graph).unwrap().unwrap(),
        slots,
    };
    (store, *capture, witness)
}

fn payload(sink: &Ledger) -> String {
    let bytes: Vec<u8> = sink
        .conn
        .query_row("SELECT payload FROM records", [], |r| r.get(0))
        .unwrap();
    String::from_utf8(bytes).unwrap()
}

#[test]
fn verified_post_commit_six_predicates_redacted_replay_and_collision() {
    let (store, capture, mut witness) = fixture();
    let dir = private_dir();
    let path = dir.path().join("ledger");
    let before = store.conn.total_changes();
    let mut sink = Ledger::open(&path, binding(&store)).unwrap();
    assert_eq!(
        sink.consume_with_witnesses(&store, &[(&capture, Some(&witness))])
            .unwrap(),
        Outcome::Committed(1)
    );
    let text = payload(&sink);
    for secret in [
        "private-",
        "test-human",
        TIME,
        &capture.nonce,
        &capture.graph,
    ] {
        assert!(!text.contains(secret));
    }
    let wire: serde_json::Value = serde_json::from_str(&text).unwrap();
    let rows = wire[7].as_array().unwrap();
    assert_eq!(rows.len(), 6);
    for (i, expected) in [
        "unchanged",
        "theirs",
        "convergent",
        "divergent",
        "maxcount-exceeded",
        "delete-replace",
    ]
    .iter()
    .enumerate()
    {
        let predicate = capture.incoming[i].attribute;
        let row = rows
            .iter()
            .find(|r| r["predicate_id"] == predicate)
            .unwrap();
        assert_eq!(row["classification"], *expected);
        assert_eq!(row["would_hold_slot"], i >= 4);
        assert_eq!(row["same_declared_actor"], false);
        assert_eq!(row["same_recorded_principal"], true);
        assert_eq!(row["gap_seconds"], 17);
        assert_eq!(row["graph_id"], witness.graph_id);
        assert_eq!(row["class_id"], 11);
        assert_eq!(row["ontology_id"], if i == 5 { 13 } else { 12 });
        assert_eq!(row["shape_bound"]["status"], "known");
        assert_eq!(
            row["shape_bound"]["max_count"],
            serde_json::json!(if i == 3 { None } else { Some(1) })
        );
    }
    drop(sink);
    let mut sink = Ledger::open(&path, binding(&store)).unwrap();
    assert_eq!(
        sink.consume_with_witnesses(&store, &[(&capture, Some(&witness))])
            .unwrap(),
        Outcome::Committed(0)
    );
    // The equality flags and plan stay identical for a different prior actor.
    witness.slots.values_mut().next().unwrap().previous_actor = "another-actor".into();
    assert_eq!(
        sink.consume_with_witnesses(&store, &[(&capture, Some(&witness))])
            .unwrap(),
        Outcome::Quarantined
    );
    assert_eq!(sink.totals().unwrap().classified(), 1);
    assert_eq!(payload(&sink), text);
    assert!(store.conn.is_autocommit());
    assert_eq!(before, store.conn.total_changes());
}

#[test]
fn incomplete_or_mixed_evidence_never_classifies_part_of_a_receipt() {
    let (store, mut capture, mut witness) = fixture();
    let dir = private_dir();
    let mut sink = Ledger::open(&dir.path().join("ledger"), binding(&store)).unwrap();
    // A retraction or bounded interval is not an incoming current value,
    // even when the sealed sides happen to contain the same term.
    let incomplete_datum = |capture: &mut Capture, edit: fn(&mut crate::store::Datum)| {
        let mut page =
            source::read(&store, &binding(&store), Position::default(), &[&*capture]).unwrap();
        let original = capture.incoming.clone();
        edit(&mut Arc::make_mut(&mut capture.incoming)[0]);
        let record = &mut page.records[0];
        witness.apply(capture, record).unwrap();
        capture.incoming = original;
        assert_eq!(record.kind, "unclassified");
    };
    incomplete_datum(&mut capture, |d| d.op = crate::types::Op::Retract);
    incomplete_datum(&mut capture, |d| d.valid_to = Some(TIME.into()));
    witness.record[0] ^= 1;
    assert!(
        sink.consume_with_witnesses(&store, &[(&capture, Some(&witness))])
            .is_err()
    );
    assert_eq!(sink.position().unwrap(), Position::default());
    witness.record[0] ^= 1;
    let incomplete = |proof: &Witness| {
        let mut page =
            source::read(&store, &binding(&store), Position::default(), &[&capture]).unwrap();
        let record = &mut page.records[0];
        proof.apply(&capture, record).unwrap();
        assert_eq!(record.kind, "unclassified");
        assert!(!String::from_utf8_lossy(&record.payload).contains("classification"));
    };
    witness.graph.push('x');
    incomplete(&witness);
    witness.graph.pop();
    let mut first = witness.slots.first_entry().unwrap();
    let incoming = std::mem::take(&mut first.get_mut().sides.as_mut().unwrap().theirs);
    incomplete(&witness);
    witness
        .slots
        .values_mut()
        .next()
        .unwrap()
        .sides
        .as_mut()
        .unwrap()
        .theirs = incoming;
    witness.reservation[0] ^= 1;
    incomplete(&witness);
    witness.reservation[0] ^= 1;
    let base = witness.base.take();
    incomplete(&witness);
    witness.base = base;
    witness.profile.generation += 1;
    incomplete(&witness);
    witness.profile.generation -= 1;
    let (key, mut slot) = witness.slots.pop_last().unwrap();
    incomplete(&witness);
    let prior = slot.previous_time;
    slot.previous_time = i64::MAX;
    witness.slots.insert(key, slot);
    incomplete(&witness);
    let slot = witness.slots.get_mut(&key).unwrap();
    slot.previous_time = prior;
    slot.previous_principal.clear();
    incomplete(&witness);
    let slot = witness.slots.get_mut(&key).unwrap();
    slot.previous_principal = PRINCIPAL.into();
    let sides = slot.sides.take();
    incomplete(&witness);
    let slot = witness.slots.get_mut(&key).unwrap();
    slot.sides = sides;
    slot.bound = Bound::Unknown;
    incomplete(&witness);
}

#[test]
fn planner_budget_refuses_the_whole_batch_without_changing_writer_outcome() {
    let (store, capture, mut witness) = fixture();
    let dir = private_dir();
    let mut sink = Ledger::open(&dir.path().join("ledger"), binding(&store)).unwrap();
    witness
        .slots
        .values_mut()
        .next()
        .unwrap()
        .sides
        .as_mut()
        .unwrap()
        .base
        .insert("x".repeat(4 * 1024 * 1024));
    sink.consume_with_witnesses(&store, &[(&capture, Some(&witness))])
        .unwrap();
    assert_eq!(sink.totals().unwrap().unclassified, 1);
    let text = payload(&sink);
    assert!(text.contains("planning-refused"));
    assert!(!text.contains("classification"));
}
