//! M2 exit proof: a fresh identity, members copied at the cut, a byte-copied
//! home file refused, local writes under the pinned gate, and X6/X8 each
//! refusing with nothing written.
use super::super::tests::{DATA, FROM, Home, LEG, PROV, home};
use super::super::{base_digest, member_journal};
use super::*;
use crate::{
    store::Datum,
    types::{Op, Value},
};
use std::path::PathBuf;

const SHAPES: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
<urn:value-shape> a sh:NodeShape ; sh:targetSubjectsOf <urn:value> ;
  sh:property [ sh:path <urn:value> ; sh:datatype xsd:string ] .";
const LATER: &str = "2026-02-01T00:00:00Z";

fn spec(members: &[(&str, MemberRole)]) -> MaterializeSpec {
    MaterializeSpec {
        base_row_budget: 10_000,
        name: "agent-a".into(),
        members: members
            .iter()
            .map(|(iri, role)| super::super::MiniForkMember {
                iri: (*iri).into(),
                role: *role,
            })
            .collect(),
        created_at: FROM.into(),
    }
}

use super::super::MemberRole::{self, Reference, Writable};

fn datum(store: &Store, entity: &str, value: Value) -> Datum {
    Datum {
        entity: store.intern(entity).unwrap(),
        attribute: store.intern("urn:value").unwrap(),
        value,
        valid_from: LATER.into(),
        valid_to: None,
        op: Op::Assert,
    }
}

fn legacy_write(home: &mut Home, graph: &str, value: &str) {
    let g = if graph == ROOT_GRAPH_IRI {
        0
    } else {
        home.legacy.committed_graph_id(graph).unwrap().unwrap()
    };
    let d = datum(&home.legacy, "urn:item", Value::Str(value.into()));
    home.legacy
        .ownership_operation(|s| s.transact_graph_batches_tx(&[(g, vec![d])], LATER, None, None))
        .unwrap();
}

/// (fact rows, transactions) — the "nothing written" measure.
fn footprint(store: &Store) -> (i64, i64) {
    let count = |sql: &str| store.conn.query_row(sql, [], |r| r.get(0)).unwrap();
    (
        count("SELECT count(*) FROM facts"),
        count("SELECT count(*) FROM transactions"),
    )
}

fn values(store: &Store, graph: &str) -> Vec<(String, String)> {
    let journal = member_journal(store, store.latest_tx_id().unwrap(), graph).unwrap();
    journal
        .rows()
        .iter()
        .map(|r| (r.triple.clone(), r.valid_from.clone()))
        .collect()
}

fn pinned_legacy(dir: &std::path::Path) -> (Home, MiniQuipu, PathBuf) {
    let mut home = home();
    legacy_write(&mut home, ROOT_GRAPH_IRI, "reference-at-cut");
    home.legacy
        .ownership_operation(|s| s.load_shapes("home-shapes", SHAPES, FROM))
        .unwrap();
    let path = dir.join("mini.db");
    let mq = materialize_on_legacy(
        &home.catalog,
        &mut home.legacy,
        &spec(&[(LEG, Writable), (ROOT_GRAPH_IRI, Reference)]),
        &path,
    )
    .unwrap();
    (home, mq, path)
}

#[test]
fn materialize_mints_a_fresh_identity_and_copies_members_at_the_cut() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (mut home, mq, _) = pinned_legacy(dir.path());
    let entry = mq.entry().clone();
    let local = mq.store();
    assert_ne!(local.store_id().unwrap(), home.legacy_id);
    assert_ne!(local.log_epoch().unwrap(), home.legacy.log_epoch().unwrap());
    assert_eq!(
        (entry.store_id.clone(), entry.log_epoch.clone()),
        (local.store_id().unwrap(), local.log_epoch().unwrap())
    );
    assert_eq!(
        super::super::mini_fork_entry(&home.legacy, "agent-a").unwrap(),
        Some(entry.clone())
    );
    assert!(super::super::is_mini_quipu(local).unwrap());
    // Valid time is carried on the writable member. The reference member is
    // read-through: recorded, none of its rows copied, and read at home.
    assert_eq!(values(local, LEG), values(&home.legacy, LEG));
    assert!(values(local, ROOT_GRAPH_IRI).is_empty());
    assert!(!values(&home.legacy, ROOT_GRAPH_IRI).is_empty());
    let current = crate::store::AsOf {
        tx: None,
        valid_at: None,
    };
    match mq
        .member_rows_as_of(ROOT_GRAPH_IRI, &current, Some(&home.legacy))
        .unwrap()
    {
        super::Answered::Home(rows) => assert!(
            rows.iter().any(|r| r.triple.contains("reference-at-cut")),
            "{rows:?}"
        ),
        other @ super::Answered::Local(_) => panic!("{other:?}"),
    }
    assert!(values(local, LEG).iter().any(|(_, from)| from == FROM));
    // Home writes after the cut never reach the mini-Quipu.
    legacy_write(&mut home, LEG, "after-the-cut");
    assert_ne!(values(local, LEG), values(&home.legacy, LEG));
    // Pinned shapes revision equals the recorded one.
    let pinned = super::super::base::shapes_hash(local, local.latest_tx_id().unwrap()).unwrap();
    assert_eq!(pinned, entry.shapes_hash);
}

