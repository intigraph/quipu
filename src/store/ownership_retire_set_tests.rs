//! Real preparation journal, member reconciliation and witness transitions.
use super::*;
use crate::error::{Error, GraphSetRetireReason as Reason};
use crate::graph_catalog::GraphSetCatalog;

const MEMBERS: [&str; 3] = ["urn:set:a", "urn:set:b", "urn:set:c"];
const OTHER: &str = "urn:set:unrelated";

struct SetFixture {
    f: Fixture,
    current: Vec<u8>,
    next: Vec<u8>,
}

impl SetFixture {
    fn new(steps: [usize; 3]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let owner = dir.path().join("owner.db");
        let legacy = dir.path().join("legacy.db");
        let journal = dir.path().join("owner.journal");
        {
            let mut l = Store::open(legacy.to_str().unwrap()).unwrap();
            for graph in MEMBERS
                .into_iter()
                .chain([crate::schema::ROOT_GRAPH_IRI, OTHER])
            {
                l.graph_create(graph).unwrap();
                knot(&mut l, &json!({"turtle":CODE,"graph":graph}));
            }
            drop(Store::open(owner.to_str().unwrap()).unwrap());
        }
        Store::adopt(owner.to_str().unwrap()).unwrap();
        Store::adopt(legacy.to_str().unwrap()).unwrap();
        let mut l = Store::open(legacy.to_str().unwrap()).unwrap();
        let mut o = Store::open(owner.to_str().unwrap()).unwrap();
        let pin = |s: &Store, graph: &str, file: &str| {
            json!({
            "graph":graph,"file_id":file,"store_id":s.store_id().unwrap(),
            "log_epoch":s.log_epoch().unwrap(),"generation":4,"policy":"pilot-policy"})
        };
        let root = crate::schema::ROOT_GRAPH_IRI;
        let mut doc = json!({"version":1,"revision":7,"max_graphs":8,
            "legacy_store_id":l.store_id().unwrap(),
            "budget":{"max_owners":2,"queued_per_owner":1,"readers_per_owner":1,
                "max_queued":2,"max_connections":6},
            "sets":[{"owner":pin(&o,MEMBERS[0],"owner"),"graphs":MEMBERS},
                {"owner":{"graph":"urn:another:a","file_id":"another-owner",
                    "store_id":"another-store","log_epoch":"another-epoch",
                    "generation":2,"policy":"pilot-policy"},
                    "graphs":["urn:another:a","urn:another:b"]}],
            "legacy":{"participant":pin(&l,root,"legacy"),"graphs":[root,OTHER]}});
        let current = serde_json::to_vec(&doc).unwrap();
        let plan = o.plan_graph_set_prepare(&l, &current, MEMBERS[1]).unwrap();
        o.begin_graph_set_prepare(&plan).unwrap();
        o.recover_graph_set_prepare(&current, false).unwrap();
        for graph in MEMBERS {
            knot(
                &mut o,
                &json!({"turtle":"<urn:accepted> <urn:p> 42 .", "graph":graph}),
            );
        }
        drop(o);
        // The existing per-member reverse writes the member-local cursor
        // boundaries, without a file epoch rotation.
        let lock = lock_owner_file(owner.to_str().unwrap()).unwrap();
        for (graph, steps) in MEMBERS.into_iter().zip(steps) {
            // Fixture the earlier forward crossing. Set-wide publication is
            // separate tooling; retain legacy history and member boundaries.
            let g = l.committed_graph_id(graph).unwrap().unwrap();
            l.with_member_migration(graph, 4, "test_cutover", TS, |s| {
                s.conn.execute(
                    "UPDATE facts SET valid_to=?1 WHERE g=?2 AND valid_to IS NULL",
                    rusqlite::params![TS, g],
                )?;
                Ok(())
            })
            .unwrap();
            l.fence_routed_graph(graph, 7, 4).unwrap();
            let facts = lock.export_routed_graph(graph).unwrap();
            let plan = ReversePlan {
                graph,
                catalog_revision: 7,
                generation: 4,
            };
            for _ in 0..steps {
                l.reverse_step(&plan, &facts, AT).unwrap();
            }
        }
        drop((lock, l));
        doc["revision"] = json!(8);
        doc["sets"] = json!([doc["sets"][1].clone()]);
        doc["legacy"]["graphs"] = json!([root, OTHER, MEMBERS[0], MEMBERS[1], MEMBERS[2]]);
        let next = serde_json::to_vec(&doc).unwrap();
        let physical = |bytes: &[u8]| {
            let c = GraphSetCatalog::from_json(bytes).unwrap();
            Catalog::new(
                c.physical().revision(),
                c.physical().legacy_store_id(),
                c.physical().routes().cloned().collect(),
                Budget {
                    max_owners: 2,
                    queued_per_owner: 1,
                    readers_per_owner: 1,
                    max_queued: 2,
                    max_connections: 6,
                },
            )
            .unwrap()
            .with_legacy_participant(c.physical().legacy_participant().unwrap().clone())
            .unwrap()
        };
        let emulator = Emulator::start();
        let backend = emulator.backend();
        enroll_owner(&EnrollRequest {
            db_path: &owner,
            journal_path: &journal,
            unit: AuthorityUnit::FullStore,
            profile: PROFILE,
            principal: "pilot-owner",
            policy: "pilot-policy",
            witness: EnrollWitness {
                profile: PROFILE,
                objects: &backend,
            },
        })
        .unwrap();
        Self {
            f: Fixture {
                current: physical(&current),
                next: physical(&next),
                _dir: dir,
                journal,
                owner,
                legacy,
                emulator,
                backend,
            },
            current,
            next,
        }
    }

