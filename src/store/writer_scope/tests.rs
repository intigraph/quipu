use super::*;
use crate::transaction_auth::{Identity, with_identity};
use crate::writer_scope::WriteOperation::*;

fn identity(name: &str) -> Identity {
    Identity {
        principal: format!("urn:test:{name}"),
        credential_id: Some(name.into()),
        auth_class: "scoped_named_bearer".into(),
        attestation: Default::default(),
    }
}

fn grant(store: &Store, name: &str, graph: &str) -> WriteGrant {
    WriteGrant {
        version: 1,
        id: name.into(),
        principal: format!("urn:test:{name}"),
        credential_id: name.into(),
        instance: store.writer_graph_instance(graph).unwrap(),
        operations: BTreeSet::from([Update, Episode, Knot, Set]),
        valid_from: 0,
        valid_until: crate::time::epoch_secs() + 3600,
        revision: 1,
        revoked: false,
        mint_scope: None,
        cas_scope: None,
        append_scope: None,
    }
}

fn store_payload(s: &Store, id: &str, payload: &str) {
    s.conn
        .execute(
            "UPDATE writer_grants SET payload=?2 WHERE id=?1",
            [id, payload],
        )
        .unwrap();
}

fn ready() -> Store {
    let s = Store::open_in_memory_test_ns().unwrap();
    for (name, graph) in [("alice", "urn:g:a"), ("bob", "urn:g:b")] {
        s.graph_create(graph).unwrap();
        s.writer_grant_apply(&grant(&s, name, graph)).unwrap();
    }
    s
}

fn transact(s: &mut Store, graph: &str) -> Result<i64> {
    let id = s.committed_graph_id(graph)?.unwrap();
    s.transact_to_graph(&[], &crate::time::now_iso(), None, None, id)
}

#[test]
fn two_principals_both_directions_independent_of_authority_flag() {
    for authority in [false, true] {
        let mut s = ready();
        s.governance_config_mut().enforce_authority = authority;
        for (name, allowed, foreign) in [
            ("alice", "urn:g:a", "urn:g:b"),
            ("bob", "urn:g:b", "urn:g:a"),
        ] {
            with_identity(Some(identity(name)), || {
                let tx = s
                    .with_writer_scope(Update, &BTreeSet::from([allowed.into()]), |s| {
                        transact(s, allowed)
                    })
                    .unwrap();
                assert_eq!(s.transaction_auth(tx).unwrap().unwrap(), identity(name));
                let before = s.latest_tx_id().unwrap();
                for targets in [
                    BTreeSet::from([foreign.into()]),
                    BTreeSet::from([allowed.into(), foreign.into()]),
                    BTreeSet::from([String::new()]),
                ] {
                    assert!(
                        s.with_writer_scope(Update, &targets, |s| transact(s, foreign))
                            .is_err()
                    );
                    assert_eq!(s.latest_tx_id().unwrap(), before);
                }
                // No owned capability, no low-level fallback.
                assert!(transact(&mut s, allowed).is_err());
                // Declared attribution cannot select the private server-audit
                // exception. Even an empty ROOT transaction must be refused.
                assert!(
                    s.with_writer_scope(Update, &BTreeSet::from([allowed.into()]), |s| {
                        s.transact(
                            &[],
                            &crate::time::now_iso(),
                            Some("quipu"),
                            Some("write-gate verdict"),
                        )
                    })
                    .is_err()
                );
                // The low-level gate checks the actual graph too, even if an
                // adapter erroneously declared only the allowed graph.
                assert!(
                    s.with_writer_scope(Update, &BTreeSet::from([allowed.into()]), |s| {
                        transact(s, allowed)?;
                        transact(s, foreign)
                    })
                    .is_err()
                );
                assert_eq!(s.latest_tx_id().unwrap(), before);
            });
        }
    }
}