#[test]
fn routed_owner_materializes_its_whole_set_at_the_recorded_digest() {
    let home = home();
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let path = dir.path().join("mini.db");
    let mq = home
        .owner
        .materialize_mini_quipu(&spec(&[(DATA, Writable), (PROV, Writable)]), &path)
        .unwrap();
    assert_eq!(mq.entry().base.store_id, home.routed_id);
    assert_ne!(mq.store().store_id().unwrap(), home.routed_id);
    let head = mq.store().latest_tx_id().unwrap();
    let journals: Vec<_> = [DATA, PROV]
        .iter()
        .map(|g| member_journal(mq.store(), head, g).unwrap())
        .collect();
    assert_eq!(base_digest(&journals).unwrap(), mq.entry().base_digest);
    drop(mq);
    let entry = home.owner.mini_fork("agent-a").unwrap().unwrap();
    assert!(MiniQuipu::open(&path, &entry).is_ok());
}

#[test]
fn a_byte_copied_home_file_is_not_accepted_as_a_mini_quipu() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (home, mq, path) = pinned_legacy(dir.path());
    let entry = mq.entry().clone();
    drop(mq);
    assert!(MiniQuipu::open(&path, &entry).is_ok());
    let copy = dir.path().join("copied-home.db");
    home.legacy
        .conn
        .execute("VACUUM INTO ?1", [copy.to_str().unwrap()])
        .unwrap();
    let copied = Store::open(copy.to_str().unwrap()).unwrap();
    assert_eq!(
        copied.store_id().unwrap(),
        home.legacy_id,
        "store_id survives a copy"
    );
    drop(copied);
    let err = MiniQuipu::open(&copy, &entry).err().unwrap().to_string();
    assert!(err.contains("not a mini-Quipu"), "{err}");
}

// The pinned shapes gate exists only with SHACL; without it nothing refuses.
#[cfg(feature = "shacl")]
#[test]
fn local_writes_pass_the_pinned_shapes_gate() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mut mq, _) = pinned_legacy(dir.path());
    let ok = datum(mq.store(), "urn:local", Value::Str("local".into()));
    let tx = mq.transact(LEG, &[ok], LATER, Some("agent")).unwrap();
    assert_eq!(tx, mq.store().latest_tx_id().unwrap());
    let before = footprint(mq.store());
    let bad = datum(mq.store(), "urn:bad", Value::Int(5));
    let err = mq.transact(LEG, &[bad], LATER, Some("agent")).unwrap_err();
    let text = err.to_string().to_lowercase();
    assert!(
        text.contains("shacl") || text.contains("shape") || text.contains("datatype"),
        "{err}"
    );
    assert_eq!(footprint(mq.store()), before);
}

