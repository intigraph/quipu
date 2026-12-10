use super::*;
use crate::store::graph_owner::mini_fork::{
    MemberRole, MiniForkMember,
    local::{MaterializeSpec, MiniQuipu, materialize_on_legacy},
    merge::{self, MergeBack, MergeMode, MergeRequest},
    tests::{FROM, LEG, PROV, home, private_dir},
};
use crate::{
    schema::ROOT_GRAPH_IRI,
    store::Datum,
    types::{Op, Value},
};

const LATER: &str = "2026-02-01T00:00:00Z";

fn spec(name: &str) -> MaterializeSpec {
    MaterializeSpec {
        name: name.into(),
        base_row_budget: 10_000,
        created_at: FROM.into(),
        members: vec![
            MiniForkMember {
                iri: ROOT_GRAPH_IRI.into(),
                role: MemberRole::Writable,
            },
            MiniForkMember {
                iri: LEG.into(),
                role: MemberRole::Writable,
            },
            MiniForkMember {
                iri: PROV.into(),
                role: MemberRole::Reference,
            },
        ],
    }
}

fn datum(s: &Store, value: &str, op: Op) -> Datum {
    Datum {
        entity: s.intern("urn:item").unwrap(),
        attribute: s.intern("urn:value").unwrap(),
        value: Value::Str(value.into()),
        valid_from: FROM.into(),
        valid_to: None,
        op,
    }
}

fn write(home: &mut Store, graph: &str, value: &str, op: Op) {
    let g = if graph == ROOT_GRAPH_IRI {
        0
    } else {
        home.committed_graph_id(graph).unwrap().unwrap()
    };
    let d = datum(home, value, op);
    home.ownership_operation(|s| s.transact_to_graph(&[d], LATER, None, None, g))
        .unwrap();
}

fn entry(home: &Store) -> MiniForkEntry {
    super::super::super::mini_fork_entry(home, "worker")
        .unwrap()
        .unwrap()
}

fn merge_req() -> MergeRequest<'static> {
    MergeRequest {
        name: "worker",
        mode: MergeMode::Atomic,
        decided: None,
        timestamp: LATER,
        actor: None,
    }
}

#[test]
fn refresh_matches_fresh_fork_and_preserves_read_through_references() {
    let dir = private_dir();
    let mut h = home();
    let path = dir.path().join("mini.db");
    let mini = materialize_on_legacy(&h.catalog, &mut h.legacy, &spec("worker"), &path).unwrap();
    let id = mini.store().store_id().unwrap();
    let old = entry(&h.legacy);
    drop(mini);
    write(&mut h.legacy, LEG, "noted", Op::Retract);
    write(&mut h.legacy, LEG, "changed", Op::Assert);
    write(&mut h.legacy, ROOT_GRAPH_IRI, "root", Op::Assert);
    let receipt = refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "worker").unwrap();
    assert_eq!(receipt.rows_applied, 3);
    assert!(receipt.after.base.local_tx > old.base.local_tx);
    let mini = MiniQuipu::open_recorded(&path).unwrap();
    assert_eq!(mini.store().store_id().unwrap(), id);
    assert_eq!(mini.entry(), &entry(&h.legacy));
    assert_eq!(mini.entry().references, old.references);
    let reference_rows: i64 = mini
        .store()
        .conn
        .query_row(
            "SELECT COUNT(*) FROM facts WHERE g IN (SELECT g FROM mini_quipu_references)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(reference_rows, 0);
    let fresh = materialize_on_legacy(
        &h.catalog,
        &mut h.legacy,
        &spec("fresh"),
        &dir.path().join("fresh.db"),
    )
    .unwrap();
    assert_eq!(mini.entry().base.local_tx, fresh.entry().base.local_tx);
    assert_eq!(
        crate::applier::live_digest(mini.store()),
        crate::applier::live_digest(fresh.store())
    );
    for query in [
        "SELECT ?s ?p ?o WHERE { ?s ?p ?o } ORDER BY ?s ?p ?o",
        "SELECT ?s ?p ?o FROM <urn:legacy-notes> WHERE { ?s ?p ?o } ORDER BY ?s ?p ?o",
    ] {
        let resolved = |store: &Store| {
            let result = crate::sparql::query(store, query).unwrap();
            result
                .rows()
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|(key, value)| {
                            (
                                key.clone(),
                                crate::rdf::value_to_term(store, value).unwrap().to_string(),
                            )
                        })
                        .collect::<std::collections::BTreeMap<_, _>>()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(resolved(mini.store()), resolved(fresh.store()));
    }
    drop(mini);
    // A second refresh with no home transactions is a stable no-op.
    let again = refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "worker").unwrap();
    assert_eq!(again.rows_applied, 0);
    assert_eq!(again.new_head, receipt.new_head);
}