#[test]
fn credential_operation_store_expiry_revocation_and_revision_are_binding() {
    let mut s = ready();
    let original = grant(&s, "alice", "urn:g:a");
    let targets = BTreeSet::from(["urn:g:a".into()]);
    let mut wrong_credential = identity("alice");
    wrong_credential.credential_id = Some("bob".into());
    with_identity(Some(wrong_credential), || {
        assert!(
            s.with_writer_scope(Update, &targets, |s| transact(s, "urn:g:a"))
                .is_err()
        );
    });
    for mode in ["operation", "expired", "future", "revoked"] {
        let mut g = original.clone();
        g.revision = match mode {
            "operation" => 2,
            "expired" => 3,
            "future" => 4,
            _ => 5,
        };
        match mode {
            "operation" => g.operations = BTreeSet::from([Knot]),
            "expired" => {
                g.valid_from = 0;
                g.valid_until = 1;
            }
            "future" => {
                g.valid_from = crate::time::epoch_secs() + 10;
            }
            _ => g.revoked = true,
        }
        s.writer_grant_apply(&g).unwrap();
        with_identity(Some(identity("alice")), || {
            assert!(
                s.with_writer_scope(Update, &targets, |s| transact(s, "urn:g:a"))
                    .is_err(),
                "{mode}"
            );
        });
    }
    assert!(s.writer_grant_apply(&original).is_err());
    let mut other = ready();
    assert_ne!(s.store_id().unwrap(), other.store_id().unwrap());
    assert!(other.writer_grant_apply(&original).is_err());
    // A copied JSON grant cannot confer authority in the other store.
    other.conn.execute("DELETE FROM writer_grants", []).unwrap();
    with_identity(Some(identity("alice")), || {
        assert!(
            other
                .with_writer_scope(Update, &targets, |s| transact(s, "urn:g:a"))
                .is_err()
        );
    });
}

#[test]
fn graph_recreation_and_relabel_invalidate_even_with_same_timestamp() {
    let mut s = ready();
    let old = s.writer_graph_instance("urn:g:a").unwrap();
    let id = s.committed_graph_id("urn:g:a").unwrap().unwrap();
    s.graph_unregister(id).unwrap();
    s.graph_create("urn:g:a").unwrap();
    assert_ne!(s.writer_graph_instance("urn:g:a").unwrap(), old);
    let targets = BTreeSet::from(["urn:g:a".into()]);
    with_identity(Some(identity("alice")), || {
        assert!(
            s.with_writer_scope(Update, &targets, |s| transact(s, "urn:g:a"))
                .is_err()
        );
    });
    let mut g = grant(&s, "alice", "urn:g:a");
    g.revision = 2;
    s.writer_grant_apply(&g).unwrap();
    let before = s.writer_graph_instance("urn:g:a").unwrap();
    s.conn
        .execute("UPDATE graphs SET created_at=created_at WHERE g=?1", [id])
        .unwrap();
    assert_ne!(s.writer_graph_instance("urn:g:a").unwrap(), before);
    with_identity(Some(identity("alice")), || {
        assert!(
            s.with_writer_scope(Update, &targets, |s| transact(s, "urn:g:a"))
                .is_err()
        );
    });
}

#[test]
fn unwind_rolls_back_and_does_not_leave_worker_authority() {
    let mut s = ready();
    let before = s.latest_tx_id().unwrap();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_identity(Some(identity("alice")), || {
            let _: Result<()> =
                s.with_writer_scope(Update, &BTreeSet::from(["urn:g:a".into()]), |s| {
                    transact(s, "urn:g:a")?;
                    panic!("fixture");
                });
        });
    }));
    assert!(s.conn.is_autocommit());
    assert_eq!(s.latest_tx_id().unwrap(), before);
    assert!(!crate::writer_scope::is_scoped_request());
    assert!(transact(&mut s, "urn:g:b").is_ok());
}

#[test]
fn completed_revocation_cannot_be_overtaken_by_a_queued_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let path = path.to_str().unwrap();
    let s = Store::open(path).unwrap();
    s.graph_create("urn:g:a").unwrap();
    let g = grant(&s, "alice", "urn:g:a");
    s.writer_grant_apply(&g).unwrap();
    let mut queued = Store::open(path).unwrap();
    let mut revoked = g.clone();
    revoked.revision = 2;
    revoked.revoked = true;
    s.writer_grant_apply(&revoked).unwrap();
    with_identity(Some(identity("alice")), || {
        let result = queued.with_writer_scope(Update, &BTreeSet::from(["urn:g:a".into()]), |s| {
            transact(s, "urn:g:a")
        });
        assert!(result.is_err());
    });
    assert_eq!(s.latest_tx_id().unwrap(), 0);
}