#[test]
fn x6_reference_write_refuses_with_nothing_written() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mut mq, _) = pinned_legacy(dir.path());
    let before = footprint(mq.store());
    let d = datum(mq.store(), "urn:item", Value::Str("changed".into()));
    let err = mq
        .transact(ROOT_GRAPH_IRI, std::slice::from_ref(&d), LATER, None)
        .unwrap_err();
    assert!(
        err.to_string().contains("X6 read-only-reference-member"),
        "{err}"
    );
    assert_eq!(footprint(mq.store()), before);
    // The backstop holds on the file's ordinary pipeline, not only the wrapper.
    let err = mq
        .store
        .transact_to_graph(&[d], LATER, None, None, 0)
        .unwrap_err();
    assert!(err.to_string().contains("X6"), "{err}");
    assert_eq!(footprint(mq.store()), before);
    // A raw insert is refused by the backstop too. A read-through member has
    // no local rows, so there is nothing for a delete or update to touch.
    let g = graph_id(mq.store(), ROOT_GRAPH_IRI).unwrap();
    let err = mq
        .store
        .conn
        .execute(
            "INSERT INTO facts (e, a, v, g, tx, valid_from, op) \
             SELECT e, a, v, ?1, tx, valid_from, 1 FROM facts LIMIT 1",
            [g],
        )
        .unwrap_err();
    assert!(err.to_string().contains("X6"), "{err}");
    let rows: i64 = mq
        .store
        .conn
        .query_row("SELECT count(*) FROM facts WHERE g = ?1", [g], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0);
    assert_eq!(footprint(mq.store()), before);
}

#[test]
fn x8_home_cursor_locally_and_local_cursor_at_home_refuse_with_nothing_written() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (home, mq, _) = pinned_legacy(dir.path());
    let (local_before, home_before) = (footprint(mq.store()), footprint(&home.legacy));
    let home_cursor = StoreCursor::head(&home.legacy).unwrap();
    let local_cursor = mq.head().unwrap();
    let err = mq.at(&home_cursor).err().unwrap().to_string();
    assert!(err.contains("X8 foreign-cursor"), "{err}");
    let err = local_cursor.admit(&home.legacy).err().unwrap().to_string();
    assert!(err.contains("X8 foreign-cursor"), "{err}");
    // Same tx number, other identity: the number alone is never a position.
    let forged = StoreCursor {
        tx: local_cursor.tx,
        ..home_cursor.clone()
    };
    assert!(mq.at(&forged).is_err());
    assert_eq!(mq.at(&local_cursor).ok().unwrap().tx, Some(local_cursor.tx));
    assert_eq!(
        home_cursor.admit(&home.legacy).ok().unwrap().tx,
        Some(home_cursor.tx)
    );
    assert_eq!(
        (footprint(mq.store()), footprint(&home.legacy)),
        (local_before, home_before)
    );
}

#[test]
fn a_home_refusal_leaves_no_file_and_no_entry() {
    let mut home = home();
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let path = dir.path().join("mini.db");
    let before = footprint(&home.legacy);
    let err = materialize_on_legacy(
        &home.catalog,
        &mut home.legacy,
        &spec(&[(LEG, Writable), (DATA, Writable)]),
        &path,
    )
    .err()
    .unwrap()
    .to_string();
    assert!(err.contains("X4"), "{err}");
    assert!(!path.exists());
    assert_eq!(footprint(&home.legacy), before);
    assert_eq!(super::super::mini_fork_count(&home.legacy).unwrap(), 0);
}

#[test]
fn a_fill_failure_after_record_leaves_no_file_no_entry_and_frees_the_name() {
    let mut home = home();
    legacy_write(&mut home, ROOT_GRAPH_IRI, "reference-at-cut");
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let path = dir.path().join("mini.db");
    let members = spec(&[(LEG, Writable), (ROOT_GRAPH_IRI, Reference)]);
    let (catalog, legacy) = (&home.catalog, std::cell::RefCell::new(&mut home.legacy));
    let err = materialize(
        &path,
        &members,
        || legacy.borrow_mut().allocate_term_space("test"),
        |request| super::super::record_on_legacy(catalog, &mut legacy.borrow_mut(), request),
        |_dest, entry| {
            // The entry exists at this point: the failure is after `record`.
            assert!(
                super::super::mini_fork_entry(&legacy.borrow(), &entry.name)
                    .unwrap()
                    .is_some()
            );
            Err(crate::mini_quipu_refusal::Refusal::Invalid.error("injected fill failure"))
        },
        |_entry| Ok(()),
        |entry| super::super::forget_on_legacy(&mut legacy.borrow_mut(), entry),
    )
    .err()
    .unwrap()
    .to_string();
    assert!(err.contains("injected fill failure"), "{err}");
    assert!(!path.exists());
    assert_eq!(super::super::mini_fork_count(&home.legacy).unwrap(), 0);
    // The name was not consumed: a retry under it succeeds.
    let mq = materialize_on_legacy(&home.catalog, &mut home.legacy, &members, &path).unwrap();
    assert_eq!(mq.entry().name, "agent-a");
    assert_eq!(super::super::mini_fork_count(&home.legacy).unwrap(), 1);
}

