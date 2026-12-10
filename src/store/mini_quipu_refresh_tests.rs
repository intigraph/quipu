use super::super::{
    MemberRole, MiniForkMember,
    local::{MaterializeSpec, materialize_on_legacy},
    tests::{FROM, Home, LEG, home, private_dir},
};
use super::*;
use crate::{
    schema::ROOT_GRAPH_IRI,
    store::Datum,
    types::{Op, Value},
};

const AT: &str = "2026-02-01T00:00:00Z";

#[test]
fn refresh_clean_mini_with_pinned_shapes() {
    let dir = private_dir();
    let mut h = home();
    let shapes = "@prefix sh: <http://www.w3.org/ns/shacl#> . <urn:shape> a sh:NodeShape; sh:targetSubjectsOf <urn:value>.";
    h.legacy
        .ownership_operation(|s| s.load_shapes("pinned", shapes, FROM))
        .unwrap();
    h.legacy
        .ownership_operation(|s| s.load_shapes("removed", shapes, FROM))
        .unwrap();
    assert!(
        h.legacy
            .ownership_operation(|s| s.remove_shapes("removed"))
            .unwrap()
    );
    let path = dir.path().join("mini.db");
    let mini = materialize_on_legacy(&h.catalog, &mut h.legacy, &spec("a"), &path).unwrap();
    assert_eq!(
        mini.store().latest_tx_id().unwrap(),
        mini.cut_position().unwrap()
    );
    assert!(
        mini.store()
            .conn
            .prepare("SELECT 1 FROM transactions WHERE source IS NULL OR source != ?1")
            .unwrap()
            .exists(["mini-quipu:a"])
            .unwrap()
    );
    drop(mini);
    change(&mut h, "new");
    refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "a", AT).unwrap();
    let mut mini = MiniQuipu::open_recorded(&path).unwrap();
    assert_eq!(snapshot(mini.store()), snapshot(&h.legacy));
    let local = datum(mini.store(), "local", Op::Assert);
    mini.transact(LEG, &[local], AT, None).unwrap();
    drop(mini);
    assert_eq!(
        refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "a", AT)
            .unwrap_err()
            .mini_quipu_refusal(),
        Some(Refusal::RefreshUnmerged)
    );
}

#[test]
fn refresh_refuses_a_shape_removed_after_the_cut() {
    let dir = private_dir();
    let mut h = home();
    let shapes = "@prefix sh: <http://www.w3.org/ns/shacl#> . <urn:shape> a sh:NodeShape; sh:targetSubjectsOf <urn:value>.";
    h.legacy
        .ownership_operation(|s| s.load_shapes("pinned", shapes, FROM))
        .unwrap();
    let path = dir.path().join("mini.db");
    drop(materialize_on_legacy(&h.catalog, &mut h.legacy, &spec("a"), &path).unwrap());
    assert!(
        h.legacy
            .ownership_operation(|s| s.remove_shapes("pinned"))
            .unwrap()
    );
    assert_eq!(
        refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "a", AT)
            .unwrap_err()
            .mini_quipu_refusal(),
        Some(Refusal::ShapePinDrift)
    );
}

