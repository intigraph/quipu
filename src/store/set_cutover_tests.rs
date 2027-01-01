use super::*;
use crate::{Datum, Op, Value};
use journal::Record;
use serde_json::json;

const GRAPHS: [&str; 3] = ["urn:set:a", "urn:set:b", "urn:set:c"];
const OTHER: &str = "urn:set:other";
const AT: &str = "2026-11-01T00:00:00Z";
const LATER: &str = "2026-11-02T00:00:00Z";

#[path = "set_cutover_auth_tests.rs"]
mod auth;
#[path = "set_cutover_retract_tests.rs"]
mod retract;
#[path = "set_cutover_search_tests.rs"]
mod search;
#[path = "set_cutover_timing_tests.rs"]
mod timing;

struct Lab {
    dir: tempfile::TempDir,
    legacy: Store,
    owner: Store,
    catalog: Vec<u8>,
    set_id: String,
}

fn write(s: &mut Store, graph: &str, value: Value) {
    let g = s.graph_create(graph).unwrap();
    let d = Datum {
        entity: s.intern("urn:s").unwrap(),
        attribute: s.intern("urn:p").unwrap(),
        value,
        valid_from: AT.into(),
        valid_to: None,
        op: Op::Assert,
    };
    s.transact_to_graph(&[d], LATER, None, Some("snapshot:source"), g)
        .unwrap();
}

impl Lab {
    fn new() -> Self {
        Self::with_empty(false, false)
    }

    fn prepared(empty: bool, source: Option<&Store>) -> Self {
        Self::prepared_filled(empty, source, &|l, g| {
            write(
                l,
                g,
                Value::Typed {
                    lexical: "001".into(),
                    datatype: "http://www.w3.org/2001/XMLSchema#integer".into(),
                },
            );
        })
    }

    fn prepared_filled(
        empty: bool,
        source: Option<&Store>,
        fill: &dyn Fn(&mut Store, &str),
    ) -> Self {
        Self::prepared_with(empty, source, &|_| (), fill)
    }

    /// `tune` sees every handle that builds the pair, before it writes.
    fn prepared_with(
        empty: bool,
        source: Option<&Store>,
        tune: &dyn Fn(&Store),
        fill: &dyn Fn(&mut Store, &str),
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let lp = dir.path().join("legacy.db");
        let op = dir.path().join("owner.db");
        {
            let mut l = Store::open(lp.to_str().unwrap()).unwrap();
            tune(&l);
            for g in GRAPHS
                .into_iter()
                .chain([OTHER, crate::schema::ROOT_GRAPH_IRI])
            {
                if empty && g == GRAPHS[2] {
                    continue;
                }
                if let Some(source) = source {
                    // Copy current claims, never an enrolled file's authority.
                    let id = l.graph_create(g).unwrap();
                    for row in source.export_routed_graph(g).unwrap() {
                        let f = row.fact;
                        let datum = Datum {
                            entity: l.intern(&f.subject).unwrap(),
                            attribute: l.intern(&f.predicate).unwrap(),
                            value: match f.object {
                                Ok(iri) => Value::Ref(l.intern(&iri).unwrap()),
                                Err(value) => value,
                            },
                            valid_from: f.valid_from,
                            valid_to: None,
                            op: Op::Assert,
                        };
                        l.transact_to_graph(&[datum], LATER, None, row.source.as_deref(), id)
                            .unwrap();
                    }
                    assert_eq!(
                        current_digest(&l, g).unwrap(),
                        current_digest(source, g).unwrap()
                    );
                    continue;
                }
                fill(&mut l, g);
                tune(&l);
            }
            drop(Store::open(op.to_str().unwrap()).unwrap());
        }
        Store::adopt(lp.to_str().unwrap()).unwrap();
        Store::adopt(op.to_str().unwrap()).unwrap();
        let legacy = Store::open(lp.to_str().unwrap()).unwrap();
        let mut owner = Store::open(op.to_str().unwrap()).unwrap();
        tune(&owner);
        let pin = |s: &Store, g: &str, file: &str| {
            json!({"graph":g,"file_id":file,
            "store_id":s.store_id().unwrap(),"log_epoch":s.log_epoch().unwrap(),"generation":7,"policy":"test-policy"})
        };
        let catalog = serde_json::to_vec(&json!({"version":1,"revision":3,"max_graphs":8,
            "legacy_store_id":legacy.store_id().unwrap(),
            "budget":{"max_owners":1,"queued_per_owner":1,"readers_per_owner":1,"max_queued":1,"max_connections":4},
            "sets":[{"owner":pin(&owner,GRAPHS[0],"owner"),"graphs":GRAPHS}],
            "legacy":{"participant":pin(&legacy,crate::schema::ROOT_GRAPH_IRI,"legacy"),
                "graphs":[crate::schema::ROOT_GRAPH_IRI,OTHER]}})).unwrap();
        let plan = owner
            .plan_graph_set_prepare(&legacy, &catalog, GRAPHS[0])
            .unwrap();
        let set_id = owner.store_id().unwrap();
        owner.begin_graph_set_prepare(&plan).unwrap();
        tune(&owner);
        owner.recover_graph_set_prepare(&catalog, false).unwrap();
        tune(&owner);
        Self {
            dir,
            legacy,
            owner,
            catalog,
            set_id,
        }
    }