#[test]
fn a_post_reservation_failure_reports_its_wrapped_cause_and_stage() {
    let mut home = home();
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let path = dir.path().join("mini.db");
    let members = spec(&[(LEG, Writable)]);
    let (catalog, legacy) = (&home.catalog, std::cell::RefCell::new(&mut home.legacy));
    let err = materialize(
        &path,
        &members,
        || legacy.borrow_mut().allocate_term_space("test"),
        |request| super::super::record_on_legacy(catalog, &mut legacy.borrow_mut(), request),
        |dest, _entry| {
            // A real SQLite failure inside the fill transaction.
            dest.conn
                .execute("INSERT INTO no_such_table VALUES (1)", [])?;
            Ok(())
        },
        |_entry| Ok(()),
        |entry| super::super::forget_on_legacy(&mut legacy.borrow_mut(), entry),
    )
    .err()
    .unwrap();
    assert_eq!(
        err.mini_quipu_refusal(),
        Some(crate::mini_quipu_refusal::Refusal::CleanupUnknown)
    );
    let cause = err
        .mini_quipu_cause()
        .expect("the wrapped cause is retained");
    assert_eq!(cause.stage, "fill");
    assert_eq!(cause.kind(), "sqlite:Unknown");
    assert!(
        cause.error.to_string().contains("no_such_table"),
        "{}",
        cause.error
    );
    let text = err.to_string();
    assert!(
        text.contains("no_such_table") && text.contains("after fill"),
        "{text}"
    );
    assert!(!path.exists());
    assert_eq!(super::super::mini_fork_count(&legacy.borrow()).unwrap(), 0);

    // A refusal raised by a later step keeps its own typed reason as the kind.
    let err = materialize(
        &path,
        &members,
        || legacy.borrow_mut().allocate_term_space("test-second"),
        |_request| Err(crate::mini_quipu_refusal::Refusal::DigestDrift.error("drift")),
        |_dest, _entry| Ok(()),
        |_entry| Ok(()),
        |_entry| Ok(()),
    )
    .err()
    .unwrap();
    let cause = err.mini_quipu_cause().unwrap();
    assert_eq!(cause.stage, "record");
    assert_eq!(cause.kind(), "mini-quipu-refusal:digest-drift");
}

/// A blank-node subject never reaches `fill`: the base digest in `record`
/// refuses an unskolemized row before any entry is written.
#[test]
fn a_blank_node_member_refuses_with_no_file_and_no_entry() {
    let mut home = home();
    let d = datum(&home.legacy, "_:b1", Value::Str("blank".into()));
    let g = home.legacy.committed_graph_id(LEG).unwrap().unwrap();
    home.legacy
        .ownership_operation(|s| s.transact_graph_batches_tx(&[(g, vec![d])], LATER, None, None))
        .unwrap();
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let path = dir.path().join("mini.db");
    let err = materialize_on_legacy(
        &home.catalog,
        &mut home.legacy,
        &spec(&[(LEG, Writable)]),
        &path,
    )
    .err()
    .unwrap()
    .to_string();
    assert!(err.contains("skolemized"), "{err}");
    assert!(!path.exists());
    assert_eq!(super::super::mini_fork_count(&home.legacy).unwrap(), 0);
}

fn two_graph_mini(dir: &std::path::Path) -> (Home, MiniQuipu, PathBuf) {
    let home = home();
    home.owner
        .owner
        .writer
        .owned()
        .unwrap()
        .ownership_operation(|s| s.load_shapes("home-shapes", SHAPES, FROM))
        .unwrap();
    let path = dir.join("multi.db");
    let mq = home
        .owner
        .materialize_mini_quipu(&spec(&[(DATA, Writable), (PROV, Writable)]), &path)
        .unwrap();
    (home, mq, path)
}