#[cfg(feature = "shacl")]
#[test]
fn refresh_refuses_held_then_removes_a_value_rejected_by_merge_decision() {
    use super::super::merge::{MergeBack, MergeMode, MergeRequest};
    use crate::store::forks_merge::ForkResolutions;
    let dir = private_dir();
    let mut h = home();
    let shapes = "@prefix sh: <http://www.w3.org/ns/shacl#> . <urn:shape> a sh:NodeShape; sh:targetSubjectsOf <urn:value>; sh:property [sh:path <urn:value>; sh:maxCount 1].";
    h.legacy
        .ownership_operation(|s| s.load_shapes("one", shapes, FROM))
        .unwrap();
    let path = dir.path().join("mini.db");
    let mut mini = materialize_on_legacy(&h.catalog, &mut h.legacy, &spec("a"), &path).unwrap();
    let mut other = datum(mini.store(), "accepted", Op::Assert);
    other.entity = mini.store().intern("urn:other").unwrap();
    let local = vec![
        datum(mini.store(), "noted", Op::Retract),
        datum(mini.store(), "rejected", Op::Assert),
        other,
    ];
    mini.transact(LEG, &local, AT, None).unwrap();
    drop(mini);
    let g = h.legacy.committed_graph_id(LEG).unwrap().unwrap();
    let data = vec![
        datum(&h.legacy, "noted", Op::Retract),
        datum(&h.legacy, "home-wins", Op::Assert),
    ];
    h.legacy
        .ownership_operation(|s| s.transact_graph_batches_tx(&[(g, data)], AT, None, None))
        .unwrap();
    let request = MergeRequest {
        name: "a",
        mode: MergeMode::PartialSlot,
        decided: None,
        timestamp: AT,
        actor: None,
    };
    assert!(
        matches!(super::super::merge::merge_on_legacy(&h.catalog,&mut h.legacy,&path,&request).unwrap(),MergeBack::Merged(ref r) if r.held>0)
    );
    assert_eq!(
        refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "a", AT)
            .unwrap_err()
            .mini_quipu_refusal(),
        Some(Refusal::RefreshUnmerged)
    );
    let decisions = ForkResolutions::from([(
        (
            h.legacy.lookup("urn:item").unwrap().unwrap(),
            h.legacy.lookup("urn:value").unwrap().unwrap(),
        ),
        vec![Value::Str("home-wins".into())],
    )]);
    let request = MergeRequest {
        decided: Some((&decisions, "decision", "reviewer")),
        ..request
    };
    assert!(matches!(
        super::super::merge::merge_on_legacy(&h.catalog, &mut h.legacy, &path, &request).unwrap(),
        MergeBack::Merged(_)
    ));
    refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "a", AT).unwrap();
    let mini = MiniQuipu::open_recorded(&path).unwrap();
    assert_eq!(snapshot(mini.store()), snapshot(&h.legacy));
    assert!(
        !snapshot(mini.store())
            .iter()
            .any(|r| r.0.contains("rejected"))
    );
}

fn spec(name: &str) -> MaterializeSpec {
    MaterializeSpec {
        name: name.into(),
        created_at: FROM.into(),
        base_row_budget: 10_000,
        members: vec![
            MiniForkMember {
                iri: LEG.into(),
                role: MemberRole::Writable,
            },
            MiniForkMember {
                iri: ROOT_GRAPH_IRI.into(),
                role: MemberRole::Reference,
            },
        ],
    }
}

fn datum(store: &Store, value: &str, op: Op) -> Datum {
    Datum {
        entity: store.intern("urn:item").unwrap(),
        attribute: store.intern("urn:value").unwrap(),
        value: Value::Str(value.into()),
        valid_from: AT.into(),
        valid_to: None,
        op,
    }
}

fn change(h: &mut Home, value: &str) {
    let g = h.legacy.committed_graph_id(LEG).unwrap().unwrap();
    let d = datum(&h.legacy, value, Op::Assert);
    h.legacy
        .ownership_operation(|s| s.transact_graph_batches_tx(&[(g, vec![d])], AT, None, None))
        .unwrap();
}

fn snapshot(store: &Store) -> Vec<(String, String)> {
    super::super::member_journal(store, store.latest_tx_id().unwrap(), LEG)
        .unwrap()
        .rows()
        .iter()
        .map(|r| (r.triple.clone(), r.valid_from.clone()))
        .collect()
}

