use super::*;
use crate::resolver_contract::{ContentDigest, Slot as ReadSlot, SourceBinding};
use crate::store::ValidatorObservation;
use crate::write_base::{LegacyBasePolicy, WriterSnapshot, prepare_slot_reads};
use crate::{Datum, Op, Value};

const TS: &str = "2026-01-01T00:00:00Z";
struct ReadFixture {
    f: Fixture,
    observation: ValidatorObservation,
    source: SourceBinding,
    writer: WriterSnapshot,
    touched: Vec<ReadSlot>,
}
fn ready() -> ReadFixture {
    let mut f = fixture();
    f.store.load_shapes("reads", "@prefix sh:<http://www.w3.org/ns/shacl#>. <urn:S> a sh:NodeShape; sh:targetSubjectsOf <urn:p>; sh:property [sh:path <urn:p>; sh:maxCount 2].", TS).unwrap();
    let e = f.store.intern("urn:reads:e").unwrap();
    let p = f.store.intern("urn:p").unwrap();
    let datum = |value: &str| Datum {
        entity: e,
        attribute: p,
        value: Value::Str(value.into()),
        valid_from: TS.into(),
        valid_to: None,
        op: Op::Assert,
    };
    let base = f.store.transact(&[datum("base")], TS, None, None).unwrap();
    let (result, mut observations) = f
        .store
        .observe_validator(|s| s.transact(&[datum("current")], TS, None, None));
    let head = result.unwrap();
    assert_eq!(observations.len(), 1);
    let observation = observations.pop().unwrap();
    f.binding.scope.graph = crate::schema::ROOT_GRAPH_IRI.into();
    f.binding.profile.digest = observed_profile_digest(&observation).unwrap();
    let slot = &mut f.slots[0];
    slot.graph = f.binding.scope.graph.clone();
    slot.entity = "urn:reads:e".into();
    slot.predicate = "urn:p".into();
    slot.profile = f.binding.profile.clone();
    slot.base = serde_json::to_vec(&vec!["\"base\""]).unwrap();
    slot.preimage = serde_json::to_vec(&vec!["\"base\"", "\"current\""]).unwrap();
    let touched = vec![ReadSlot {
        subject: "<urn:reads:e>".into(),
        predicate: "urn:p".into(),
    }];
    let mut hash = Sha256::new();
    hash.update(b"quipu-shadow-read-base/v1\0");
    hash.update(serde_json::to_vec(&vec![(&touched[0], &slot.base)]).unwrap());
    let source = SourceBinding {
        store_id: f.binding.scope.store.clone(),
        log_epoch: f.binding.scope.epoch.clone(),
        base_tx: base.try_into().unwrap(),
        graph: f.binding.scope.graph.clone(),
        base_slice_hash: ContentDigest(hash.finalize().into()),
        scope: Some(touched.clone()),
        inputs: vec![],
    };
    let writer = WriterSnapshot {
        store_id: source.store_id.clone(),
        log_epoch: source.log_epoch.clone(),
        graph: source.graph.clone(),
        oldest_complete_tx: 0,
        head_tx: head.try_into().unwrap(),
    };
    ReadFixture {
        f,
        observation,
        source,
        writer,
        touched,
    }
}
fn bind(r: &ReadFixture) -> Result<NativeReads> {
    let reads = prepare_slot_reads(
        Some(&r.source),
        &r.writer,
        LegacyBasePolicy::RequireDeclared,
        &r.touched,
        64,
        TS,
    )?;
    verify(&r.f, &sign(&r.f))?.bind_native_reads(&r.f.store, &reads, &r.observation)
}
#[test]
fn retained_base_and_distinct_current_match_actual_executed_profile_without_mutation() {
    let r = ready();
    assert!(bind(&r).is_err(), "autocommit is not a captured snapshot");
    r.f.store.conn.execute_batch("BEGIN DEFERRED").unwrap();
    let before = r.f.store.conn.total_changes();
    let proof = bind(&r).unwrap();
    assert_eq!(
        proof.coordinates(),
        (r.source.base_tx, r.writer.head_tx, TS, 4)
    );
    assert_ne!(proof.digest(), proof.evidence_digest());
    assert_eq!(proof.digest(), bind(&r).unwrap().digest());
    assert_eq!(before, r.f.store.conn.total_changes());
    assert!(
        !r.f.store.conn.is_autocommit(),
        "caller snapshot remains owned by caller"
    );
    r.f.store.conn.execute_batch("ROLLBACK").unwrap();
}
#[test]
fn valid_signed_wrong_values_profile_scope_and_source_hash_are_refused() {
    for mutation in [
        "base", "preimage", "profile", "scope", "hash", "head", "epoch",
    ] {
        let mut r = ready();
        match mutation {
            "base" => r.f.slots[0].base = b"[]".to_vec(),
            "preimage" => r.f.slots[0].preimage = r.f.slots[0].base.clone(),
            "profile" => {
                r.f.binding.profile.digest = [8; 32];
                r.f.slots[0].profile = r.f.binding.profile.clone();
            }
            "scope" => {
                r.f.slots[0].entity = "urn:reads:foreign".into();
            }
            "hash" => r.source.base_slice_hash = ContentDigest([8; 32]),
            "head" => r.writer.head_tx += 1,
            "epoch" => {
                r.writer.log_epoch.push('x');
                r.source.log_epoch = r.writer.log_epoch.clone();
            }
            _ => unreachable!(),
        }
        r.f.store.conn.execute_batch("BEGIN DEFERRED").unwrap();
        assert!(bind(&r).is_err(), "accepted {mutation}");
        assert!(!r.f.store.conn.is_autocommit());
        r.f.store.conn.execute_batch("ROLLBACK").unwrap();
    }
}
#[test]
fn native_history_work_budget_is_not_bypassed_by_small_visible_result() {
    let r = ready();
    let entity = r.f.store.lookup("urn:reads:e").unwrap().unwrap();
    let predicate = r.f.store.lookup("urn:p").unwrap().unwrap();
    // All invisible at the requested valid time; physical rows still count.
    let tx = i64::try_from(r.writer.head_tx).unwrap();
    for index in 0..4096 {
        let value = Value::Str(format!("invisible-{index}")).to_bytes();
        r.f.store.conn.execute("INSERT INTO facts(g,e,a,v,tx,valid_from,valid_to,op) VALUES(0,?1,?2,?3,?4,?5,?5,1)", rusqlite::params![entity,predicate,value,tx,TS]).unwrap();
    }
    r.f.store.conn.execute_batch("BEGIN DEFERRED").unwrap();
    let before = r.f.store.conn.total_changes();
    assert!(bind(&r).is_err());
    assert_eq!(before, r.f.store.conn.total_changes());
    r.f.store.conn.execute_batch("ROLLBACK").unwrap();
}