/// The mini log key omits the graph, so one materializing tx cannot carry
/// the same claim in two members. A triple visible in both writable members
/// at the cut must still materialize, prove the digest, and keep the file's
/// `facts` indexes exactly as a fresh store defines them.
#[test]
fn the_same_triple_in_two_members_materializes_and_keeps_the_schema() {
    let home = home();
    {
        let mut writer = home.owner.owner.writer.owned().unwrap();
        for graph in [DATA, PROV] {
            let g = writer.committed_graph_id(graph).unwrap().unwrap();
            let d = datum(&writer, "urn:shared", Value::Str("same".into()));
            writer
                .ownership_operation(|s| {
                    s.transact_graph_batches_tx(&[(g, vec![d])], LATER, None, None)
                })
                .unwrap();
        }
    }
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let path = dir.path().join("shared.db");
    let mq = home
        .owner
        .materialize_mini_quipu(&spec(&[(DATA, Writable), (PROV, Writable)]), &path)
        .unwrap();
    for graph in [DATA, PROV] {
        assert!(
            values(mq.store(), graph)
                .iter()
                .any(|(triple, _)| triple.contains("urn:shared")),
            "{graph} lost the shared triple"
        );
    }
    let indexes = |store: &Store| -> Vec<(String, String)> {
        store
            .conn
            .prepare(
                "SELECT name, sql FROM sqlite_master WHERE type = 'index' \
                 AND tbl_name = 'facts' ORDER BY name",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                ))
            })
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap()
    };
    // A fresh store's schema, less the partial index that duplicates a full
    // one on an all-active mini (`mini_quipu_trim.rs`).
    let mut expected = indexes(&Store::open_in_memory().unwrap());
    expected.retain(|(name, _)| !super::trim::DUPLICATE_ON_ACTIVE.contains(&name.as_str()));
    assert_eq!(indexes(mq.store()), expected);
    let cache: i64 = mq
        .store()
        .conn
        .query_row("PRAGMA cache_size", [], |r| r.get(0))
        .unwrap();
    assert_ne!(cache, -262_144, "the bulk-copy page cache was not restored");
}

fn parts(mq: &MiniQuipu) -> Vec<(&'static str, Vec<Datum>)> {
    vec![
        (
            DATA,
            vec![datum(
                mq.store(),
                "urn:multi-item",
                Value::Str("item".into()),
            )],
        ),
        (
            PROV,
            vec![datum(
                mq.store(),
                "urn:multi-origin",
                Value::Str("origin".into()),
            )],
        ),
    ]
}

#[test]
fn ordinary_staging_cannot_reuse_an_atomic_graph_transaction() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mq, _path) = two_graph_mini(dir.path());
    let mut store = mq.store;
    let graph = store.committed_graph_id(DATA).unwrap().unwrap();
    let datums = vec![datum(
        &store,
        "urn:ordinary-reuse",
        Value::Str("value".into()),
    )];
    let before = footprint(&store);
    for source in [None, Some("ordinary"), Some("mini-quipu")] {
        store.conn.execute_batch("SAVEPOINT reuse_probe").unwrap();
        let tx = crate::transaction_auth::begin(&store.conn, LATER, None, source).unwrap();
        let result = store.stage_and_guard_in_transaction(
            &datums,
            LATER,
            None,
            source,
            graph,
            None,
            Some(tx),
        );
        let refused = matches!(&result, Err(crate::Error::InvalidValue(message))
            if message == "existing transaction is reserved for mapping lifecycle settlement");
        crate::store::release::rollback_release(&store.conn, "reuse_probe").unwrap();
        assert!(
            refused,
            "ordinary shared-tx staging must refuse source {source:?}"
        );
        assert_eq!(footprint(&store), before);
    }
}

#[cfg(feature = "shacl")]
#[test]
fn multi_graph_write_has_one_tx_and_merges_with_the_existing_receipt() {
    use super::super::merge::{MergeBack, MergeMode, MergeRequest};
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (home, mut mq, path) = two_graph_mini(dir.path());
    let before = footprint(mq.store());
    let batches = parts(&mq);
    let tx = mq.transact_graphs(&batches, LATER, Some("agent")).unwrap();
    assert_eq!(footprint(mq.store()), (before.0 + 2, before.1 + 1));
    assert_eq!(mq.head().unwrap().tx, tx);
    for (graph, ds) in &batches {
        let g = mq.store().committed_graph_id(graph).unwrap().unwrap();
        let stored: i64 = mq
            .store()
            .conn
            .query_row(
                "SELECT tx FROM facts WHERE g=?1 AND e=?2",
                [g, ds[0].entity],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, tx);
    }
    let req = MergeRequest {
        name: "agent-a",
        mode: MergeMode::Atomic,
        decided: None,
        timestamp: "2026-06-01T00:00:00Z",
        actor: Some("applier"),
    };
    let MergeBack::Merged(receipt) = home.owner.merge_mini_quipu(&path, &req).unwrap() else {
        panic!("expected merge");
    };
    assert_eq!(receipt.receive_tx.len(), 2);
    assert!(receipt.receive_tx.iter().all(|tx| *tx > 0));
    assert_eq!(receipt.decide_tx, vec![0, 0]);
    assert_eq!(receipt.held, 0);
    assert_eq!(receipt.rows.len(), 2);
    assert!(matches!(home.owner.merge_mini_quipu(&path, &req).unwrap(),
        MergeBack::AlreadyApplied(again) if again == receipt));
}