#[test]
fn overlapping_revocation_waits_for_the_data_commit_barrier() {
    use std::sync::mpsc;
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("barrier.db");
    let path = path.to_str().unwrap().to_owned();
    let mut writer = Store::open(&path).unwrap();
    writer.graph_create("urn:g:a").unwrap();
    let mut revoke = grant(&writer, "alice", "urn:g:a");
    writer.writer_grant_apply(&revoke).unwrap();
    revoke.revision = 2;
    revoke.revoked = true;
    let owner = Store::open(&path).unwrap();
    let (enter_tx, enter_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let pending = std::thread::spawn(move || {
        with_identity(Some(identity("alice")), || {
            writer
                .with_writer_scope(Update, &BTreeSet::from(["urn:g:a".into()]), |s| {
                    enter_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    transact(s, "urn:g:a")
                })
                .unwrap()
        })
    });
    enter_rx.recv().unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let revoker = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        owner.writer_grant_apply(&revoke).unwrap();
        done_tx.send(()).unwrap();
    });
    started_rx.recv().unwrap();
    assert!(done_rx.recv_timeout(Duration::from_millis(50)).is_err());
    release_tx.send(()).unwrap();
    let tx = pending.join().unwrap();
    done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    revoker.join().unwrap();
    let mut after = Store::open(&path).unwrap();
    assert_eq!(after.latest_tx_id().unwrap(), tx);
    with_identity(Some(identity("alice")), || {
        assert!(
            after
                .with_writer_scope(Update, &BTreeSet::from(["urn:g:a".into()]), |s| transact(
                    s, "urn:g:a"
                ))
                .is_err()
        );
    });
}

#[test]
fn write_grant_shared_subset_check_refuses_a_mixed_foreign_set() {
    let s = ready();
    let g = grant(&s, "alice", "urn:g:a");
    let now = crate::time::epoch_secs();
    assert!(g.permits("urn:test:alice", &BTreeSet::from(["urn:g:a".into()]), now));
    assert!(!g.permits(
        "urn:test:alice",
        &BTreeSet::from(["urn:g:a".into(), "urn:g:b".into()]),
        now
    ));
}

#[test]
fn simultaneous_reopens_do_not_upgrade_a_deferred_schema_snapshot() {
    use std::sync::{Arc, Barrier};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("parallel.db");
    Store::open(path.to_str().unwrap()).unwrap();
    for _ in 0..8 {
        let start = Arc::new(Barrier::new(2));
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let start = start.clone();
                let path = path.clone();
                std::thread::spawn(move || {
                    start.wait();
                    Store::open(path.to_str().unwrap()).map(|_| ())
                })
            })
            .collect();
        // Join BOTH even on a failure; no stranded barrier participant can
        // hide the original open error behind a deadlocked fixture.
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        for result in results {
            result.unwrap();
        }
    }
}

#[test]
fn scoped_authority_and_its_triggers_do_not_travel_in_a_reconstruction() {
    let store = ready();
    let old = store.writer_graph_instance("urn:g:a").unwrap();
    let count: i64 = store
        .conn
        .query_row("SELECT count(*) FROM writer_grants", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 2, "non-vacuous owner-enrolled policy");
    let dir = tempfile::tempdir().unwrap();
    let opts = crate::pack::PackOptions {
        destination: crate::share::ShareDestination::Internal,
        ..Default::default()
    };
    let out = dir.path().join("text");
    let manifest = crate::pack_full_text::pack_full_text(
        &store,
        out.to_str().unwrap(),
        &opts,
        &crate::time::now_iso(),
    )
    .unwrap();
    let rebuilt = dir.path().join("rebuilt.db");
    let (_, hash) =
        crate::pack_full_text::rebuild(out.to_str().unwrap(), rebuilt.to_str().unwrap()).unwrap();
    assert_eq!(hash, manifest.content_hash);
    let conn = Connection::open(&rebuilt).unwrap();
    for table in [
        "writer_grants",
        "writer_graph_instances",
        "writer_grant_initializations",
    ] {
        let rows: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0, "{table} must not be reconstructed authority");
    }
    let triggers:i64=conn.query_row("SELECT count(*) FROM sqlite_master WHERE type='trigger' AND name LIKE 'writer_graph_%'",[],|r|r.get(0)).unwrap();
    assert_eq!(triggers, 0);
    drop(conn);
    Store::adopt(rebuilt.to_str().unwrap()).unwrap();
    let mut restored = Store::open(rebuilt.to_str().unwrap()).unwrap();
    assert_ne!(restored.writer_graph_instance("urn:g:a").unwrap(), old);
    with_identity(Some(identity("alice")), || {
        assert!(
            restored
                .with_writer_scope(Update, &BTreeSet::from(["urn:g:a".into()]), |s| transact(
                    s, "urn:g:a"
                ))
                .is_err()
        );
    });
}

