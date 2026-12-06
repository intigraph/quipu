use super::*;
use crate::store::{Datum, SliceFact};

const AT: &str = "2026-01-01T00:00:00Z";
const REVERSE: &str = "2026-02-01T00:00:00Z";
const GRAPHS: [&str; 3] = ["urn:project", "urn:ephemeral", "urn:provenance"];

fn fact(subject: &str, value: Value, source: Option<&str>) -> GraphFact {
    GraphFact {
        source: source.map(str::to_string),
        fact: SliceFact {
            subject: subject.into(),
            predicate: "urn:value".into(),
            object: Err(value),
            valid_from: AT.into(),
        },
    }
}

fn write(store: &mut Store, graph: &str, facts: &[GraphFact], op: Op) {
    let g = store.committed_graph_id(graph).unwrap().unwrap();
    for f in facts {
        let datum = Datum {
            entity: store.intern(&f.fact.subject).unwrap(),
            attribute: store.intern(&f.fact.predicate).unwrap(),
            value: f.fact.object.clone().unwrap_err(),
            valid_from: f.fact.valid_from.clone(),
            valid_to: None,
            op,
        };
        store
            .transact_to_graph_scoped(
                &[datum],
                REVERSE,
                None,
                f.source.as_deref(),
                g,
                f.source.as_deref(),
            )
            .unwrap();
    }
}

struct Lab {
    dir: tempfile::TempDir,
    owner: Vec<Vec<GraphFact>>,
    cuts: Vec<String>,
    epoch: String,
    cursor: i64,
    untouched: Vec<GraphFact>,
    root: Vec<GraphFact>,
}

impl Lab {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut legacy = Store::open(dir.path().join("legacy.db").to_str().unwrap()).unwrap();
        let mut owner = Store::open(dir.path().join("owner.db").to_str().unwrap()).unwrap();
        let initial = vec![
            fact("urn:keep", Value::Str("keep".into()), Some("producer")),
            fact("urn:delete", Value::Str("delete".into()), Some("producer")),
            fact("urn:modify", Value::Str("old".into()), Some("producer")),
        ];
        let mut cuts = Vec::new();
        let mut owner_facts = Vec::new();
        for graph in GRAPHS {
            legacy.graph_create(graph).unwrap();
            owner.graph_create(graph).unwrap();
            write(&mut legacy, graph, &initial, Op::Assert);
            write(&mut owner, graph, &initial, Op::Assert);
            cuts.push(graph_multiset_sha256(
                graph,
                &legacy.export_routed_graph(graph).unwrap(),
            ));
            legacy.fence_routed_graph(graph, 7, 4).unwrap();
            write(&mut owner, graph, &initial[1..], Op::Retract);
            write(
                &mut owner,
                graph,
                &[
                    fact(
                        "urn:modify",
                        Value::Lang {
                            lexical: "new".into(),
                            lang: "fr".into(),
                        },
                        Some("producer"),
                    ),
                    fact("urn:add", Value::Str("added".into()), None),
                ],
                Op::Assert,
            );
            owner_facts.push(owner.export_routed_graph(graph).unwrap());
        }
        legacy.graph_create("urn:other").unwrap();
        write(&mut legacy, "urn:other", &initial, Op::Assert);
        let untouched = legacy.export_routed_graph("urn:other").unwrap();
        let root = legacy.graph_facts(0).unwrap();
        let epoch = legacy.log_epoch().unwrap();
        let cursor = legacy.latest_tx_id().unwrap();
        Self {
            dir,
            owner: owner_facts,
            cuts,
            epoch,
            cursor,
            untouched,
            root,
        }
    }
    fn open(&self) -> Store {
        Store::open(self.dir.path().join("legacy.db").to_str().unwrap()).unwrap()
    }
    fn step(&self, store: &mut Store, i: usize) -> ReverseState {
        store
            .reverse_step_retained(
                &ReversePlan {
                    graph: GRAPHS[i],
                    catalog_revision: 7,
                    generation: 4,
                },
                &self.owner[i],
                REVERSE,
                Some(&self.cuts[i]),
            )
            .unwrap()
    }
    fn verify(&self, store: &Store) {
        assert_eq!(store.log_epoch().unwrap(), self.epoch);
        assert_eq!(
            store.export_routed_graph("urn:other").unwrap(),
            self.untouched
        );
        assert_eq!(store.graph_facts(0).unwrap(), self.root);
        for (i, graph) in GRAPHS.iter().enumerate() {
            assert_eq!(
                graph_multiset_sha256(graph, &store.export_routed_graph(graph).unwrap()),
                graph_multiset_sha256(graph, &self.owner[i])
            );
            let id = store.lookup(graph).unwrap().unwrap();
            assert!(matches!(
                store.check_member_migration_boundary(
                    self.cursor,
                    store.latest_tx_id().unwrap(),
                    Some(&[id])
                ),
                Err(Error::MemberMigrationBoundary { .. })
            ));
        }
        let other = store.lookup("urn:other").unwrap().unwrap();
        assert!(
            store
                .check_member_migration_boundary(
                    self.cursor,
                    store.latest_tx_id().unwrap(),
                    Some(&[0, other])
                )
                .is_ok()
        );
        for b in store.member_migration_boundaries().unwrap() {
            let id = store.lookup(&b.graph).unwrap().unwrap();
            assert!(
                store
                    .check_member_migration_boundary(
                        b.restart_tx,
                        store.latest_tx_id().unwrap(),
                        Some(&[id])
                    )
                    .is_ok()
            );
        }
        let historical: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM facts WHERE op=1 AND valid_to IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(historical >= 6, "deleted and modified facts retain history");
    }
}