    fn with_empty(empty: bool, arrive: bool) -> Self {
        let lab = Self::changed(empty, arrive);
        lab.seal();
        lab
    }

    /// Prepared, then changed on legacy: one retraction and one new claim.
    fn changed(empty: bool, arrive: bool) -> Self {
        let Self {
            dir,
            mut legacy,
            owner,
            catalog,
            set_id,
        } = Self::prepared(empty, None);
        // Catch-up must remove prepared claims deleted since the offline cut.
        let g = legacy.committed_graph_id(GRAPHS[0]).unwrap().unwrap();
        let retract = Datum {
            entity: legacy.intern("urn:s").unwrap(),
            attribute: legacy.intern("urn:p").unwrap(),
            value: Value::Typed {
                lexical: "001".into(),
                datatype: "http://www.w3.org/2001/XMLSchema#integer".into(),
            },
            valid_from: AT.into(),
            valid_to: None,
            op: Op::Retract,
        };
        legacy
            .transact_to_graph(&[retract], LATER, None, Some("snapshot:source"), g)
            .unwrap();
        for graph in GRAPHS {
            if empty && !arrive && graph == GRAPHS[2] {
                continue;
            }
            write(
                &mut legacy,
                graph,
                Value::Lang {
                    lexical: "Hello@en".into(),
                    lang: "en".into(),
                },
            );
        }
        Self {
            dir,
            legacy,
            owner,
            catalog,
            set_id,
        }
    }

    /// Fence every member and journal its admission seal.
    fn seal(&self) {
        let binding = binding(&self.owner);
        let jp = self.dir.path().join("coordinator.json");
        let mut journal = Journal::open(&jp, &binding).unwrap();
        for graph in GRAPHS {
            self.legacy.fence_routed_graph(graph, 3, 7).unwrap();
            let mut r = Record {
                set_id: self.set_id.clone(),
                member_graph_iri: graph.into(),
                step: Step::Admitted,
                legacy_current_digest: None,
                owner_file_epoch: self.owner.log_epoch().unwrap(),
                tx_id: 0,
                ts: LATER.into(),
            };
            journal.append(r.clone()).unwrap();
            r.step = Step::Fenced;
            r.legacy_current_digest = Some(current_digest(&self.legacy, graph).unwrap());
            journal.append(r).unwrap();
        }
    }

    fn run(
        &mut self,
        execute: bool,
        edge: impl FnMut(&str) -> Result<()>,
    ) -> Result<CutoverStatus> {
        self.settle_journal_lock();
        run(
            &mut self.legacy,
            &mut self.owner,
            &Cutover {
                catalog: &self.catalog,
                journal: &self.dir.path().join("coordinator.json"),
                publish_catalog: &self.dir.path().join("published.json"),
                execute,
            },
            edge,
        )
    }