#[cfg(not(feature = "shacl"))]
#[test]
fn multi_graph_write_has_one_tx_requires_shacl_for_loaded_shapes() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (home, mut mq, _path) = two_graph_mini(dir.path());
    let before = (mq.head().unwrap(), footprint(mq.store()));
    let home_before = footprint(&home.owner.owner.writer.owned().unwrap());
    let batches = parts(&mq);
    let error = mq
        .transact_graphs(&batches, LATER, Some("agent"))
        .unwrap_err();
    assert!(matches!(error, Error::CannotVerify(message)
        if message == "write SHACL requires the shacl feature"));
    // Refusal must leave both owners unchanged and cannot create a receipt.
    assert_eq!((mq.head().unwrap(), footprint(mq.store())), before);
    let store = home.owner.owner.writer.owned().unwrap();
    assert_eq!(footprint(&store), home_before);
    assert!(
        super::super::retire::verify_receipts(&store, "agent-a")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn multi_graph_reference_and_nonmember_refusals_leave_head_unchanged() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mut mq, _) = pinned_legacy(dir.path());
    let before = (mq.head().unwrap(), footprint(mq.store()));
    let err = mq
        .transact_graphs(
            &[("urn:nonmember", vec![]), (ROOT_GRAPH_IRI, vec![])],
            LATER,
            None,
        )
        .unwrap_err();
    assert!(matches!(
        err.mini_quipu_refusal(),
        Some(crate::mini_quipu_refusal::Refusal::Local(
            LocalRefusal::X6ReferenceWrite
        ))
    ));
    assert_eq!((mq.head().unwrap(), footprint(mq.store())), before);
    for (graph, code) in [
        (ROOT_GRAPH_IRI, "X6"),
        ("urn:nonmember", "not a writable member"),
    ] {
        let d = datum(mq.store(), "urn:multi-item", Value::Str("value".into()));
        let before = (mq.head().unwrap(), footprint(mq.store()));
        let error = mq
            .transact_graphs(&[(LEG, vec![d.clone()]), (graph, vec![d])], LATER, None)
            .unwrap_err();
        assert!(error.to_string().contains(code), "{error}");
        assert_eq!((mq.head().unwrap(), footprint(mq.store())), before);
    }
}

#[test]
fn multi_graph_retired_fence_precedes_membership_checks() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mut mq, _) = pinned_legacy(dir.path());
    mq.store
        .conn
        .execute_batch(
            "CREATE TABLE mini_quipu_fence (
        id INTEGER PRIMARY KEY, name TEXT, last_merge TEXT, head INTEGER);
        INSERT INTO mini_quipu_fence VALUES (1, 'agent-a', 'abandoned', 0);",
        )
        .unwrap();
    let before = (mq.head().unwrap(), footprint(mq.store()));
    let err = mq
        .transact_graphs(&[(ROOT_GRAPH_IRI, vec![])], LATER, None)
        .unwrap_err();
    assert!(matches!(
        err.mini_quipu_refusal(),
        Some(crate::mini_quipu_refusal::Refusal::RetiredFence)
    ));
    assert_eq!((mq.head().unwrap(), footprint(mq.store())), before);
}

