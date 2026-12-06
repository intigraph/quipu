use super::*;
use crate::ownership_handoff_model::{
    Authority, AuthorityUnit, Journal as AuthorityJournal, Placement,
};
use crate::{Datum, Op, Value};
use serde_json::json;

const GRAPHS: [&str; 3] = ["urn:set:a", "urn:set:b", "urn:set:c"];
const AT: &str = "2026-11-01T00:00:00Z";

fn write(s: &mut Store, graph: &str, value: Value) -> Result<i64> {
    if s.ownership_fence
        .as_ref()
        .and_then(|f| f.admitted())
        .is_some()
    {
        s.ownership_transaction(|s| write_inner(s, graph, value))
    } else {
        write_inner(s, graph, value)
    }
}

fn write_inner(s: &mut Store, graph: &str, value: Value) -> Result<i64> {
    let g = s.committed_graph_id(graph)?.unwrap();
    let d = Datum {
        entity: s.intern("urn:item")?,
        attribute: s.intern("urn:value")?,
        value,
        valid_from: AT.into(),
        valid_to: None,
        op: Op::Assert,
    };
    s.transact_to_graph(&[d], AT, None, None, g)
}

struct Lab {
    dir: tempfile::TempDir,
    legacy: Store,
    owner: Store,
    bytes: Vec<u8>,
}

fn enrolled(path: &Path) -> Store {
    let store = Store::open_read_only(path.to_str().unwrap()).unwrap();
    let authority = Authority {
        store_id: store.store_id().unwrap(),
        unit: AuthorityUnit::FullStore,
        generation: 0,
        epoch: store.log_epoch().unwrap(),
        owner: Placement {
            principal: "fixture-owner".into(),
            native: [1; 32],
        },
        policy: "test-v1".into(),
        predecessor: None,
    };
    drop(store);
    let journal = path.with_extension("authority");
    super::super::ownership_journal::create(
        &journal,
        &AuthorityJournal::Active {
            authority: authority.clone(),
        },
    )
    .unwrap();
    super::super::ownership_admission_fixture::open(path, &journal, &authority)
}

fn lab() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("legacy.db");
    let dest = dir.path().join("owner.db");
    {
        let mut s = Store::open(source.to_str().unwrap()).unwrap();
        for graph in GRAPHS {
            s.graph_create(graph).unwrap();
            write(
                &mut s,
                graph,
                Value::Typed {
                    lexical: "001".into(),
                    datatype: "http://www.w3.org/2001/XMLSchema#integer".into(),
                },
            )
            .unwrap();
        }
        s.graph_create("urn:unrelated").unwrap();
        write(&mut s, "urn:unrelated", Value::Str("untouched".into())).unwrap();
        drop(Store::open(dest.to_str().unwrap()).unwrap());
    }
    Store::adopt(source.to_str().unwrap()).unwrap();
    Store::adopt(dest.to_str().unwrap()).unwrap();
    let s = Store::open(source.to_str().unwrap()).unwrap();
    let mut o = Store::open(dest.to_str().unwrap()).unwrap();
    let pin = |s: &Store, graph, file| {
        json!({"graph":graph,"file_id":file,
        "store_id":s.store_id().unwrap(),"log_epoch":s.log_epoch().unwrap(),"generation":7,"policy":"test-v1"})
    };
    let bytes = serde_json::to_vec(&json!({"version":1,"revision":3,
        "legacy_store_id":s.store_id().unwrap(),"max_graphs":8,
        "budget":{"max_owners":1,"queued_per_owner":1,"readers_per_owner":1,"max_queued":1,"max_connections":4},
        "sets":[{"owner":pin(&o,GRAPHS[0],"owner"),"graphs":GRAPHS}],
        "legacy":{"participant":pin(&s,crate::schema::ROOT_GRAPH_IRI,"legacy"),"graphs":[crate::schema::ROOT_GRAPH_IRI]}})).unwrap();
    let plan = o.plan_graph_set_prepare(&s, &bytes, GRAPHS[0]).unwrap();
    o.begin_graph_set_prepare(&plan).unwrap();
    o.recover_graph_set_prepare(&bytes, false).unwrap();
    drop(s);
    drop(o);
    let legacy = enrolled(&source);
    let owner = enrolled(&dest);
    Lab {
        dir,
        legacy,
        owner,
        bytes,
    }
}