    fn req(&self) -> RetireRequest<'_, S3Objects> {
        let mut req = self.f.ok();
        req.graph_set = Some(SetRetirement {
            current: &self.current,
            next: &self.next,
        });
        req
    }

    fn unchanged(&self) -> (Vec<String>, Journal, Vec<u8>) {
        (
            self.f.listing(),
            self.f.journal(),
            std::fs::read(&self.f.legacy).unwrap(),
        )
    }

    fn epochs(&self) -> Vec<String> {
        [&self.f.owner, &self.f.legacy]
            .into_iter()
            .map(|path| {
                rusqlite::Connection::open_with_flags(
                    path,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                )
                .unwrap()
                .query_row("SELECT epoch FROM log_epoch WHERE id=1", [], |r| r.get(0))
                .unwrap()
            })
            .collect()
    }
}

#[test]
fn all_members_reversed_retires_and_preserves_root_unrelated_and_epochs() {
    let f = SetFixture::new([3; 3]);
    let before = std::fs::read(&f.f.legacy).unwrap();
    let epochs = f.epochs();
    let cut = plan_retirement(&f.req()).unwrap();
    assert_eq!(cut.reversed_graphs, MEMBERS);
    let receipt = retire_owner(&f.req()).unwrap();
    f.f.assert_retired(&receipt);
    assert_eq!(std::fs::read(&f.f.legacy).unwrap(), before);
    assert_eq!(retire_owner(&f.req()).unwrap(), receipt);
    assert_eq!(f.epochs(), epochs);
}

#[test]
fn first_non_lifted_member_refuses_without_retiring_owner() {
    for steps in [[3, 0, 0], [3, 1, 3], [3, 2, 3]] {
        let f = SetFixture::new(steps);
        let before = f.unchanged();
        assert!(
            matches!(retire_owner(&f.req()), Err(Error::GraphSetRetirement {
            reason:Reason::UnprovenMember { graph }, ..
        }) if graph == MEMBERS[1])
        );
        assert_eq!(f.unchanged(), before);
    }
}

#[test]
fn representative_only_and_catalog_membership_drift_refuse() {
    let mut f = SetFixture::new([3; 3]);
    let before = f.unchanged();
    assert!(matches!(
        retire_owner(&f.f.ok()),
        Err(Error::GraphSetRetirement {
            reason: Reason::MissingEvidence,
            ..
        })
    ));
    let mut doc: serde_json::Value = serde_json::from_slice(&f.current).unwrap();
    doc["sets"][0]["graphs"] = json!([MEMBERS[0], MEMBERS[2]]);
    f.current = serde_json::to_vec(&doc).unwrap();
    assert!(matches!(
        retire_owner(&f.req()),
        Err(Error::GraphSetRetirement {
            reason: Reason::Catalog,
            ..
        })
    ));
    assert_eq!(f.unchanged(), before);
}

#[test]
fn recovery_replays_preflight_and_rejects_changed_member_proof() {
    let f = SetFixture::new([3; 3]);
    let planned = plan_retirement(&f.req()).unwrap();
    // Crash after durable reserve/Retiring, before witness retire.
    let witness = ObjectWitness::attach(planned.request.source.store_id.clone(), &f.f.backend);
    assert_eq!(witness.reserve(ATTEMPT, &planned.request), Reply::Ok(()));
    let retiring = Journal::Retiring {
        request: planned.request,
    };
    ownership_journal::advance(&f.f.journal, &f.f.journal(), &retiring).unwrap();
    // Equivalent JSON bytes have a different digest and cannot change an
    // already reserved retirement's identity.
    let mut rewritten = f.next.clone();
    rewritten.push(b' ');
    let mut req = f.req();
    req.graph_set.as_mut().unwrap().next = &rewritten;
    assert!(
        retire_owner(&req)
            .unwrap_err()
            .to_string()
            .contains("different retirement request")
    );
    let l = Store::open(f.f.legacy.to_str().unwrap()).unwrap();
    l.conn
        .execute(
            "UPDATE routed_graph_reconcile SET state='proven' WHERE iri=?1",
            [MEMBERS[1]],
        )
        .unwrap();
    drop(l);
    assert!(
        matches!(retire_owner(&f.req()), Err(Error::GraphSetRetirement {
        reason:Reason::UnprovenMember { graph }, ..
    }) if graph == MEMBERS[1])
    );
    assert_eq!(f.f.journal(), retiring);
    let l = Store::open(f.f.legacy.to_str().unwrap()).unwrap();
    l.conn
        .execute(
            "UPDATE routed_graph_reconcile SET state='lifted' WHERE iri=?1",
            [MEMBERS[1]],
        )
        .unwrap();
    drop(l);
    f.f.assert_retired(&retire_owner(&f.req()).unwrap());
}

#[test]
fn unrelated_successor_membership_change_refuses() {
    let mut f = SetFixture::new([3; 3]);
    let before = f.unchanged();
    let mut doc: serde_json::Value = serde_json::from_slice(&f.next).unwrap();
    doc["sets"][0]["graphs"] = json!(["urn:another:a"]);
    f.next = serde_json::to_vec(&doc).unwrap();
    assert!(matches!(
        retire_owner(&f.req()),
        Err(Error::GraphSetRetirement {
            reason: Reason::Catalog,
            ..
        })
    ));
    assert_eq!(f.unchanged(), before);
}