#[cfg(feature = "shacl")]
#[test]
fn multi_graph_second_part_shape_violation_rolls_back_first() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mut mq, _) = two_graph_mini(dir.path());
    let mut batches = parts(&mq);
    batches[1].1[0].value = Value::Int(5);
    let before = (mq.head().unwrap(), footprint(mq.store()));
    assert!(mq.transact_graphs(&batches, LATER, None).is_err());
    assert_eq!((mq.head().unwrap(), footprint(mq.store())), before);
    let events = mq
        .store()
        .events_after(0, 100, Some(&["write.refused".into()]), None)
        .unwrap();
    assert_eq!(events.len(), 1);
    let payload: serde_json::Value = serde_json::from_str(&events[0].payload).unwrap();
    assert_eq!(payload["gate"], "shacl");
    assert_eq!(payload["graph"], PROV);
    let valid = parts(&mq);
    mq.transact_graphs(&valid, LATER, None).unwrap();
}

#[test]
fn multi_graph_ambiguous_claims_and_unknown_members_write_nothing() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mut mq, _) = two_graph_mini(dir.path());
    let before = (mq.head().unwrap(), footprint(mq.store()));
    let d = parts(&mq)[0].1.clone();
    for batches in [
        vec![],
        vec![(DATA, d.clone()), (DATA, d.clone())],
        vec![(DATA, d.clone()), (PROV, d.clone())],
    ] {
        assert!(mq.transact_graphs(&batches, LATER, None).is_err());
        assert_eq!((mq.head().unwrap(), footprint(mq.store())), before);
    }
    mq.entry.writable.push("urn:missing".into());
    assert!(
        mq.transact_graphs(&[(DATA, d), ("urn:missing", vec![])], LATER, None)
            .unwrap_err()
            .to_string()
            .contains("unknown")
    );
    assert!(
        mq.store()
            .committed_graph_id("urn:missing")
            .unwrap()
            .is_none()
    );
    assert_eq!((mq.head().unwrap(), footprint(mq.store())), before);
}
#[path = "mini_quipu_read_tests.rs"]
mod read_only;

#[test]
fn routed_exact_key_receipt_reconciles_on_the_authorized_reader() {
    use super::super::merge::{MergeBack, MergeMode, MergeRequest, receipt::ReceiptKey};
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (home, mq, path) = two_graph_mini(dir.path());
    let cursor = mq.head().unwrap();
    let req = MergeRequest {
        name: "agent-a",
        mode: MergeMode::Atomic,
        decided: None,
        timestamp: "2026-04-01T00:00:00Z",
        actor: None,
    };
    let key = ReceiptKey::new(&cursor, &req).unwrap();
    assert!(home.owner.lookup_mini_receipt(&key).unwrap().is_none());
    drop(mq);
    let MergeBack::Merged(receipt) = home.owner.merge_mini_quipu(&path, &req).unwrap() else {
        panic!("first merge was not committed")
    };
    let before = home
        .owner
        .owner
        .writer
        .owned()
        .unwrap()
        .conn
        .total_changes();
    assert_eq!(home.owner.lookup_mini_receipt(&key).unwrap(), Some(receipt));
    assert_eq!(
        home.owner
            .owner
            .writer
            .owned()
            .unwrap()
            .conn
            .total_changes(),
        before
    );
}

// The local write runs the pinned write-SHACL gate, which needs the feature.
#[cfg(feature = "shacl")]
#[test]
fn recorded_open_writes_locally_and_home_merge_reverifies() {
    use super::super::merge::{MergeBack, MergeMode, MergeRequest};
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (home, mq, path) = two_graph_mini(dir.path());
    assert_eq!(mq.identity_source(), IdentitySource::Home);
    drop(mq);
    let recorded = MiniQuipu::recorded_entry_read_only(&path).unwrap();
    let mut mq = MiniQuipu::open_recorded(&path).unwrap();
    assert_eq!(recorded.store_id, mq.entry().store_id);
    assert_eq!(mq.identity_source(), IdentitySource::Recorded);
    mq.transact_graphs(&parts(&mq), LATER, Some("agent"))
        .unwrap();
    let req = MergeRequest {
        name: "agent-a",
        mode: MergeMode::Atomic,
        decided: None,
        timestamp: "2026-06-01T00:00:00Z",
        actor: Some("applier"),
    };
    // A recorded handle is usable locally, but merge re-admits its path
    // against HOME. Removing home authority must refuse without a write.
    let home_before = home.owner.owner.read(|s| Ok(footprint(s))).unwrap();
    let mut wrong = mq.entry().clone();
    wrong.log_epoch = "not-the-mini-epoch".into();
    home.owner
        .owner
        .writer
        .owned()
        .unwrap()
        .conn
        .execute(
            "UPDATE mini_quipu_forks SET entry = ?1 WHERE name = 'agent-a'",
            [serde_json::to_string(&wrong).unwrap()],
        )
        .unwrap();
    assert_eq!(
        home.owner
            .merge_mini_quipu(&path, &req)
            .unwrap_err()
            .mini_quipu_refusal(),
        Some(crate::mini_quipu_refusal::Refusal::Merge(
            super::super::merge::MergeRefusal::ForeignEpoch
        )),
    );
    assert_eq!(
        home.owner.owner.read(|s| Ok(footprint(s))).unwrap(),
        home_before
    );
    home.owner
        .owner
        .writer
        .owned()
        .unwrap()
        .conn
        .execute(
            "UPDATE mini_quipu_forks SET entry = ?1 WHERE name = 'agent-a'",
            [serde_json::to_string(mq.entry()).unwrap()],
        )
        .unwrap();
    assert!(matches!(
        home.owner.merge_mini_quipu(&path, &req).unwrap(),
        MergeBack::Merged(_)
    ));
}