#[test]
fn retained_three_member_round_trip_and_each_step_resume() {
    for crash_after in 0..=9 {
        let lab = Lab::new();
        {
            let mut store = lab.open();
            for n in 0..crash_after {
                lab.step(&mut store, n / 3);
            }
        }
        let mut store = lab.open();
        for i in 0..3 {
            while lab.step(&mut store, i) != ReverseState::Lifted {}
        }
        lab.verify(&store);
        let tx = store.latest_tx_id().unwrap();
        for i in 0..3 {
            assert_eq!(lab.step(&mut store, i), ReverseState::Lifted);
        }
        assert_eq!(
            store.latest_tx_id().unwrap(),
            tx,
            "resume never double applies"
        );
    }
}

#[test]
fn retained_fence_breach_is_typed_and_does_not_write() {
    let lab = Lab::new();
    let mut store = lab.open();
    let tx = store.latest_tx_id().unwrap();
    let error = store
        .reverse_step_retained(
            &ReversePlan {
                graph: GRAPHS[0],
                catalog_revision: 7,
                generation: 4,
            },
            &lab.owner[0],
            REVERSE,
            Some("wrong-cut"),
        )
        .unwrap_err();
    assert!(matches!(error, Error::GraphSetFenceBreach { graph, .. } if graph == GRAPHS[0]));
    assert_eq!(store.latest_tx_id().unwrap(), tx);
    assert_eq!(store.routed_graph_fence_rows().unwrap().len(), 3);
}

#[test]
fn retained_interrupted_transaction_rolls_back_and_resumes() {
    let lab = Lab::new();
    let mut store = lab.open();
    assert_eq!(lab.step(&mut store, 0), ReverseState::Reconciling);
    let g = store.lookup(GRAPHS[0]).unwrap().unwrap();
    store.conn.execute_batch(&format!("CREATE TRIGGER fail_reconcile BEFORE INSERT ON facts WHEN NEW.g={g} AND NEW.op=1 BEGIN SELECT RAISE(ABORT,'injected import failure'); END;")).unwrap();
    let tx = store.latest_tx_id().unwrap();
    let plan = ReversePlan {
        graph: GRAPHS[0],
        catalog_revision: 7,
        generation: 4,
    };
    assert!(
        store
            .reverse_step_retained(&plan, &lab.owner[0], REVERSE, Some(&lab.cuts[0]))
            .is_err()
    );
    assert_eq!(store.latest_tx_id().unwrap(), tx);
    assert_eq!(
        graph_multiset_sha256(GRAPHS[0], &store.export_routed_graph(GRAPHS[0]).unwrap()),
        lab.cuts[0]
    );
    store
        .conn
        .execute_batch("DROP TRIGGER fail_reconcile")
        .unwrap();
    for i in 0..3 {
        while lab.step(&mut store, i) != ReverseState::Lifted {}
    }
    lab.verify(&store);
}