#[test]
fn pending_or_held_local_work_refuses_without_advancing_either_cut() {
    let dir = private_dir();
    let mut h = home();
    let path = dir.path().join("mini.db");
    let mut mini =
        materialize_on_legacy(&h.catalog, &mut h.legacy, &spec("worker"), &path).unwrap();
    let d = datum(mini.store(), "local", Op::Assert);
    mini.transact(ROOT_GRAPH_IRI, &[d], LATER, None).unwrap();
    let old = entry(&h.legacy);
    let head = mini.head().unwrap();
    drop(mini);
    write(&mut h.legacy, ROOT_GRAPH_IRI, "home", Op::Assert);
    let before = std::fs::read(&path).unwrap();
    let err = refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "worker").unwrap_err();
    assert_eq!(err.mini_quipu_refusal(), Some(Refusal::RefreshUnmerged));
    assert_eq!(entry(&h.legacy), old);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(
        MiniQuipu::open_recorded(&path).unwrap().head().unwrap(),
        head
    );
    // A held receipt must refuse even at its recorded merged head.
    h.legacy
        .ownership_operation(|s| {
            let mut held = old.clone();
            held.merged_head = Some(head.tx);
            held.last_merge = Some(super::super::super::LastMerge {
                merge_id: "fixture".into(),
                incoming: "fixture".into(),
                held: 1,
                base: super::super::super::MergeBase::Home,
                head_digest: "fixture".into(),
            });
            s.conn.execute(
                "UPDATE mini_quipu_forks SET entry=?1 WHERE name='worker'",
                [encode(&held)?],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "worker")
            .unwrap_err()
            .mini_quipu_refusal(),
        Some(Refusal::RefreshUnmerged)
    );
}

#[test]
fn an_unserved_epoch_refuses_with_typed_refork_required_and_no_local_writes() {
    let dir = private_dir();
    let mut h = home();
    let path = dir.path().join("mini.db");
    drop(materialize_on_legacy(&h.catalog, &mut h.legacy, &spec("worker"), &path).unwrap());
    let old = entry(&h.legacy);
    h.legacy
        .ownership_operation(|s| s.mint_log_epoch("fixture compaction"))
        .unwrap();
    let before = std::fs::read(&path).unwrap();
    let err = refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "worker").unwrap_err();
    assert_eq!(err.mini_quipu_refusal(), Some(Refusal::ReforkRequired));
    assert_eq!(entry(&h.legacy), old);
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn interrupted_refresh_is_atomic_fenced_and_reconciles_idempotently() {
    for point in [
        "prepared",
        "transaction-applied",
        "before-local-commit",
        "local-committed",
        "home-committed",
    ] {
        let dir = private_dir();
        let mut h = home();
        let path = dir.path().join("mini.db");
        let mini =
            materialize_on_legacy(&h.catalog, &mut h.legacy, &spec("worker"), &path).unwrap();
        let old = entry(&h.legacy);
        let old_digest = crate::applier::live_digest(mini.store());
        drop(mini);
        write(&mut h.legacy, LEG, "noted", Op::Retract);
        write(&mut h.legacy, LEG, "new", Op::Assert);
        let err = h
            .legacy
            .ownership_operation(|s| {
                refresh(s, &h.catalog, &path, "worker", |phase| {
                    if phase == point {
                        Err(Error::Store("injected interruption".into()))
                    } else {
                        Ok(())
                    }
                })
            })
            .unwrap_err();
        assert!(err.to_string().contains("injected"), "{point}: {err}");
        let local = read::open_strict(&path, || {}).unwrap();
        let prepared = pending(&local).unwrap().unwrap();
        if ["prepared", "transaction-applied", "before-local-commit"].contains(&point) {
            assert_eq!(descriptor(&local).unwrap(), old, "{point}");
            assert_eq!(crate::applier::live_digest(&local), old_digest, "{point}");
        } else {
            assert_eq!(descriptor(&local).unwrap(), prepared.after, "{point}");
        }
        assert_eq!(
            MiniQuipu::open_recorded(&path)
                .err()
                .unwrap()
                .mini_quipu_refusal(),
            Some(Refusal::RefreshPending)
        );
        drop(local);
        let raw = rusqlite::Connection::open(&path).unwrap();
        let refused = raw
            .execute(
                "INSERT INTO transactions(timestamp) VALUES ('2026-04-01T00:00:00Z')",
                [],
            )
            .unwrap_err();
        assert!(refused.to_string().contains("refresh-pending"));
        drop(raw);
        assert!(
            merge::merge_cold_on_legacy(&h.catalog, &mut h.legacy, &path, &merge_req()).is_err()
        );
        let recovered = refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "worker").unwrap();
        assert_eq!(recovered.rows_applied, 2, "{point}");
        let mut local = MiniQuipu::open_recorded(&path).unwrap();
        assert!(pending(&local.store).unwrap().is_none());
        assert_eq!(entry(&h.legacy), recovered.after);
        let d = datum(local.store(), "later-local", Op::Assert);
        local.transact(ROOT_GRAPH_IRI, &[d], LATER, None).unwrap();
        drop(local);
        // Home-fed additions and deletions are the new base, not proposals.
        let result =
            merge::merge_cold_on_legacy(&h.catalog, &mut h.legacy, &path, &merge_req()).unwrap();
        assert!(
            matches!(result, MergeBack::Merged(_)),
            "{point}: {result:?}"
        );
        let rows = h
            .legacy
            .current_facts_in_graph(h.legacy.committed_graph_id(LEG).unwrap().unwrap())
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].value, Value::Str("new".into()));
    }
}