#[test]
fn explicit_ownership_adoption_invalidates_old_grants_with_same_lineage_id() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("adopt.db");
    let path = path.to_str().unwrap();
    let store = Store::open(path).unwrap();
    store.graph_create("urn:g:a").unwrap();
    let original = grant(&store, "alice", "urn:g:a");
    store.writer_grant_apply(&original).unwrap();
    drop(store);
    Store::adopt(path).unwrap();
    let mut after = Store::open(path).unwrap();
    let current = after.writer_graph_instance("urn:g:a").unwrap();
    assert_eq!(current.store_id, original.instance.store_id);
    assert_ne!(current.generation, original.instance.generation);
    with_identity(Some(identity("alice")), || {
        assert!(
            after
                .with_writer_scope(Update, &BTreeSet::from(["urn:g:a".into()]), |s| transact(
                    s, "urn:g:a"
                ))
                .is_err()
        );
    });
}

#[test]
fn a_grant_expiring_during_work_cannot_commit_the_staged_transaction() {
    use std::time::{Duration, Instant};
    let mut store = ready();
    let mut g = grant(&store, "alice", "urn:g:a");
    g.revision = 2;
    g.valid_until = crate::time::epoch_secs() + 2;
    store.writer_grant_apply(&g).unwrap();
    let before = store.latest_tx_id().unwrap();
    let mut entered = false;
    with_identity(Some(identity("alice")), || {
        let result = store.with_writer_scope(Update, &BTreeSet::from(["urn:g:a".into()]), |s| {
            entered = true;
            let tx = transact(s, "urn:g:a")?;
            let deadline = Instant::now() + Duration::from_secs(4);
            while crate::time::epoch_secs() < g.valid_until {
                assert!(Instant::now() < deadline, "fixture clock did not advance");
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok::<_, Error>(tx)
        });
        assert!(result.is_err());
    });
    assert!(entered, "test must reach the staged write before expiry");
    assert_eq!(store.latest_tx_id().unwrap(), before);
}

// aegis-4qv.9.1: run_scoped admits a scoped POST write only when for_route
// names its operation. The owner knot and its seal are Knot writes; every
// other unmapped write route stays denied, and status is a read.
#[test]
fn owner_knot_routes_are_knot_writes_and_other_writes_stay_unmapped() {
    use crate::writer_scope::WriteOperation;
    for route in ["/knot", "/owner/knot", "/owner/knot/seal"] {
        assert_eq!(WriteOperation::for_route(route), Some(Knot), "{route}");
    }
    for route in [
        "/import",
        "/import/promote",
        "/knot/stage",
        "/owner/knot/status",
        "/owner/query",
    ] {
        assert_eq!(WriteOperation::for_route(route), None, "{route}");
    }
    assert!(!crate::http_auth::is_write_request(
        "/owner/knot/status",
        "POST"
    ));
    assert!(crate::http_auth::is_write_request(
        "/owner/knot/seal",
        "POST"
    ));
}

#[test]
fn multiple_targets_require_each_matching_owner_local_grant() {
    let mut store = ready();
    let targets = BTreeSet::from(["urn:g:a".into(), "urn:g:b".into()]);
    // Bob's B grant cannot complete Alice's target set.
    assert!(
        with_identity(Some(identity("alice")), || {
            store.with_writer_scope(Update, &targets, |_| Ok::<_, Error>(()))
        })
        .is_err()
    );
    let mut second = grant(&store, "alice", "urn:g:b");
    second.id = "alice-b".into();
    store.writer_grant_apply(&second).unwrap();
    with_identity(Some(identity("alice")), || {
        store.with_writer_scope(Update, &targets, |store| {
            transact(store, "urn:g:a")?;
            transact(store, "urn:g:b")?;
            Ok::<_, Error>(())
        })
    })
    .unwrap();
    second.revision += 1;
    second.revoked = true;
    store.writer_grant_apply(&second).unwrap();
    let mut ran = false;
    assert!(
        with_identity(Some(identity("alice")), || {
            store.with_writer_scope(Update, &targets, |_| {
                ran = true;
                Ok::<_, Error>(())
            })
        })
        .is_err()
    );
    assert!(!ran, "one withdrawn grant refuses before any work");
}

#[test]
fn scoped_cas_requires_policy_and_rolls_back_staged_metadata_on_failure() {
    use crate::writer_scope::cas::{CasScope, Request};
    use crate::{Op, Value, store::Datum};

    let mut store = ready();
    let graph = store.committed_graph_id("urn:g:a").unwrap().unwrap();
    let now = crate::time::now_iso();
    let datum = Datum {
        entity: store.intern("urn:record:a").unwrap(),
        attribute: store.intern("urn:rev").unwrap(),
        value: Value::Int(3),
        valid_from: now.clone(),
        valid_to: None,
        op: Op::Assert,
    };
    let tx = store
        .transact_to_graph(&[datum], &now, None, None, graph)
        .unwrap();
    let policy = CasScope {
        subject_prefix: "urn:record:".into(),
        predicates: BTreeSet::from(["urn:detail".into()]),
        revision_predicate: "urn:rev".into(),
        modified_predicate: "urn:modified".into(),
    };
    let request: Request = serde_json::from_value(serde_json::json!({
        "graph":"urn:g:a","subject":"urn:record:a","expected_revision":3,
        "absent_subject":"urn:record:a/1",
        "additions":[{"subject":"urn:record:a/1","predicate":"urn:detail","value":{"integer":123}}]
    }))
    .unwrap();
    let detail = store.intern("urn:detail").unwrap();
    store
        .conn
        .execute_batch(&format!(
            "CREATE TEMP TRIGGER fail_detail BEFORE INSERT ON facts
        WHEN NEW.a = {detail} BEGIN SELECT RAISE(ABORT, 'late rejection'); END;"
        ))
        .unwrap();
    with_identity(Some(identity("alice")), || {
        assert!(matches!(
            store.compare_and_append(&request, None),
            Err(Error::PolicyDenied(_))
        ));
        assert!(
            store
                .with_writer_scope(Cas, &BTreeSet::from(["urn:g:a".into()]), |s| transact(
                    s, "urn:g:a"
                ))
                .is_err()
        );
        let err = store
            .compare_and_append(&request, Some(&policy))
            .unwrap_err();
        assert!(err.to_string().contains("late rejection"), "{err}");
        assert_eq!(store.latest_tx_id().unwrap(), tx);
        let facts = store.current_facts_in_graph(graph).unwrap();
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].value, Value::Int(3));
        store
            .conn
            .execute_batch("DROP TRIGGER fail_detail")
            .unwrap();
        assert_eq!(
            store
                .compare_and_append(&request, Some(&policy))
                .unwrap()
                .revision,
            4
        );
    });
}