fn recorded_refuses(sql: &str) {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mq, path) = two_graph_mini(dir.path());
    mq.store().conn.execute_batch(sql).unwrap();
    drop(mq);
    let error = MiniQuipu::open_recorded(&path).err().expect("must refuse");
    assert_eq!(
        error.mini_quipu_refusal(),
        Some(crate::mini_quipu_refusal::Refusal::WrongOwner)
    );
}

#[test]
fn recorded_open_refuses_missing_identity_row() {
    recorded_refuses("DELETE FROM mini_quipu_identity");
}

#[test]
fn recorded_open_refuses_malformed_entry() {
    recorded_refuses("UPDATE mini_quipu_identity SET entry = '{broken'");
}

#[test]
fn recorded_open_refuses_tampered_minted_identity() {
    recorded_refuses("UPDATE mini_quipu_identity SET store_id = 'tampered'");
}

#[test]
fn recorded_open_refuses_tampered_entry_identity() {
    recorded_refuses(
        "UPDATE mini_quipu_identity SET entry = json_set(entry, '$.store_id', 'tampered')",
    );
}

#[test]
fn recorded_open_refuses_home_and_byte_copy() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let path = dir.path().join("home.db");
    drop(Store::open(path.to_str().unwrap()).unwrap());
    let copy = dir.path().join("copy.db");
    std::fs::copy(&path, &copy).unwrap();
    for file in [path, copy] {
        assert_eq!(
            MiniQuipu::open_recorded(&file)
                .err()
                .unwrap()
                .mini_quipu_refusal(),
            Some(crate::mini_quipu_refusal::Refusal::WrongOwner),
        );
    }
}

#[test]
fn materializations_reserve_distinct_writable_spaces_in_the_home() {
    let mut home = home();
    legacy_write(&mut home, ROOT_GRAPH_IRI, "reference-at-cut");
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let mut members = spec(&[(LEG, Writable), (ROOT_GRAPH_IRI, Reference)]);
    let first = materialize_on_legacy(
        &home.catalog,
        &mut home.legacy,
        &members,
        &dir.path().join("first.db"),
    )
    .unwrap();
    members.name = "second".into();
    let mut second = materialize_on_legacy(
        &home.catalog,
        &mut home.legacy,
        &members,
        &dir.path().join("second.db"),
    )
    .unwrap();
    assert_eq!(home.legacy.local_term_space().unwrap(), 0);
    assert_eq!(first.store().local_term_space().unwrap(), 1);
    assert_eq!(second.store().local_term_space().unwrap(), 2);
    let data = datum(
        second.store(),
        "urn:example:new",
        Value::Ref(second.store().intern("urn:example:target").unwrap()),
    );
    second.transact(LEG, &[data], LATER, None).unwrap();
    let id = second.store().lookup("urn:example:new").unwrap().unwrap();
    assert_eq!(id / crate::schema::SPACE_SIZE, 2);
    let path = dir.path().join("second.db");
    drop(second);
    let reopened = Store::open(path.to_str().unwrap()).unwrap();
    assert_eq!(reopened.local_term_space().unwrap(), 2);
    assert_eq!(reopened.lookup("urn:example:new").unwrap(), Some(id));
}