#[test]
fn unexecuted_profile_and_actual_moved_head_cannot_be_blessed() {
    let mut r = ready();
    // A real later native write, while the signed evidence and old cut remain.
    let datum = Datum {
        entity: r.f.store.intern("urn:reads:other").unwrap(),
        attribute: r.f.store.intern("urn:other").unwrap(),
        value: Value::Str("later".into()),
        valid_from: TS.into(),
        valid_to: None,
        op: Op::Assert,
    };
    r.f.store.transact(&[datum], TS, None, None).unwrap();
    r.f.store.conn.execute_batch("BEGIN DEFERRED").unwrap();
    assert!(
        bind(&r).is_err(),
        "actual head changed since captured coordinates"
    );
    r.f.store.conn.execute_batch("ROLLBACK").unwrap();

    let mut store = Store::open_in_memory().unwrap();
    let datum = Datum {
        entity: store.intern("urn:reads:e").unwrap(),
        attribute: store.intern("urn:p").unwrap(),
        value: Value::Str("no shapes".into()),
        valid_from: TS.into(),
        valid_to: None,
        op: Op::Assert,
    };
    let (result, observations) = store.observe_validator(|s| s.transact(&[datum], TS, None, None));
    result.unwrap();
    assert_eq!(observations.len(), 1);
    assert!(
        observed_profile_digest(&observations[0]).is_err(),
        "no execution is UNKNOWN"
    );
}

#[test]
fn signed_scope_mismatch_refuses_before_native_history_access() {
    let mut r = ready();
    r.f.slots[0].entity = "urn:reads:foreign".into();
    // The original requested slot exists. Any attempt to read it now produces
    // a native SQLite missing-index error, distinct from the scope refusal.
    r.f.store
        .conn
        .execute_batch("DROP INDEX idx_geav; BEGIN DEFERRED")
        .unwrap();
    assert!(
        matches!(bind(&r), Err(Error::CannotVerify(_))),
        "scope must refuse before native slot SQL"
    );
    r.f.store.conn.execute_batch("ROLLBACK").unwrap();
}