#[test]
fn unreadable_writer_replacement_leaves_three_other_grants_usable() {
    let s = ready();
    for name in ["carol", "dave"] {
        s.writer_grant_apply(&grant(&s, name, "urn:g:a")).unwrap();
    }
    let permits = |name, graph: &str| {
        with_identity(Some(identity(name)), || {
            s.writer_capability(Update, &BTreeSet::from([graph.into()]))
                .is_ok()
        })
    };
    assert!(permits("alice", "urn:g:a"));
    assert!(!permits("alice", "urn:g:b"));
    let mut replacement = grant(&s, "alice", "urn:g:a");
    replacement.revision = 2;
    replacement.revoked = true;
    let mut json = serde_json::to_value(&replacement).unwrap();
    json["future"] = true.into();
    assert!(serde_json::from_value::<WriteGrant>(json.clone()).is_err());
    s.conn
        .execute(
            "UPDATE writer_grants SET revision=2,payload=?1 WHERE id='alice'",
            [json.to_string()],
        )
        .unwrap();
    assert!(!permits("alice", "urn:g:a"));
    assert!(permits("bob", "urn:g:b"));
    assert!(permits("carol", "urn:g:a"));
    assert!(permits("dave", "urn:g:a"));

    // Only the replacement row survives in a writer registry.
    replacement.revision = 3;
    replacement.revoked = false;
    s.writer_grant_apply(&replacement).unwrap();
    assert!(permits("alice", "urn:g:a"));
    s.conn
        .execute("UPDATE writer_grants SET id='' WHERE id='alice'", [])
        .unwrap();
    assert!(!permits("bob", "urn:g:b"));
    assert!(!permits("carol", "urn:g:a"));
    assert!(!permits("dave", "urn:g:a"));
}