fn members() -> Vec<String> {
    GRAPHS.into_iter().map(str::to_owned).collect()
}
fn reopen(path: &Path) -> Store {
    use super::super::ownership_admission::{EnrolledStartup, WitnessSource};
    use crate::ownership_handoff_model::witness::{InMemoryWitness, Reply};
    struct Source(InMemoryWitness);
    impl WitnessSource for Source {
        fn head_evidence(
            &self,
            _: &str,
            id: &str,
            anchor: u64,
            _: &[u8; 32],
        ) -> Reply<(
            crate::ownership_handoff_model::WitnessHead,
            Vec<(String, String)>,
        )> {
            self.0.head_evidence(id, anchor)
        }
    }
    let journal = path.with_extension("authority");
    let super::super::ownership_journal::JournalState::Known(record) =
        super::super::ownership_journal::read(&journal)
    else {
        panic!("authority evidence")
    };
    let AuthorityJournal::Active { authority } = *record else {
        panic!("active")
    };
    let Reply::Ok(witness) = InMemoryWitness::new(authority) else {
        panic!("fixture witness")
    };
    Store::open_enrolled(
        path.to_str().unwrap(),
        &EnrolledStartup {
            inventory: &journal.with_extension("inventory"),
            witness: &Source(witness),
        },
    )
    .unwrap()
}

fn admit(l: &Lab) -> Result<Vec<journal::Record>> {
    run(
        &l.legacy,
        &l.owner,
        &l.bytes,
        GRAPHS[0],
        &members(),
        &l.dir.path().join("set.journal"),
        true,
        || Ok(()),
    )
}

#[test]
fn complete_set_admitted_fenced_and_replayed_without_duplicate_records() {
    let mut l = lab();
    let epoch = l.legacy.log_epoch().unwrap();
    let tx = l.legacy.latest_tx_id().unwrap();
    let unrelated = current_state_digest(&l.legacy, "urn:unrelated").unwrap();
    let result = admit(&l).unwrap();
    assert_eq!(result.len(), 6);
    assert_eq!(admit(&l).unwrap(), result);
    assert_eq!(l.legacy.routed_graph_fence_rows().unwrap().len(), 3);
    for record in result.iter().filter(|r| r.step == journal::Step::Fenced) {
        assert_eq!(
            record.legacy_current_digest.as_ref().unwrap(),
            &current_state_digest(&l.legacy, &record.member_graph_iri).unwrap()
        );
        assert!(
            write(
                &mut l.legacy,
                &record.member_graph_iri,
                Value::Str("blocked".into())
            )
            .is_err()
        );
    }
    assert_eq!(l.legacy.log_epoch().unwrap(), epoch);
    assert_eq!(l.legacy.latest_tx_id().unwrap(), tx);
    assert_eq!(
        current_state_digest(&l.legacy, "urn:unrelated").unwrap(),
        unrelated
    );
    write(&mut l.legacy, "urn:unrelated", Value::Str("allowed".into())).unwrap();
}

#[test]
fn incomplete_extra_duplicate_and_foreign_declarations_have_zero_state_change() {
    let l = lab();
    let before = l.legacy.conn.total_changes();
    for bad in [
        vec![GRAPHS[0].into()],
        vec![GRAPHS[0].into(), GRAPHS[1].into(), "urn:forged".into()],
        [members(), vec!["urn:extra".into()]].concat(),
        [members(), vec![GRAPHS[0].into()]].concat(),
    ] {
        let err = run(
            &l.legacy,
            &l.owner,
            &l.bytes,
            GRAPHS[0],
            &bad,
            &l.dir.path().join("set.journal"),
            true,
            || Ok(()),
        )
        .unwrap_err();
        assert!(matches!(
            err,
            Error::GraphSetAdmission {
                reason: Refusal::Membership,
                ..
            }
        ));
        assert_eq!(l.legacy.conn.total_changes(), before);
        assert!(l.legacy.routed_graph_fence_rows().unwrap().is_empty());
        assert!(!l.dir.path().join("set.journal").exists());
    }
}