    /// A sibling test that forks while the last journal handle was open keeps
    /// its released lock until `exec`. Wait that out, then unlock explicitly,
    /// which also frees any copy forked meanwhile. Production never waits.
    fn settle_journal_lock(&self) {
        use rustix::fs::{FlockOperation, flock};
        let file = std::fs::File::open(self.dir.path().join("coordinator.json")).unwrap();
        for _ in 0..1000 {
            if flock(&file, FlockOperation::NonBlockingLockExclusive).is_ok() {
                return flock(&file, FlockOperation::Unlock).unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn reopen(self) -> Self {
        let Self {
            dir,
            legacy,
            owner,
            catalog,
            set_id,
        } = self;
        drop((legacy, owner));
        let legacy = Store::open(dir.path().join("legacy.db").to_str().unwrap()).unwrap();
        let owner = Store::open(dir.path().join("owner.db").to_str().unwrap()).unwrap();
        Self {
            dir,
            legacy,
            owner,
            catalog,
            set_id,
        }
    }
}

#[test]
fn three_members_forward_losslessly_and_publish_once_without_changing_legacy() {
    let mut l = Lab::new();
    let legacy_epoch = l.legacy.log_epoch().unwrap();
    let owner_epoch = l.owner.log_epoch().unwrap();
    let old: Vec<_> = GRAPHS
        .iter()
        .map(|g| current_digest(&l.legacy, g).unwrap())
        .collect();
    let dry = l
        .run(false, |_| panic!("dry run took a durable edge"))
        .unwrap();
    assert!(!dry.published);
    assert!(dry.members.iter().all(|m| m.step == "Fenced"));
    let receipt = l.run(true, |_| Ok(())).unwrap();
    assert!(receipt.published);
    assert!(receipt.members.iter().all(|m| m.step == "Published"));
    for (g, digest) in GRAPHS.iter().zip(old) {
        assert_eq!(current_digest(&l.legacy, g).unwrap(), digest);
        assert_eq!(current_digest(&l.owner, g).unwrap(), digest);
    }
    let heads = (
        l.legacy.latest_tx_id().unwrap(),
        l.owner.latest_tx_id().unwrap(),
    );
    assert_eq!(l.run(true, |_| Ok(())).unwrap(), receipt);
    assert_eq!(
        heads,
        (
            l.legacy.latest_tx_id().unwrap(),
            l.owner.latest_tx_id().unwrap()
        )
    );
    assert_eq!(l.legacy.log_epoch().unwrap(), legacy_epoch);
    assert_eq!(l.owner.log_epoch().unwrap(), owner_epoch);
    assert_eq!(
        std::fs::read(l.dir.path().join("published.json")).unwrap(),
        l.catalog
    );
}

#[test]
fn interruption_at_every_durable_edge_resumes_without_duplicate_boundaries() {
    // Each member has owner commit, legacy commit, Forwarded record, then
    // one catalog publication and one Published record per member.
    let rows = |s: &Store| -> i64 {
        s.conn
            .query_row("SELECT count(*) FROM facts", [], |r| r.get(0))
            .unwrap()
    };
    let mut straight = Lab::new();
    straight.run(true, |_| Ok(())).unwrap();
    let expected = [rows(&straight.legacy), rows(&straight.owner)];
    for stop in 1..=13 {
        let mut l = Lab::new();
        let mut n = 0;
        assert!(
            l.run(true, |_| {
                n += 1;
                if n == stop {
                    Err(refused("injected crash"))
                } else {
                    Ok(())
                }
            })
            .is_err()
        );
        if stop <= 9 {
            assert!(!l.dir.path().join("published.json").exists());
        }
        let mut l = l.reopen();
        let status = l.run(true, |_| Ok(())).unwrap();
        assert!(status.published);
        assert!(status.members.iter().all(|m| m.step == "Published"));
        for s in [&l.legacy, &l.owner] {
            assert_eq!(s.member_migration_boundaries().unwrap().len(), 3);
        }
        // No fact lost, doubled or rewritten by the resumed run.
        assert_eq!([rows(&l.legacy), rows(&l.owner)], expected, "edge {stop}");
        for graph in GRAPHS {
            assert_eq!(
                current_digest(&l.owner, graph).unwrap(),
                current_digest(&l.legacy, graph).unwrap()
            );
        }
        assert_eq!(l.run(true, |_| Ok(())).unwrap(), status);
    }
}

#[test]
fn member_cursors_restart_but_root_and_unrelated_cursors_survive() {
    let mut l = Lab::new();
    let before = l.legacy.latest_tx_id().unwrap();
    let owner_before = l.owner.latest_tx_id().unwrap();
    let other = current_digest(&l.legacy, OTHER).unwrap();
    let root = l.legacy.current_facts().unwrap();
    l.run(true, |_| Ok(())).unwrap();
    for (s, since) in [(&l.legacy, before), (&l.owner, owner_before)] {
        let end = s.latest_tx_id().unwrap();
        for g in GRAPHS {
            let id = s.committed_graph_id(g).unwrap().unwrap();
            assert!(matches!(
                s.check_member_migration_boundary(since, end, Some(&[id])),
                Err(Error::MemberMigrationBoundary { .. })
            ));
            let restart = s
                .member_migration_boundaries()
                .unwrap()
                .into_iter()
                .find(|b| b.graph == g)
                .unwrap()
                .restart_tx;
            s.check_member_migration_boundary(restart, end, Some(&[id]))
                .unwrap();
        }
        s.check_member_migration_boundary(since, end, Some(&[0]))
            .unwrap();
    }
    let id = l.legacy.committed_graph_id(OTHER).unwrap().unwrap();
    l.legacy
        .check_member_migration_boundary(before, l.legacy.latest_tx_id().unwrap(), Some(&[id]))
        .unwrap();
    assert_eq!(current_digest(&l.legacy, OTHER).unwrap(), other);
    assert_eq!(l.legacy.current_facts().unwrap(), root);
}

#[test]
fn partial_fences_journal_members_and_changed_catalog_never_publish() {
    for mutation in ["binding", "digest", "torn"] {
        let mut l = Lab::new();
        let jp = l.dir.path().join("coordinator.json");
        let bytes = std::fs::read_to_string(&jp).unwrap();
        let mut lines: Vec<serde_json::Value> = bytes
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        match mutation {
            "binding" => lines[0]["preparation_sha256"] = json!("changed"),
            "digest" => lines[2]["legacy_current_digest"] = json!("0".repeat(64)),
            _ => (),
        }
        let mut bytes = lines
            .iter()
            .map(|line| serde_json::to_string(line).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        if mutation != "torn" {
            bytes.push('\n');
        }
        std::fs::write(&jp, &bytes).unwrap();
        assert!(l.run(true, |_| Ok(())).is_err(), "{mutation}");
        assert_eq!(std::fs::read_to_string(&jp).unwrap(), bytes);
        assert!(l.owner.member_migration_boundaries().unwrap().is_empty());
        assert!(!l.dir.path().join("published.json").exists());
    }
    let mut l = Lab::new();
    l.legacy
        .conn
        .execute("DELETE FROM routed_graph_fence WHERE iri=?1", [GRAPHS[2]])
        .unwrap();
    assert!(l.run(true, |_| Ok(())).is_err());
    assert!(l.owner.member_migration_boundaries().unwrap().is_empty());
    assert!(!l.dir.path().join("published.json").exists());
    let mut l = Lab::new();
    l.catalog.push(b' ');
    assert!(l.run(true, |_| Ok(())).is_err());
    assert!(!l.dir.path().join("published.json").exists());
    let mut l = Lab::new();
    let jp = l.dir.path().join("coordinator.json");
    let bytes = std::fs::read_to_string(&jp).unwrap();
    let lines: Vec<_> = bytes
        .lines()
        .enumerate()
        .filter(|(i, line)| *i == 0 || !line.contains(GRAPHS[2]))
        .map(|(_, line)| line)
        .collect();
    std::fs::write(&jp, format!("{}\n", lines.join("\n"))).unwrap();
    assert!(l.run(true, |_| Ok(())).is_err());
    assert!(!l.dir.path().join("published.json").exists());
}

#[test]
fn member_import_failure_rolls_back_the_crossing_and_cannot_publish() {
    let mut l = Lab::new();
    l.owner.conn.execute_batch("CREATE TRIGGER fail_member BEFORE INSERT ON member_migration_boundaries BEGIN SELECT RAISE(ABORT,'stop'); END").unwrap_err();
    // Fail a normal assertion after the retractions have been staged.
    l.owner.conn.execute_batch("CREATE TRIGGER fail_member BEFORE INSERT ON facts WHEN NEW.op=1 BEGIN SELECT RAISE(ABORT,'stop'); END").unwrap();
    let digest = current_digest(&l.owner, GRAPHS[0]).unwrap();
    assert!(l.run(true, |_| Ok(())).is_err());
    assert_eq!(current_digest(&l.owner, GRAPHS[0]).unwrap(), digest);
    assert!(l.owner.member_migration_boundaries().unwrap().is_empty());
    assert!(!l.dir.path().join("published.json").exists());
    l.owner
        .conn
        .execute_batch("DROP TRIGGER fail_member")
        .unwrap();
    assert!(l.run(true, |_| Ok(())).unwrap().published);
}

/// Rows deleted outright leave no transaction for the tail to find. The whole
/// member comparison must still carry the deletion over instead of publishing
/// the prepared copy or getting stuck.
#[test]
fn a_change_without_a_transaction_is_caught_up_by_the_full_comparison() {
    let mut l = Lab::prepared(false, None);
    let g = l.legacy.committed_graph_id(GRAPHS[1]).unwrap().unwrap();
    let since = l.legacy.latest_tx_id().unwrap();
    l.legacy
        .conn
        .execute("DELETE FROM facts WHERE g=?1", [g])
        .unwrap();
    l.seal();
    assert_eq!(
        catchup::later_claims(&l.legacy, &l.owner, GRAPHS[1], since).unwrap(),
        (Vec::new(), Vec::new())
    );
    assert!(l.run(true, |_| Ok(())).unwrap().published);
    assert!(l.owner.export_routed_graph(GRAPHS[1]).unwrap().is_empty());
}

/// An owner that differs from the prepared copy at a claim legacy never
/// touched refuses or is repaired by the full comparison, never published.
#[test]
fn a_fact_only_the_owner_has_is_never_published() {
    let mut l = Lab::new();
    write(&mut l.owner, GRAPHS[0], Value::Str("owner only".into()));
    let sealed = current_digest(&l.legacy, GRAPHS[0]).unwrap();
    assert!(l.run(true, |_| Ok(())).unwrap().published);
    assert_eq!(current_digest(&l.owner, GRAPHS[0]).unwrap(), sealed);
}

#[test]
fn member_export_and_tail_seek_indexes_instead_of_walking_the_file() {
    let l = Lab::prepared(false, None);
    let plan = |sql: &str, params: &[&dyn rusqlite::ToSql]| -> String {
        l.legacy
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .query_map(params, |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap()
            .join("; ")
    };
    let export = plan(super::super::routed_reverse::GRAPH_FACTS_SQL, &[&1]);
    assert!(export.contains("(g=?)"), "{export}");
    let tail = plan(catchup::TOUCHED_SQL, &[&1, &1]);
    assert!(tail.contains("idx_tx (tx>?)"), "{tail}");
    assert!(tail.contains("idx_retracted_tx"), "{tail}");
    assert!(!export.contains("SCAN f") && !tail.contains("SCAN facts"));
}

fn binding(owner: &Store) -> journal::Binding {
    let preparation = owner.read_prepare().unwrap().unwrap();
    let seal = preparation.status();
    journal::Binding {
        version: 1,
        set_id: owner.store_id().unwrap(),
        catalog_sha256: seal.catalog_sha256.clone(),
        preparation_sha256: io::digest(&serde_json::to_vec(seal).unwrap()),
    }
}

#[test]
fn empty_members_publish_and_late_facts_are_caught_up() {
    for arrive in [false, true] {
        let mut l = Lab::with_empty(true, arrive);
        let prepared = l.owner.read_prepare().unwrap().unwrap();
        assert_eq!(
            prepared.status().members[2].state,
            super::super::set_prepare::MemberState::Empty
        );
        assert_eq!(prepared.status().members[2].count, 0);
        let receipt = l.run(true, |_| Ok(())).unwrap();
        assert!(receipt.published);
        assert_eq!(receipt.members.len(), 3);
        let facts = l.owner.export_routed_graph(GRAPHS[2]).unwrap();
        assert_eq!(facts.len(), usize::from(arrive));
        assert_eq!(
            current_digest(&l.owner, GRAPHS[2]).unwrap(),
            current_digest(&l.legacy, GRAPHS[2]).unwrap()
        );
        let mut l = l.reopen();
        assert!(l.run(true, |_| Ok(())).unwrap().published);
    }
}

#[test]
fn moved_permissions_ignore_frozen_classes() {
    const CLASS: &str = "urn:Allowed";
    const P: &str = "urn:slot";
    let grant: crate::crew_credentials::PredicateGrant = serde_json::from_value(json!({
        "kind":"predicate-cas","predicate":P,"subject_classes":[CLASS],
        "class_graph":GRAPHS[0],"datatype":"http://www.w3.org/2001/XMLSchema#string"
    }))
    .unwrap();
    let change = |s: &mut Store, subject: &str, op| {
        let graph = s.graph_create(GRAPHS[0]).unwrap();
        let d = Datum {
            entity: s.intern(subject).unwrap(),
            attribute: s.intern(crate::namespace::RDF_TYPE).unwrap(),
            value: Value::Ref(s.intern(CLASS).unwrap()),
            valid_from: AT.into(),
            valid_to: None,
            op,
        };
        s.transact_to_graph(&[d], LATER, None, None, graph).unwrap();
    };
    let mut lab = Lab::prepared_filled(false, None, &|s, g| {
        write(s, g, Value::Str("seed".into()));
        if g == GRAPHS[0] {
            change(s, "urn:old", Op::Assert);
        }
    });
    assert_eq!(grant.current(&lab.legacy, "urn:old", P).unwrap(), None);
    assert_eq!(
        grant
            .current(&lab.legacy, "urn:new", P)
            .unwrap_err()
            .to_string(),
        "policy denied: predicate access denied"
    );
    lab.seal();
    assert!(lab.run(true, |_| Ok(())).unwrap().published);
    change(&mut lab.owner, "urn:old", Op::Retract);
    change(&mut lab.owner, "urn:new", Op::Assert);
    assert!(grant.current(&lab.owner, "urn:old", P).is_err());
    assert_eq!(grant.current(&lab.owner, "urn:new", P).unwrap(), None);
    let s = &mut lab.legacy;
    for configured in [false, true] {
        if configured {
            s.set_moved_graphs(GRAPHS.map(String::from).to_vec());
        }
        for subject in ["urn:old", "urn:new"] {
            let read = grant.current(s, subject, P);
            let write = grant.compare_and_set(s, subject, P, None, Some("changed"), "urn:writer");
            assert!(
                matches!(&read,Err(Error::GraphMoved{graph,..}) if graph == GRAPHS[0])
                    && matches!(&write,Err(Error::GraphMoved{graph,..}) if graph == GRAPHS[0]),
                "{read:?} {write:?}"
            );
        }
        let changed: bool = s
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM facts WHERE g=0 AND a=?1)",
                [s.lookup(P).unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!changed);
    }
}