#[test]
fn an_incomplete_feed_rolls_back_rows_and_cut_without_partial_refresh() {
    let dir = private_dir();
    let mut h = home();
    let path = dir.path().join("mini.db");
    let mini = materialize_on_legacy(&h.catalog, &mut h.legacy, &spec("worker"), &path).unwrap();
    let old = entry(&h.legacy);
    let rows = crate::applier::live_digest(mini.store());
    drop(mini);
    write(&mut h.legacy, LEG, "noted", Op::Retract);
    write(&mut h.legacy, LEG, "replacement", Op::Assert);
    // Even unsupported removal without rotating the epoch cannot report a
    // successful refresh when the served effects do not reproduce home.
    h.legacy
        .ownership_operation(|s| {
            s.conn.execute("DELETE FROM facts WHERE op=0", [])?;
            Ok(())
        })
        .unwrap();
    let err = refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "worker").unwrap_err();
    assert_eq!(err.mini_quipu_refusal(), Some(Refusal::ReforkRequired));
    let local = read::open_strict(&path, || {}).unwrap();
    assert_eq!(descriptor(&local).unwrap(), old);
    assert_eq!(crate::applier::live_digest(&local), rows);
    assert_eq!(entry(&h.legacy), old);
}

#[test]
fn history_removal_after_home_acknowledgement_keeps_the_mini_frozen() {
    let dir = private_dir();
    let mut h = home();
    let path = dir.path().join("mini.db");
    drop(materialize_on_legacy(&h.catalog, &mut h.legacy, &spec("worker"), &path).unwrap());
    write(&mut h.legacy, LEG, "next", Op::Assert);
    h.legacy
        .ownership_operation(|s| {
            refresh(s, &h.catalog, &path, "worker", |phase| {
                if phase == "home-committed" {
                    Err(Error::Store("injected acknowledgement loss".into()))
                } else {
                    Ok(())
                }
            })
        })
        .unwrap_err();
    h.legacy
        .ownership_operation(|s| s.mint_log_epoch("fixture compaction"))
        .unwrap();
    assert_eq!(
        refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "worker")
            .unwrap_err()
            .mini_quipu_refusal(),
        Some(Refusal::ReforkRequired)
    );
    let local = read::open_strict(&path, || {}).unwrap();
    assert!(pending(&local).unwrap().is_some());
}

#[test]
fn refresh_through_a_routed_owner_uses_the_same_writer_admission() {
    use crate::store::graph_owner::mini_fork::tests::DATA;
    let dir = private_dir();
    let h = home();
    let path = dir.path().join("mini.db");
    let mut spec = spec("worker");
    spec.members = [DATA, PROV]
        .into_iter()
        .map(|g| MiniForkMember {
            iri: g.into(),
            role: MemberRole::Writable,
        })
        .collect();
    drop(h.owner.materialize_mini_quipu(&spec, &path).unwrap());
    h.owner
        .mini_recovery(|s| {
            write(s, DATA, "next", Op::Assert);
            Ok(())
        })
        .unwrap();
    let receipt = h.owner.refresh_mini_quipu(&path, "worker").unwrap();
    assert_eq!(receipt.rows_applied, 1);
    assert_eq!(h.owner.mini_fork("worker").unwrap().unwrap(), receipt.after);
}