#[test]
fn blocked_full_grant_cannot_lift_append_restrictions() {
    let s = ready();
    let graph = "urn:g:a";
    let g = s.committed_graph_id(graph).unwrap().unwrap();
    let mut narrow = grant(&s, "alice", graph);
    narrow.id = "narrow".into();
    narrow.operations = BTreeSet::from([CommentAppend]);
    narrow.append_scope = Some(crate::writer_scope::AppendScope {
        subject_prefix: "urn:item:".into(),
        predicates: BTreeSet::from(["urn:comment".into()]),
    });
    s.writer_grant_apply(&narrow).unwrap();
    with_identity(Some(identity("alice")), || {
        let targets = BTreeSet::from([graph.into()]);
        let restricted = || {
            s.writer_capability(CommentAppend, &targets)
                .unwrap()
                .append_scopes
                .contains_key(&g)
        };
        assert!(!restricted());
        s.conn
            .execute("UPDATE writer_grants SET payload='{' WHERE id='alice'", [])
            .unwrap();
        assert!(restricted());
        assert!(s.writer_capability(Update, &targets).is_err());
    });
}

#[test]
fn broken_writer_binding_refuses_even_an_unrelated_writer() {
    let s = ready();
    let alice = grant(&s, "alice", "urn:g:a");
    let mut mismatch = alice.clone();
    mismatch.id = "bob".into();
    let mut stale = alice.clone();
    stale.revision += 1;
    with_identity(Some(identity("bob")), || {
        let targets = BTreeSet::from(["urn:g:b".into()]);
        assert!(s.writer_capability(Update, &targets).is_ok());
        for bad in [mismatch, stale] {
            // A second defect must not downgrade the refusal to one blocked ID.
            for credential_id in ["alice".to_owned(), "x".repeat(200)] {
                let mut bad = bad.clone();
                bad.credential_id = credential_id;
                store_payload(&s, "alice", &serde_json::to_string(&bad).unwrap());
                assert!(s.writer_capability(Update, &targets).is_err());
            }
        }
        store_payload(&s, "alice", &serde_json::to_string(&alice).unwrap());
        assert!(s.writer_capability(Update, &targets).is_ok());
    });
}

#[test]
fn invalid_writer_record_blocks_only_its_own_id() {
    let s = ready();
    let alice = grant(&s, "alice", "urn:g:a");
    let permits = |identity, graph: &str| {
        with_identity(Some(identity), || {
            s.writer_capability(Update, &BTreeSet::from([graph.into()]))
                .is_ok()
        })
    };
    let mut credential = alice.clone();
    credential.credential_id = "x".repeat(200);
    let mut version = alice.clone();
    version.version = 0;
    // A mint operation without its scope fails before the common checks.
    let mut mint = alice.clone();
    mint.operations.insert(EntityRefMint);
    for bad in [credential, version, mint] {
        let mut holder = identity("alice");
        holder.credential_id = Some(bad.credential_id.clone());
        store_payload(&s, "alice", &serde_json::to_string(&bad).unwrap());
        assert!(!permits(identity("alice"), "urn:g:a"));
        assert!(!permits(holder, "urn:g:a"));
        assert!(permits(identity("bob"), "urn:g:b"));
    }
    store_payload(&s, "alice", &serde_json::to_string(&alice).unwrap());
    assert!(permits(identity("alice"), "urn:g:a"));
}

#[test]
fn each_blocked_writer_id_is_logged_once_without_contents() {
    use crate::metrics::refusals::BLOCKED_LOG;
    let s = ready();
    let targets = BTreeSet::from(["urn:g:b".into()]);
    let mut expected = Vec::new();
    for (id, readable) in [("logged-first", true), ("logged-second", false)] {
        let mut bad = grant(&s, "alice", "urn:g:a");
        bad.id = id.into();
        s.writer_grant_apply(&bad).unwrap();
        bad.credential_id = "secret".repeat(40);
        let mut json = serde_json::to_value(&bad).unwrap();
        if !readable {
            json["future"] = "secret".into();
        }
        store_payload(&s, id, &json.to_string());
        with_identity(Some(identity("bob")), || {
            for _ in 0..3 {
                s.writer_capability(Update, &targets).unwrap();
            }
        });
        expected.push(format!("blocked stored write grant ID {id:?}"));
        BLOCKED_LOG.with(|log| assert_eq!(*log.borrow(), expected));
    }
}