#[test]
fn digest_survives_reopen_and_tracks_exact_literal_and_valid_time() {
    let mut l = lab();
    let digest = current_state_digest(&l.legacy, GRAPHS[0]).unwrap();
    let path = l.dir.path().join("legacy.db");
    let reopened = Store::open_read_only(path.to_str().unwrap()).unwrap();
    assert_eq!(current_state_digest(&reopened, GRAPHS[0]).unwrap(), digest);
    drop(reopened);
    write(
        &mut l.legacy,
        GRAPHS[0],
        Value::Typed {
            lexical: "1".into(),
            datatype: "http://www.w3.org/2001/XMLSchema#integer".into(),
        },
    )
    .unwrap();
    let changed = current_state_digest(&l.legacy, GRAPHS[0]).unwrap();
    assert_ne!(changed, digest);
    l.legacy.ownership_transaction(|s| {
        s.conn.execute("UPDATE facts SET valid_from='2026-10-01T00:00:00Z' WHERE g=(SELECT id FROM terms WHERE iri=?1)",[GRAPHS[0]])?;
        Ok(())
    }).unwrap();
    assert_ne!(current_state_digest(&l.legacy, GRAPHS[0]).unwrap(), changed);
    // Same facts in a different physical dictionary have the same digest.
    assert_eq!(
        current_state_digest(&l.owner, GRAPHS[1]).unwrap(),
        current_state_digest(&l.legacy, GRAPHS[1]).unwrap()
    );
}

#[test]
fn every_record_and_fence_crash_resumes_idempotently() {
    for stop in 1..=9 {
        let mut l = lab();
        let mut edge = 0;
        assert!(
            run(
                &l.legacy,
                &l.owner,
                &l.bytes,
                GRAPHS[0],
                &members(),
                &l.dir.path().join("set.journal"),
                true,
                || {
                    edge += 1;
                    if edge == stop {
                        Err(refused(Refusal::Journal, "injected crash"))
                    } else {
                        Ok(())
                    }
                }
            )
            .is_err()
        );
        drop(l.legacy);
        drop(l.owner);
        l.legacy = reopen(&l.dir.path().join("legacy.db"));
        l.owner = reopen(&l.dir.path().join("owner.db"));
        let result = admit(&l).unwrap();
        assert_eq!(result.len(), 6, "edge {stop}");
        assert_eq!(admit(&l).unwrap(), result);
        l.legacy.verify_routed_fence().unwrap();
    }
}

#[test]
fn dry_run_has_no_journal_or_fence_and_unadmitted_file_refuses() {
    let l = lab();
    assert!(
        run(
            &l.legacy,
            &l.owner,
            &l.bytes,
            GRAPHS[0],
            &members(),
            &l.dir.path().join("set.journal"),
            false,
            || Ok(())
        )
        .unwrap()
        .is_empty()
    );
    assert!(!l.dir.path().join("set.journal").exists());
    let raw = Store::open_in_memory().unwrap();
    assert!(matches!(
        run(
            &raw,
            &l.owner,
            &l.bytes,
            GRAPHS[0],
            &members(),
            &l.dir.path().join("set.journal"),
            true,
            || Ok(())
        ),
        Err(Error::GraphSetAdmission {
            reason: Refusal::Authentication,
            ..
        })
    ));
}

#[test]
fn missing_fence_or_changed_digest_refuses_recovery() {
    let mut l = lab();
    admit(&l).unwrap();
    l.legacy
        .ownership_transaction(|s| {
            s.conn
                .execute("DELETE FROM routed_graph_fence WHERE iri=?1", [GRAPHS[0]])?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        admit(&l),
        Err(Error::GraphSetAdmission {
            reason: Refusal::FenceBreach,
            ..
        })
    ));
}

#[test]
fn changed_sealed_digest_and_incomplete_journal_refuse_without_appending() {
    let l = lab();
    let records = admit(&l).unwrap();
    let path = l.dir.path().join("set.journal");
    let mut forged = records.clone();
    forged.last_mut().unwrap().legacy_current_digest = Some("0".repeat(64));
    let bytes: Vec<u8> = forged
        .iter()
        .flat_map(|r| {
            let mut row = serde_json::to_vec(r).unwrap();
            row.push(b'\n');
            row
        })
        .collect();
    std::fs::write(&path, &bytes).unwrap();
    assert!(matches!(
        admit(&l),
        Err(Error::GraphSetAdmission {
            reason: Refusal::FenceBreach,
            ..
        })
    ));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    std::fs::write(&path, b"{\"set_id\":").unwrap();
    assert!(matches!(
        admit(&l),
        Err(Error::GraphSetAdmission {
            reason: Refusal::Journal,
            ..
        })
    ));
    assert_eq!(std::fs::read(&path).unwrap(), b"{\"set_id\":");
}
