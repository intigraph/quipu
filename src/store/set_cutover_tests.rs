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
            )
        })
    }

    fn prepared_filled(empty: bool, source: Option<&Store>, fill: &dyn Fn(&mut Store, &str)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let lp = dir.path().join("legacy.db");
        let op = dir.path().join("owner.db");
        {
            let mut l = Store::open(lp.to_str().unwrap()).unwrap();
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
            }
            drop(Store::open(op.to_str().unwrap()).unwrap());
        }
        Store::adopt(lp.to_str().unwrap()).unwrap();
        Store::adopt(op.to_str().unwrap()).unwrap();
        let legacy = Store::open(lp.to_str().unwrap()).unwrap();
        let mut owner = Store::open(op.to_str().unwrap()).unwrap();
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
        owner.recover_graph_set_prepare(&catalog, false).unwrap();
        Self {
            dir,
            legacy,
            owner,
            catalog,
            set_id,
        }
    }

    fn with_empty(empty: bool, arrive: bool) -> Self {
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
                legacy.fence_routed_graph(graph, 3, 7).unwrap();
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
            legacy.fence_routed_graph(graph, 3, 7).unwrap();
        }
        let binding = binding(&owner);
        let jp = dir.path().join("coordinator.json");
        let mut journal = Journal::open(&jp, &binding).unwrap();
        for graph in GRAPHS {
            let mut r = Record {
                set_id: set_id.clone(),
                member_graph_iri: graph.into(),
                step: Step::Admitted,
                legacy_current_digest: None,
                owner_file_epoch: owner.log_epoch().unwrap(),
                tx_id: 0,
                ts: LATER.into(),
            };
            journal.append(r.clone()).unwrap();
            r.step = Step::Fenced;
            r.legacy_current_digest = Some(current_digest(&legacy, graph).unwrap());
            journal.append(r).unwrap();
        }
        drop(journal);
        Self {
            dir,
            legacy,
            owner,
            catalog,
            set_id,
        }
    }

    fn run(
        &mut self,
        execute: bool,
        edge: impl FnMut(&str) -> Result<()>,
    ) -> Result<CutoverStatus> {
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