/// Replace the stored payload of `id` with a raw `SQLite` expression.
fn store_raw(s: &Store, id: &str, sql: &str) -> rusqlite::Result<usize> {
    s.conn.execute(
        &format!("UPDATE writer_grants SET payload={sql} WHERE id=?1"),
        [id],
    )
}

/// One row per kind of unusable content: name and the raw stored expression.
fn unusable_writer_payloads(good: &WriteGrant) -> Vec<(&'static str, String)> {
    let json = serde_json::to_value(good).unwrap();
    let text = json.to_string();
    let string = |text: &str| format!("'{text}'");
    let with = |field: &str, value: serde_json::Value| {
        let mut json = json.clone();
        json[field] = value;
        string(&json.to_string())
    };
    let positional = serde_json::json!([
        good.version,
        good.id,
        good.principal,
        good.credential_id,
        good.instance,
        good.operations,
        good.valid_from,
        good.valid_until,
        good.revision,
        good.revoked,
        good.mint_scope,
        good.append_scope,
        good.cas_scope
    ]);
    vec![
        ("blob", "x'ff00'".into()),
        ("empty blob", "x''".into()),
        ("blob holding a grant", format!("CAST('{text}' AS BLOB)")),
        ("invalid UTF-8 text", "CAST(x'ff00' AS TEXT)".into()),
        // The TEXT column converts numbers, so both arrive as JSON numbers.
        ("integer", "7".into()),
        ("real", "1.5".into()),
        ("empty text", string("")),
        ("JSON list", string("[]")),
        ("JSON positional list", string(&positional.to_string())),
        ("JSON null", string("null")),
        ("JSON string", string("\"text\"")),
        ("cut-off JSON", string(&text[..text.len() / 2])),
        ("deeply nested JSON", string(&"[".repeat(100_000))),
        ("unknown field", with("future", true.into())),
        ("failed validation", with("version", 0.into())),
        ("very long text", string(&"x".repeat(4 << 20))),
        (
            "very long principal",
            with("principal", format!("urn:{}", "x".repeat(4 << 20)).into()),
        ),
    ]
}