#[test]
fn refresh_equals_fresh_fork_and_subsequent_merge_keeps_home_changes() {
    let dir = private_dir();
    let mut h = home();
    let path = dir.path().join("mini.db");
    let initial = materialize_on_legacy(&h.catalog, &mut h.legacy, &spec("a"), &path).unwrap();
    let identity = initial.store().store_id().unwrap();
    drop(initial);
    change(&mut h, "new");
    let g = h.legacy.committed_graph_id(LEG).unwrap().unwrap();
    let retract = datum(&h.legacy, "noted", Op::Retract);
    h.legacy
        .ownership_operation(|s| s.transact_graph_batches_tx(&[(g, vec![retract])], AT, None, None))
        .unwrap();
    let reference = datum(&h.legacy, "reference-change", Op::Assert);
    h.legacy
        .ownership_operation(|s| {
            s.transact_graph_batches_tx(&[(0, vec![reference])], AT, None, None)
        })
        .unwrap();
    let receipt = refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "a", AT).unwrap();
    assert_eq!(receipt.rows_applied, 2);
    refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "a", AT).unwrap();
    let entry = super::super::mini_fork_entry(&h.legacy, "a")
        .unwrap()
        .unwrap();
    let mut refreshed = MiniQuipu::open(&path, &entry).unwrap();
    let fresh = materialize_on_legacy(
        &h.catalog,
        &mut h.legacy,
        &spec("b"),
        &dir.path().join("fresh.db"),
    )
    .unwrap();
    assert_eq!(snapshot(refreshed.store()), snapshot(fresh.store()));
    assert_eq!(refreshed.store().store_id().unwrap(), identity);
    assert!(
        refreshed
            .store()
            .current_facts_in_graph(0)
            .unwrap()
            .is_empty()
    );
    let d = datum(refreshed.store(), "local", Op::Assert);
    refreshed.transact(LEG, &[d], AT, None).unwrap();
    drop(refreshed);
    change(&mut h, "later-home");
    use super::super::merge::{MergeBack, MergeMode, MergeRequest};
    let request = MergeRequest {
        name: "a",
        mode: MergeMode::Atomic,
        decided: None,
        timestamp: AT,
        actor: None,
    };
    assert!(matches!(
        super::super::merge::merge_on_legacy(&h.catalog, &mut h.legacy, &path, &request).unwrap(),
        MergeBack::Merged(_)
    ));
    let all = snapshot(&h.legacy)
        .iter()
        .map(|r| r.0.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all.contains("later-home") && all.contains("local") && all.contains("new"));
    refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "a", AT).unwrap();
    let refreshed = MiniQuipu::open_recorded(&path).unwrap();
    assert_eq!(snapshot(refreshed.store()), snapshot(&h.legacy));
}

#[test]
fn refresh_refuses_unmerged_and_unserved_epoch_without_moving_cut() {
    let dir = private_dir();
    let mut h = home();
    let path = dir.path().join("mini.db");
    let mut mini = materialize_on_legacy(&h.catalog, &mut h.legacy, &spec("a"), &path).unwrap();
    let old = mini.entry().clone();
    let d = datum(mini.store(), "proposal", Op::Assert);
    mini.transact(LEG, &[d], AT, None).unwrap();
    drop(mini);
    let err = refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "a", AT).unwrap_err();
    assert_eq!(err.mini_quipu_refusal(), Some(Refusal::RefreshUnmerged));
    assert_eq!(
        super::super::mini_fork_entry(&h.legacy, "a")
            .unwrap()
            .unwrap(),
        old
    );
    h.legacy.mint_log_epoch("test removed history").unwrap();
    let err = refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "a", AT).unwrap_err();
    assert_eq!(err.mini_quipu_refusal(), Some(Refusal::ReforkRequired));
}

#[test]
fn refresh_crash_boundaries_recover_without_partial_rows_or_proposals() {
    for stage in [
        "after-local-fence",
        "after-home-intent",
        "mid-apply",
        "after-local-commit",
        "after-home-commit",
    ] {
        let dir = private_dir();
        let mut h = home();
        let path = dir.path().join("mini.db");
        let mini = materialize_on_legacy(&h.catalog, &mut h.legacy, &spec("a"), &path).unwrap();
        let old = snapshot(mini.store());
        let cut = mini.entry().base.local_tx;
        drop(mini);
        change(&mut h, "one");
        change(&mut h, "two");
        let err = refresh(&mut h.legacy, &h.catalog, &path, "a", AT, |at| {
            if at == stage {
                Err(Error::InvalidValue("injected crash".into()))
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert!(err.to_string().contains("injected crash"));
        let mut local = MiniQuipu::open_recorded(&path).unwrap();
        let entry = local.entry().clone();
        if ["after-local-fence", "after-home-intent", "mid-apply"].contains(&stage) {
            assert_eq!(snapshot(local.store()), old, "{stage}");
            assert_eq!(entry.base.local_tx, cut);
        } else {
            assert_eq!(snapshot(local.store()), snapshot(&h.legacy), "{stage}");
        }
        let d = datum(local.store(), "forbidden", Op::Assert);
        assert!(local.transact(LEG, &[d], AT, None).is_err(), "{stage}");
        drop(local);
        refresh_on_legacy(&h.catalog, &mut h.legacy, &path, "a", AT).unwrap();
        let local = MiniQuipu::open_recorded(&path).unwrap();
        assert_eq!(snapshot(local.store()), snapshot(&h.legacy), "{stage}");
        assert!(state::marker(local.store()).unwrap().is_none());
        check(&h.legacy, "a").unwrap();
    }
}