#[test]
fn every_unusable_writer_content_blocks_exactly_its_own_id() {
    use crate::metrics::refusals::BLOCKED_LOG;
    let s = ready();
    let allowed = |who, graph: &str| {
        with_identity(Some(identity(who)), || {
            s.writer_capability(Update, &BTreeSet::from([graph.into()]))
                .is_ok()
        })
    };
    let mut good = grant(&s, "carol", "urn:g:a");
    let mut failures = Vec::new();
    for (index, (name, _)) in unusable_writer_payloads(&good).iter().enumerate() {
        good.id = format!("table-{index}");
        good.revision = 1;
        good.revoked = false;
        s.writer_grant_apply(&good).unwrap();
        // Valid control: the row authorizes until its content breaks.
        assert!(allowed("carol", "urn:g:a"), "{name}");
        BLOCKED_LOG.with(|log| log.borrow_mut().clear());

        let sql = &unusable_writer_payloads(&good)[index].1;
        assert_eq!(store_raw(&s, &good.id, sql).unwrap(), 1, "{name}");
        let mut result = Vec::new();
        for _ in 0..2 {
            result.extend([!allowed("carol", "urn:g:a"), allowed("bob", "urn:g:b")]);
        }
        let expected = format!("blocked stored write grant ID {:?}", good.id);
        result.push(BLOCKED_LOG.with(|log| *log.borrow() == [expected]));
        // The owner can still replace the only row of this ID, and withdraw it.
        result.push(s.writer_grant_apply(&good).is_err());
        good.revision = 2;
        result.push(s.writer_grant_apply(&good).is_ok());
        result.push(allowed("carol", "urn:g:a"));
        good.revision = 3;
        good.revoked = true;
        result.push(s.writer_grant_apply(&good).is_ok());
        if result.contains(&false) {
            failures.push((*name, result));
            s.conn
                .execute("DELETE FROM writer_grants WHERE id=?1", [&good.id])
                .unwrap();
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");

    // The column is NOT NULL, so a NULL payload cannot be stored.
    let error = store_raw(&s, "alice", "NULL").unwrap_err();
    assert!(error.to_string().contains("NOT NULL"), "{error}");
}

#[test]
fn unusable_writer_content_never_hides_an_untrusted_key() {
    for change in [
        "id=NULL",
        "id=''",
        "id=x'ff00'",
        "id=CAST(x'ff00' AS TEXT)",
        "id=printf('%0129d',1)",
        "revision=0",
        "revision='x'",
        "revision=1.5",
        "revision=x'ff00'",
    ] {
        let s = ready();
        let targets = BTreeSet::from(["urn:g:b".into()]);
        with_identity(Some(identity("bob")), || {
            assert_eq!(store_raw(&s, "alice", "x'ff00'").unwrap(), 1);
            assert!(s.writer_capability(Update, &targets).is_ok());
            let sql = format!("UPDATE writer_grants SET {change} WHERE id='alice'");
            assert_eq!(s.conn.execute(&sql, []).unwrap(), 1);
            assert!(s.writer_capability(Update, &targets).is_err(), "{change}");
        });
    }
}

#[test]
fn blocked_overlapping_cas_grant_acts_like_a_revoked_one() {
    use crate::writer_scope::cas::{CasScope, Request};
    use crate::{Op, Value, store::Datum};
    // Two scopes cover the request but name different metadata predicates.
    // Each withdrawal removes one of them: by revocation or by blocking.
    let run = |withdraw: &dyn Fn(&Store, &[WriteGrant; 2])| {
        let mut s = ready();
        let graph = s.committed_graph_id("urn:g:a").unwrap().unwrap();
        let now = crate::time::now_iso();
        let datum = Datum {
            entity: s.intern("urn:record:a").unwrap(),
            attribute: s.intern("urn:rev").unwrap(),
            value: Value::Int(3),
            valid_from: now.clone(),
            valid_to: None,
            op: Op::Assert,
        };
        s.transact_to_graph(&[datum], &now, None, None, graph)
            .unwrap();
        let grants = ["urn:modified", "urn:changed"].map(|modified| {
            let mut cas = grant(&s, "alice", "urn:g:a");
            cas.id = format!("cas-{modified}");
            cas.operations = BTreeSet::from([Cas]);
            cas.cas_scope = Some(CasScope {
                subject_prefix: "urn:record:".into(),
                predicates: BTreeSet::from(["urn:detail".into()]),
                revision_predicate: "urn:rev".into(),
                modified_predicate: modified.into(),
            });
            s.writer_grant_apply(&cas).unwrap();
            cas
        });
        withdraw(&s, &grants);
        let request: Request = serde_json::from_value(serde_json::json!({
            "graph":"urn:g:a","subject":"urn:record:a","expected_revision":3,
            "absent_subject":"urn:record:a/1",
            "additions":[{"subject":"urn:record:a/1","predicate":"urn:detail",
                          "value":{"integer":123}}]
        }))
        .unwrap();
        let written = with_identity(Some(identity("alice")), || {
            s.compare_and_append(&request, None).is_ok()
        });
        let modified = s.intern("urn:modified").unwrap();
        let facts = s.current_facts_in_graph(graph).unwrap();
        (written, facts.iter().any(|f| f.attribute == modified))
    };
    let revoke = |s: &Store, grant: &WriteGrant| {
        let mut grant = grant.clone();
        grant.revision = 2;
        grant.revoked = true;
        s.writer_grant_apply(&grant).unwrap();
    };
    let block = |s: &Store, grant: &WriteGrant| {
        assert_eq!(store_raw(s, &grant.id, "x'ff00'").unwrap(), 1);
    };
    // Conflicting scopes refuse; the remaining one allows only its own write.
    assert_eq!(run(&|_, _| ()), (false, false));
    assert_eq!(run(&|s, [_, other]| revoke(s, other)), (true, true));
    assert_eq!(run(&|s, [_, other]| block(s, other)), (true, true));
    assert_eq!(run(&|s, [first, _]| block(s, first)), (true, false));
    // Without a remaining grant there is no right at all.
    assert_eq!(
        run(&|s, grants| grants.iter().for_each(|g| block(s, g))),
        (false, false)
    );
}
