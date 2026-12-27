use super::*;
use crate::store::set_lifecycle::compare::compare;
use crate::store::{GraphFact, SliceFact, graph_multiset_sha256};
use crate::{Datum, Error, Op, Value};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

const GRAPHS: [&str; 3] = ["urn:member:a", "urn:member:b", "urn:member:c"];
const OTHER: &str = "urn:member:other";
const AT: &str = "2026-11-01T00:00:00Z";

fn change(s: &mut Store, graph: &str, subject: &str, value: Value, op: Op) {
    let g = s.graph_create(graph).unwrap();
    let datum = Datum {
        entity: s.intern(subject).unwrap(),
        attribute: s.intern("urn:p").unwrap(),
        value,
        valid_from: AT.into(),
        valid_to: None,
        op,
    };
    s.transact_to_graph(&[datum], AT, None, Some("producer"), g)
        .unwrap();
}

struct Lab {
    dir: tempfile::TempDir,
    legacy: Store,
    owner: Option<Store>,
    current: Vec<u8>,
    next: Vec<u8>,
    epoch: String,
}

impl Lab {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let legacy_path = dir.path().join("legacy.db");
        let owner_path = dir.path().join("owner.db");
        let mut legacy = Store::open(legacy_path.to_str().unwrap()).unwrap();
        for graph in GRAPHS
            .into_iter()
            .chain([OTHER, crate::schema::ROOT_GRAPH_IRI])
        {
            change(
                &mut legacy,
                graph,
                "urn:keep",
                Value::Str("unchanged".into()),
                Op::Assert,
            );
            change(&mut legacy, graph, "urn:delete", Value::Int(42), Op::Assert);
            change(
                &mut legacy,
                graph,
                "urn:modify",
                Value::Typed {
                    lexical: "001".into(),
                    datatype: "urn:custom".into(),
                },
                Op::Assert,
            );
        }
        drop(legacy);
        drop(Store::open(owner_path.to_str().unwrap()).unwrap());
        Store::adopt(legacy_path.to_str().unwrap()).unwrap();
        Store::adopt(owner_path.to_str().unwrap()).unwrap();
        let legacy = Store::open(legacy_path.to_str().unwrap()).unwrap();
        let mut owner = Store::open(owner_path.to_str().unwrap()).unwrap();
        let pin = |s: &Store, graph: &str, file: &str| {
            json!({"graph":graph,"file_id":file,
            "store_id":s.store_id().unwrap(),"log_epoch":s.log_epoch().unwrap(),"generation":7,"policy":"test"})
        };
        let root = crate::schema::ROOT_GRAPH_IRI;
        let mut document = json!({"version":1,"revision":3,"max_graphs":8,
            "legacy_store_id":legacy.store_id().unwrap(),
            "budget":{"max_owners":1,"queued_per_owner":1,"readers_per_owner":1,"max_queued":1,"max_connections":4},
            "sets":[{"owner":pin(&owner,GRAPHS[0],"owner"),"graphs":GRAPHS}],
            "legacy":{"participant":pin(&legacy,root,"legacy"),"graphs":[root,OTHER]}});
        let current = serde_json::to_vec(&document).unwrap();
        let plan = owner
            .plan_graph_set_prepare(&legacy, &current, GRAPHS[1])
            .unwrap();
        owner.begin_graph_set_prepare(&plan).unwrap();
        owner.recover_graph_set_prepare(&current, false).unwrap();
        let legacy = legacy;
        let mut records = Vec::new();
        for graph in GRAPHS {
            let seal = legacy.member_current_digest(graph).unwrap();
            legacy.fence_routed_graph(graph, 3, 7).unwrap();
            for step in [
                Step::Admitted,
                Step::Fenced,
                Step::Forwarded,
                Step::Published,
            ] {
                records.push(Record {
                    set_id: owner.store_id().unwrap(),
                    member_graph_iri: graph.into(),
                    step,
                    legacy_current_digest: (step != Step::Admitted).then(|| seal.clone()),
                    owner_file_epoch: owner.log_epoch().unwrap(),
                    tx_id: legacy.latest_tx_id().unwrap(),
                    ts: AT.into(),
                });
            }
            change(&mut owner, graph, "urn:delete", Value::Int(42), Op::Retract);
            change(
                &mut owner,
                graph,
                "urn:modify",
                Value::Typed {
                    lexical: "001".into(),
                    datatype: "urn:custom".into(),
                },
                Op::Retract,
            );
            change(
                &mut owner,
                graph,
                "urn:modify",
                Value::Lang {
                    lexical: "new@en".into(),
                    lang: "en".into(),
                },
                Op::Assert,
            );
            change(
                &mut owner,
                graph,
                "urn:added",
                Value::Str("https://literal.example/".into()),
                Op::Assert,
            );
        }
        let journal = dir.path().join("set.journal");
        let binding = Binding {
            version: 1,
            set_id: owner.store_id().unwrap(),
            catalog_sha256: hex::encode(Sha256::digest(&current)),
            preparation_sha256: hex::encode(Sha256::digest(
                serde_json::to_vec(&owner.read_prepare().unwrap().unwrap().status()).unwrap(),
            )),
        };
        let mut bytes = serde_json::to_vec(&binding).unwrap();
        bytes.push(b'\n');
        for record in records {
            bytes.extend(serde_json::to_vec(&record).unwrap());
            bytes.push(b'\n');
        }
        std::fs::write(&journal, bytes).unwrap();
        std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(dir.path().join("catalog.json"), &current).unwrap();
        std::fs::set_permissions(
            dir.path().join("catalog.json"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        document["revision"] = json!(4);
        document["sets"] = json!([]);
        document["legacy"]["graphs"] = json!([root, OTHER, GRAPHS[0], GRAPHS[1], GRAPHS[2]]);
        let next = serde_json::to_vec(&document).unwrap();
        let epoch = legacy.log_epoch().unwrap();
        Self {
            dir,
            legacy,
            owner: Some(owner),
            current,
            next,
            epoch,
        }
    }

    fn lock(&mut self) -> OwnerLock {
        drop(self.owner.take());
        super::super::lock_owner_file(self.dir.path().join("owner.db").to_str().unwrap()).unwrap()
    }

    fn run(&mut self, lock: &OwnerLock, execute: bool) -> Result<Status> {
        self.legacy.reverse_graph_set(
            lock,
            &Request {
                graph_set: &self.current,
                next_catalog: &self.next,
                graph: GRAPHS[1],
                journal: &self.dir.path().join("set.journal"),
                catalog: &self.dir.path().join("catalog.json"),
                execute,
            },
            AT,
        )
    }

    fn history(&self) -> i64 {
        self.legacy
            .conn
            .query_row("SELECT count(*) FROM facts", [], |r| r.get(0))
            .unwrap()
    }
}

#[test]
fn three_members_retained_round_trip_preserves_history_epochs_and_unrelated_cursors() {
    let mut lab = Lab::new();
    let lock = lab.lock();
    let head = lab.legacy.latest_tx_id().unwrap();
    let history = lab.history();
    let other = lab.legacy.member_current_digest(OTHER).unwrap();
    let root = lab
        .legacy
        .export_routed_graph(crate::schema::ROOT_GRAPH_IRI)
        .unwrap();
    let journal_before = std::fs::read(lab.dir.path().join("set.journal")).unwrap();
    let preview = lab.run(&lock, false).unwrap();
    assert!(!preview.catalog_published);
    assert!(preview.members.iter().all(|m| m.state == "planned"));
    assert_eq!(lab.legacy.latest_tx_id().unwrap(), head);
    assert_eq!(
        std::fs::read(lab.dir.path().join("set.journal")).unwrap(),
        journal_before
    );
    let result = lab.run(&lock, true).unwrap();
    assert!(result.catalog_published);
    assert!(result.members.iter().all(|m| m.state == "lifted"));
    for graph in GRAPHS {
        assert_eq!(
            graph_multiset_sha256(graph, &lab.legacy.export_routed_graph(graph).unwrap()),
            graph_multiset_sha256(graph, &lock.export_routed_graph(graph).unwrap())
        );
    }
    assert!(
        lab.history() > history,
        "history retained, retractions journaled"
    );
    assert_eq!(lab.legacy.log_epoch().unwrap(), lab.epoch);
    assert_eq!(lab.legacy.member_current_digest(OTHER).unwrap(), other);
    assert_eq!(
        lab.legacy
            .export_routed_graph(crate::schema::ROOT_GRAPH_IRI)
            .unwrap(),
        root
    );
    let boundaries = lab.legacy.member_migration_boundaries().unwrap();
    let through = lab.legacy.latest_tx_id().unwrap();
    for graph in [OTHER, crate::schema::ROOT_GRAPH_IRI] {
        super::super::member_boundary::check_boundaries(&boundaries, head, through, Some(&[graph]))
            .unwrap();
    }
    for graph in GRAPHS {
        assert!(matches!(
            super::super::member_boundary::check_boundaries(
                &boundaries,
                head,
                through,
                Some(&[graph])
            ),
            Err(Error::MemberMigrationBoundary { .. })
        ));
    }
    let history = lab.history();
    let head = lab.legacy.latest_tx_id().unwrap();
    lab.run(&lock, true).unwrap();
    assert_eq!(lab.history(), history);
    assert_eq!(lab.legacy.latest_tx_id().unwrap(), head);
}

#[test]
fn a_breached_last_member_refuses_before_advancing_any_member() {
    let mut lab = Lab::new();
    let lock = lab.lock();
    // Simulate a fence breach: remove the test fence, commit an ordinary
    // member write, then restore the exact route coordinates. The sealed
    // journal remains untouched and must detect that retained-state drift.
    lab.legacy
        .conn
        .execute("DELETE FROM routed_graph_fence WHERE iri=?1", [GRAPHS[2]])
        .unwrap();
    change(
        &mut lab.legacy,
        GRAPHS[2],
        "urn:breach",
        Value::Bool(true),
        Op::Assert,
    );
    lab.legacy.fence_routed_graph(GRAPHS[2], 3, 7).unwrap();
    let head = lab.legacy.latest_tx_id().unwrap();
    assert!(
        matches!(lab.run(&lock, true), Err(Error::GraphSetFenceBreach { graph }) if graph == GRAPHS[2])
    );
    assert_eq!(lab.legacy.latest_tx_id().unwrap(), head);
    assert_eq!(
        std::fs::read(lab.dir.path().join("catalog.json")).unwrap(),
        lab.current
    );
}

#[test]
fn every_member_step_and_external_journal_gap_resumes_without_double_application() {
    for stop in 0_usize..=9 {
        let mut lab = Lab::new();
        let lock = lab.lock();
        let mut remaining = stop;
        for graph in GRAPHS {
            let sealed = lab.legacy.member_current_digest(graph).unwrap();
            let mut member =
                SetMember::read(&mut lab.legacy, lock.reader(), graph, &sealed).unwrap();
            let plan = ReversePlan {
                graph,
                catalog_revision: 3,
                generation: 7,
            };
            for _ in 0..remaining.min(3) {
                lab.legacy
                    .retained_reverse_step(&plan, &mut member, AT)
                    .unwrap();
            }
            remaining = remaining.saturating_sub(3);
        }
        drop(lab.legacy);
        lab.legacy = Store::open(lab.dir.path().join("legacy.db").to_str().unwrap()).unwrap();
        let status = lab.run(&lock, true).unwrap();
        assert!(status.catalog_published, "stop {stop}");
        let head = lab.legacy.latest_tx_id().unwrap();
        lab.run(&lock, true).unwrap();
        assert_eq!(lab.legacy.latest_tx_id().unwrap(), head, "stop {stop}");
    }
}

#[test]
fn interrupted_reconciliation_rolls_back_retractions_and_resumes() {
    let mut lab = Lab::new();
    let lock = lab.lock();
    let sealed = lab.legacy.member_current_digest(GRAPHS[0]).unwrap();
    let mut member = SetMember::read(&mut lab.legacy, lock.reader(), GRAPHS[0], &sealed).unwrap();
    let plan = ReversePlan {
        graph: GRAPHS[0],
        catalog_revision: 3,
        generation: 7,
    };
    lab.legacy
        .retained_reverse_step(&plan, &mut member, AT)
        .unwrap();
    let before = lab.history();
    lab.legacy.conn.execute_batch("CREATE TRIGGER fail_reverse_assert BEFORE INSERT ON facts WHEN NEW.op=1 BEGIN SELECT RAISE(ABORT,'injected reconciliation failure'); END;").unwrap();
    assert!(
        lab.legacy
            .retained_reverse_step(&plan, &mut member, AT)
            .is_err()
    );
    assert_eq!(lab.history(), before);
    assert_eq!(lab.legacy.member_current_digest(GRAPHS[0]).unwrap(), sealed);
    assert_eq!(
        lab.legacy
            .retained_reverse_state(&plan, &mut member)
            .unwrap(),
        ReverseState::Reconciling
    );
    lab.legacy
        .conn
        .execute_batch("DROP TRIGGER fail_reverse_assert")
        .unwrap();
    lab.run(&lock, true).unwrap();
}

/// An in-memory store that holds exactly these facts of the first member.
fn filled(facts: &[GraphFact]) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    let g = store.graph_create(GRAPHS[0]).unwrap();
    for row in facts {
        let f = &row.fact;
        let datum = Datum {
            entity: store.intern(&f.subject).unwrap(),
            attribute: store.intern(&f.predicate).unwrap(),
            value: match &f.object {
                Ok(iri) => Value::Ref(store.intern(iri).unwrap()),
                Err(value) => value.clone(),
            },
            valid_from: f.valid_from.clone(),
            valid_to: None,
            op: Op::Assert,
        };
        store
            .transact_to_graph(&[datum], AT, None, row.source.as_deref(), g)
            .unwrap();
    }
    store
}

#[test]
fn retained_difference_preserves_unchanged_producer_claims() {
    let mut legacy = Store::open_in_memory().unwrap();
    let graph = legacy.graph_create(GRAPHS[0]).unwrap();
    let datum = Datum {
        entity: legacy.intern("urn:shared").unwrap(),
        attribute: legacy.intern("urn:p").unwrap(),
        value: Value::Str("shared".into()),
        valid_from: AT.into(),
        valid_to: None,
        op: Op::Assert,
    };
    let mut original = Vec::new();
    for source in ["producer-a", "producer-b"] {
        original.push(
            legacy
                .transact_to_graph(std::slice::from_ref(&datum), AT, None, Some(source), graph)
                .unwrap(),
        );
    }
    let mut owner = legacy.export_routed_graph(GRAPHS[0]).unwrap();
    let sealed = legacy.member_current_digest(GRAPHS[0]).unwrap();
    let changed = owner
        .iter_mut()
        .find(|f| f.source.as_deref() == Some("producer-b"))
        .unwrap();
    changed.source = Some("producer-c".into());
    changed.fact.valid_from = "2026-11-02T00:00:00Z".into();
    let owner = filled(&owner);
    legacy.fence_routed_graph(GRAPHS[0], 3, 7).unwrap();
    let plan = ReversePlan {
        graph: GRAPHS[0],
        catalog_revision: 3,
        generation: 7,
    };
    let mut member = SetMember::read(&mut legacy, &owner, GRAPHS[0], &sealed).unwrap();
    while legacy
        .retained_reverse_step(&plan, &mut member, "2026-11-03T00:00:00Z")
        .unwrap()
        != ReverseState::Lifted
    {}
    assert_eq!(
        legacy.member_current_digest(GRAPHS[0]).unwrap(),
        owner.member_current_digest(GRAPHS[0]).unwrap()
    );
    for (tx, expected_live) in original.into_iter().zip([true, false]) {
        let live: bool = legacy
            .conn
            .query_row(
                "SELECT valid_to IS NULL FROM facts WHERE tx=?1 AND op=1",
                [tx],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(live, expected_live);
    }
    let head = legacy.latest_tx_id().unwrap();
    legacy
        .retained_reverse_step(&plan, &mut member, "2026-11-03T00:00:00Z")
        .unwrap();
    assert_eq!(legacy.latest_tx_id().unwrap(), head);
}

#[test]
fn stale_last_member_epoch_refuses_before_advancing_any_member() {
    let mut lab = Lab::new();
    let path = lab.dir.path().join("set.journal");
    let original = std::fs::read_to_string(&path).unwrap();
    let mut lines = original.lines();
    let mut stale = format!("{}\n", lines.next().unwrap());
    let mut changed = 0;
    for line in lines {
        let mut record: Record = serde_json::from_str(line).unwrap();
        if record.member_graph_iri == GRAPHS[2] && record.step == Step::Forwarded {
            // Use a real but unrelated epoch. Leave even the final Published record intact.
            assert_ne!(record.owner_file_epoch, lab.epoch);
            record.owner_file_epoch = lab.epoch.clone();
            changed += 1;
            stale.push_str(&serde_json::to_string(&record).unwrap());
        } else {
            stale.push_str(line);
        }
        stale.push('\n');
    }
    assert_eq!(changed, 1);
    std::fs::write(&path, &stale).unwrap();

    let snapshot = |store: &Store| {
        (
            store.latest_tx_id().unwrap(),
            store.routed_graph_fence_rows().unwrap(),
            GRAPHS.map(|graph| store.member_current_digest(graph).unwrap()),
        )
    };
    let legacy = snapshot(&lab.legacy);
    let owner = snapshot(lab.owner.as_ref().unwrap());
    let history = lab.history();
    for execute in [false, true] {
        let lock = lab.lock();
        let err = lab.run(&lock, execute).unwrap_err();
        assert!(
            matches!(&err, Error::PolicyDenied(reason) if reason ==
                "graph-set lifecycle: member journal has a changed seal, epoch or unfinished forward crossing"),
            "execute={execute}: {err}"
        );
        drop(lock);
        let owner_path = lab.dir.path().join("owner.db");
        let reopened = Store::open(owner_path.to_str().unwrap()).unwrap();
        assert_eq!(snapshot(&reopened), owner);
        assert_eq!(snapshot(&lab.legacy), legacy);
        assert_eq!(lab.history(), history);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), stale);
        assert_eq!(
            std::fs::read(lab.dir.path().join("catalog.json")).unwrap(),
            lab.current
        );
    }

    std::fs::write(&path, original).unwrap();
    let lock = lab.lock();
    let preview = lab.run(&lock, false).unwrap();
    assert_eq!(preview.members.len(), GRAPHS.len());
    assert!(preview.members.iter().all(|m| m.state == "planned"));
    assert!(lab.run(&lock, true).unwrap().catalog_published);
    assert_eq!(snapshot(&lab.legacy).2, owner.2);
}

#[test]
fn changed_binding_refuses_before_advancing_any_member() {
    for field in ["version", "set_id", "catalog_sha256", "preparation_sha256"] {
        let mut lab = Lab::new();
        let lock = lab.lock();
        let path = lab.dir.path().join("set.journal");
        let bytes = std::fs::read(&path).unwrap();
        let newline = bytes.iter().position(|b| *b == b'\n').unwrap();
        let mut binding: serde_json::Value = serde_json::from_slice(&bytes[..newline]).unwrap();
        binding[field] = if field == "version" {
            json!(2)
        } else {
            json!("changed")
        };
        let mut changed = serde_json::to_vec(&binding).unwrap();
        changed.extend_from_slice(&bytes[newline..]);
        std::fs::write(&path, &changed).unwrap();
        let head = lab.legacy.latest_tx_id().unwrap();
        for execute in [false, true] {
            assert!(
                lab.run(&lock, execute)
                    .unwrap_err()
                    .to_string()
                    .contains("binding changed"),
                "{field}"
            );
            assert_eq!(lab.legacy.latest_tx_id().unwrap(), head);
            assert_eq!(std::fs::read(&path).unwrap(), changed);
            assert_eq!(
                std::fs::read(lab.dir.path().join("catalog.json")).unwrap(),
                lab.current
            );
        }
    }
}

#[test]
fn missing_or_empty_admission_journal_is_never_created_or_initialized() {
    let mut lab = Lab::new();
    let lock = lab.lock();
    let path = lab.dir.path().join("set.journal");
    std::fs::remove_file(&path).unwrap();
    for execute in [false, true] {
        assert!(lab.run(&lock, execute).is_err());
        assert!(!path.exists());
    }
    std::fs::write(&path, []).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    for execute in [false, true] {
        assert!(lab.run(&lock, execute).is_err());
        assert!(std::fs::read(&path).unwrap().is_empty());
    }
}

/// A planned reverse takes the graphs off the moved list, so the central
/// search finds them again, with what their owner added meanwhile.
#[test]
fn a_reversed_set_is_searchable_again() {
    use crate::graph_catalog::GraphSetCatalog;
    let mut lab = Lab::new();
    let owner = lab.owner.as_mut().unwrap();
    let g = owner.graph_create(GRAPHS[0]).unwrap();
    let label = Datum {
        entity: owner.intern("urn:after").unwrap(),
        attribute: owner
            .intern("http://www.w3.org/2000/01/rdf-schema#label")
            .unwrap(),
        value: Value::Str("Compass after".into()),
        valid_from: AT.into(),
        valid_to: None,
        op: Op::Assert,
    };
    owner
        .transact_to_graph(&[label], AT, None, Some("producer"), g)
        .unwrap();
    let tell = |store: &mut Store, catalog: &[u8]| {
        let catalog = GraphSetCatalog::from_json(catalog).unwrap();
        store.set_moved_graphs(catalog.routed_members().map(Into::into).collect());
    };
    let named =
        json!({"query":"compass","mode":"keyword","graph":GRAPHS[0],"require_complete":true});
    let wide = json!({"query":"compass","mode":"keyword"});
    let resolve = json!({"name":"Compass after"});

    lab.legacy.search_config_mut().keyword = true;
    lab.legacy.initialize_lexical_index().unwrap();
    while !lab.legacy.backfill_lexical_batch(100).unwrap().complete {}
    let current = lab.current.clone();
    tell(&mut lab.legacy, &current);
    assert!(matches!(
        crate::tool_search(&lab.legacy, &named),
        Err(Error::GraphMoved { .. })
    ));
    assert_eq!(
        crate::tool_search(&lab.legacy, &wide).unwrap()["complete"],
        false
    );

    let lock = lab.lock();
    assert!(lab.run(&lock, true).unwrap().catalog_published);
    let published = std::fs::read(lab.dir.path().join("catalog.json")).unwrap();
    tell(&mut lab.legacy, &published);
    for input in [&named, &wide] {
        let answer = crate::tool_search(&lab.legacy, input).unwrap();
        assert_eq!(answer["results"][0]["entity"], "urn:after", "{answer}");
        assert!(answer["search_scope"].get("moved_graphs").is_none());
        // This fixture registers ROOT's name twice, so a wide search is partial.
        assert_eq!(answer["complete"], *input == named, "{answer}");
    }
    let answer = crate::tool_resolve_entity(&lab.legacy, &resolve).unwrap();
    assert_eq!(answer["candidates"][0]["iri"], "urn:after");
    assert!(answer.get("search_scope").is_none());
}

/// Runs the reverse with a hook after each durable step.
fn run_with(
    lab: &mut Lab,
    lock: &OwnerLock,
    edge: impl FnMut(&str) -> Result<()>,
) -> Result<Reversed> {
    let request = Request {
        graph_set: &lab.current,
        next_catalog: &lab.next,
        graph: GRAPHS[1],
        journal: &lab.dir.path().join("set.journal"),
        catalog: &lab.dir.path().join("catalog.json"),
        execute: true,
    };
    lab.legacy
        .ensure_ownership_writable()
        .and_then(|()| lab.legacy.reverse_from(lock.reader(), &request, AT, edge))
}

/// Everything the reverse leaves behind, each closed and asserted claim with
/// its transaction included.
fn outcome(lab: &Lab) -> (Vec<String>, Vec<String>, Vec<String>, Vec<u8>) {
    let rows = |sql: &str| -> Vec<String> {
        lab.legacy
            .conn
            .prepare(sql)
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap()
    };
    let journal = std::fs::read_to_string(lab.dir.path().join("set.journal")).unwrap();
    let steps = journal
        .lines()
        .skip(1)
        .map(|line| {
            let r: Record = serde_json::from_str(line).unwrap();
            format!(
                "{} {:?} {:?}",
                r.member_graph_iri, r.step, r.legacy_current_digest
            )
        })
        .collect();
    (
        rows(
            "SELECT f.g||' '||f.e||' '||f.a||' '||hex(f.v)||' '||f.tx||' '||f.op||' '||f.valid_from
             ||' '||ifnull(f.valid_to,'-')||' '||ifnull(t.source,'-')
             FROM facts f JOIN transactions t ON t.id=f.tx ORDER BY f.rowid",
        ),
        rows(
            "SELECT iri||' '||from_revision||' '||to_revision||' '||multiset_sha256||' '||facts
             ||' '||state FROM routed_graph_reconcile ORDER BY iri",
        ),
        steps,
        std::fs::read(lab.dir.path().join("catalog.json")).unwrap(),
    )
}

#[test]
fn a_stop_after_every_durable_step_resumes_to_the_same_result() {
    let mut straight = Lab::new();
    let lock = straight.lock();
    let mut edges = Vec::new();
    let receipt = run_with(&mut straight, &lock, |name| {
        edges.push(name.to_owned());
        Ok(())
    })
    .unwrap();
    let member = [
        "reconciling-record",
        "reconciling",
        "proven",
        "lifted",
        "reversed-record",
    ];
    let mut names = [member; 3].concat();
    names.push("catalog-published");
    assert_eq!(edges, names);
    // Each file is read once before the first write. After that legacy is
    // read again only for what an import changed: the member itself, and each
    // later member before its own import.
    assert_eq!(receipt.reads, [3 + 3 + 2, 3]);
    let expected = outcome(&straight);
    for stop in 0..edges.len() {
        let mut lab = Lab::new();
        let lock = lab.lock();
        let mut step = 0;
        let stopped = run_with(&mut lab, &lock, |_| {
            step += 1;
            if step > stop {
                return Err(refused("injected stop"));
            }
            Ok(())
        });
        assert!(stopped.is_err());
        drop(lab.legacy);
        lab.legacy = Store::open(lab.dir.path().join("legacy.db").to_str().unwrap()).unwrap();
        let resumed = run_with(&mut lab, &lock, |_| Ok(())).unwrap();
        assert_eq!(
            serde_json::to_value(&resumed.status).unwrap()["members"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| (
                    m["graph"].clone(),
                    m["state"].clone(),
                    m["owner_facts"].clone()
                ))
                .collect::<Vec<_>>(),
            GRAPHS
                .map(|g| (json!(g), json!("lifted"), json!(3)))
                .to_vec()
        );
        let mut actual = outcome(&lab);
        // Store and epoch ids differ between two labs, facts do not.
        actual.3.clone_from(&expected.3);
        assert_eq!(actual, expected, "stop {stop}");
        assert_eq!(
            std::fs::read(lab.dir.path().join("catalog.json")).unwrap(),
            lab.next
        );
    }
}

/// Write to the legacy file behind the reverse. A raw connection takes no
/// writer lease, and without the fence triggers only the change counters and
/// the digests can notice it.
fn tamper(lab: &Path, sql: &str) {
    let raw = rusqlite::Connection::open(lab.join("legacy.db")).unwrap();
    let fences: Vec<(String, String)> = raw
        .prepare("SELECT name, sql FROM sqlite_master WHERE type='trigger' AND tbl_name='facts'")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    for (name, _) in &fences {
        raw.execute_batch(&format!("DROP TRIGGER \"{name}\""))
            .unwrap();
    }
    assert_eq!(raw.execute(sql, []).unwrap(), 1, "{sql}");
    for (_, create) in &fences {
        raw.execute_batch(create).unwrap();
    }
}

#[test]
fn a_member_changed_behind_the_reverse_is_read_again_and_never_advances() {
    // Steps of the first member and the first of the second one; the change
    // hits the last member, so its own check has to find it.
    for stop in 1..=6 {
        let mut lab = Lab::new();
        let lock = lab.lock();
        let dir = lab.dir.path().to_owned();
        let id = lab.legacy.committed_graph_id(GRAPHS[2]).unwrap().unwrap();
        let mut step = 0;
        let error = run_with(&mut lab, &lock, |_| {
            step += 1;
            if step == stop {
                tamper(
                    &dir,
                    &format!(
                        "UPDATE facts SET valid_from='2020-01-01T00:00:00Z' WHERE rowid=
                         (SELECT min(rowid) FROM facts WHERE g={id} AND op=1 AND valid_to IS NULL)"
                    ),
                );
            }
            Ok(())
        })
        .err()
        .unwrap();
        assert!(
            matches!(&error, Error::GraphSetFenceBreach { graph } if graph == GRAPHS[2]),
            "stop {stop}: {error}"
        );
        assert_eq!(
            std::fs::read(dir.join("catalog.json")).unwrap(),
            lab.current
        );
        let fences = lab.legacy.routed_graph_fence_rows().unwrap();
        assert!(fences.iter().any(|row| row.0 == GRAPHS[2]));
    }
}

#[test]
fn an_imported_member_changed_before_its_lift_stays_fenced() {
    let mut lab = Lab::new();
    let lock = lab.lock();
    let dir = lab.dir.path().to_owned();
    let id = lab.legacy.committed_graph_id(GRAPHS[0]).unwrap().unwrap();
    let error = run_with(&mut lab, &lock, |name| {
        if name == "proven" {
            tamper(
                &dir,
                &format!(
                    "UPDATE facts SET valid_from='2020-01-01T00:00:00Z' WHERE rowid=
                     (SELECT min(rowid) FROM facts WHERE g={id} AND op=1 AND valid_to IS NULL)"
                ),
            );
        }
        Ok(())
    })
    .err()
    .unwrap();
    assert!(error.to_string().contains("staying fenced"), "{error}");
    assert_eq!(lab.legacy.routed_graph_fence_rows().unwrap().len(), 3);
}

#[test]
fn a_change_outside_the_set_costs_a_read_and_does_not_refuse() {
    let mut lab = Lab::new();
    let lock = lab.lock();
    let dir = lab.dir.path().to_owned();
    let id = lab.legacy.committed_graph_id(OTHER).unwrap().unwrap();
    let reversed = run_with(&mut lab, &lock, |name| {
        if name == "catalog-published" {
            return Ok(());
        }
        tamper(
            &dir,
            &format!(
                "UPDATE facts SET valid_from=valid_from WHERE rowid=
                 (SELECT min(rowid) FROM facts WHERE g={id})"
            ),
        );
        Ok(())
    })
    .unwrap();
    assert!(reversed.status.catalog_published);
    assert!(reversed.reads[0] > 8, "{:?}", reversed.reads);
    assert_eq!(reversed.reads[1], 3);
}

fn fact(s: &str, p: &str, object: std::result::Result<&str, Value>, source: &str) -> GraphFact {
    GraphFact {
        source: (!source.is_empty()).then(|| source.into()),
        fact: SliceFact {
            subject: s.into(),
            predicate: p.into(),
            object: object.map(Into::into),
            valid_from: AT.into(),
        },
    }
}

/// The streamed comparison finds the seals and the facts that a comparison of
/// two complete exports finds, in every kind of fact.
#[test]
fn a_streamed_comparison_equals_the_comparison_of_two_exports() {
    let blank = format!("{}b1", crate::rdf::BLANK_PREFIX);
    let nan = |bits| Value::Float(f64::from_bits(bits));
    let typed = |lexical: &str| Value::Typed {
        lexical: lexical.into(),
        datatype: "http://www.w3.org/2001/XMLSchema#integer".into(),
    };
    let pool = [
        fact("urn:a", "urn:p", Ok("urn:o"), "one"),
        fact("urn:a", "urn:p", Ok("urn:o"), "two"),
        fact("urn:a", "urn:p", Ok("urn:o"), ""),
        fact("urn:a", "urn:p", Err(Value::Str("urn:o".into())), "one"),
        fact(&blank, "urn:p", Ok(&blank), "one"),
        fact("urn:a", "urn:p", Err(nan(0x7ff8_0000_0000_0000)), "one"),
        fact("urn:a", "urn:p", Err(nan(0x7ff8_0000_0000_0001)), "one"),
        fact("urn:a", "urn:p", Err(Value::Int(1)), "one"),
        fact("urn:a", "urn:p", Err(typed("1")), "one"),
        fact("urn:a", "urn:p", Err(typed("01")), "one"),
        fact("urn:a", "urn:p", Err(Value::Bytes(vec![0, 255])), "one"),
        // One seal row, two facts: only the lengths tell them apart.
        fact("urn:a> <urn:b", "urn:c", Ok("urn:o"), "one"),
        fact("urn:a", "urn:b> <urn:c", Ok("urn:o"), "one"),
    ];
    let mut seed = 7_u32;
    for round in 0..40 {
        let mut some = || -> Vec<GraphFact> {
            pool.iter()
                .filter(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    seed >> 31 == 0
                })
                .cloned()
                .collect()
        };
        let (mut legacy, owner) = (filled(&some()), filled(&some()));
        let [old, new] = [&legacy, &owner].map(|s| s.export_routed_graph(GRAPHS[0]).unwrap());
        let found = compare(&mut legacy, &owner, GRAPHS[0]).unwrap();
        for (seal, facts) in [(&found.legacy, &old), (&found.owner, &new)] {
            let whole = legacy.member_current_digest_of(GRAPHS[0], facts).unwrap();
            assert_eq!(seal, &whole, "round {round}");
        }
        assert_eq!(found.owner_facts, new.len());
        let key = |f: &GraphFact| {
            format!(
                "{:?} {:?}",
                f,
                f.fact.object.as_ref().map_err(Value::to_bytes)
            )
        };
        let only = |a: &[GraphFact], b: &[GraphFact]| -> Vec<String> {
            let mut other: Vec<_> = b.iter().map(key).collect();
            a.iter()
                .map(key)
                .filter(|f| match other.iter().position(|o| o == f) {
                    Some(place) => {
                        other.remove(place);
                        false
                    }
                    None => true,
                })
                .collect()
        };
        for (store, rows, expected) in [
            (&legacy, &found.difference.legacy, only(&old, &new)),
            (&owner, &found.difference.owner, only(&new, &old)),
        ] {
            let g = store.committed_graph_id(GRAPHS[0]).unwrap().unwrap();
            let facts = store.facts_at(g, rows).unwrap();
            assert_eq!(facts.iter().map(key).collect::<Vec<_>>(), expected);
        }
    }
}

#[test]
fn rejected_import_commit_forces_a_full_read_on_reuse() {
    let mut lab = Lab::new();
    let lock = lab.lock();
    let graph = GRAPHS[0];
    let plan = ReversePlan {
        graph,
        catalog_revision: 3,
        generation: 7,
    };
    let sealed = lab.legacy.member_current_digest(graph).unwrap();
    let mut member = SetMember::read(&mut lab.legacy, lock.reader(), graph, &sealed).unwrap();
    lab.legacy
        .retained_reverse_step(&plan, &mut member, AT)
        .unwrap();

    // Reject the outer RELEASE after the imported facts have passed equality.
    lab.legacy.conn.commit_hook(Some(|| true)).unwrap();
    let err = lab
        .legacy
        .retained_reverse_step(&plan, &mut member, AT)
        .unwrap_err();
    lab.legacy.conn.commit_hook(None::<fn() -> bool>).unwrap();
    assert!(
        matches!(&err, Error::Sqlite(rusqlite::Error::SqliteFailure(code, _))
        if code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_COMMITHOOK),
        "{err}"
    );
    assert_eq!(member.reads, [2, 1]);
    assert!(lab.legacy.conn.is_autocommit());
    assert_eq!(lab.legacy.member_current_digest(graph).unwrap(), sealed);
    assert!(!lab.legacy.retained_reverse_equal(&mut member).unwrap());
    assert_eq!(member.reads, [3, 1]);
    assert!(lab.run(&lock, true).unwrap().catalog_published);
}

#[test]
fn source_fence_allowances_are_exact_at_each_step() {
    for n in [1, 3] {
        for extra in [false, true] {
            let mut lab = Lab::new();
            let lock = lab.lock();
            let graph = GRAPHS[0];
            let plan = ReversePlan {
                graph,
                catalog_revision: 3,
                generation: 7,
            };
            let legacy = &mut lab.legacy;
            for i in 0..n {
                legacy
                    .cut_over_routed_source(&format!("snapshot:p{i}"), graph, 3, 7, AT)
                    .unwrap();
            }
            assert_eq!(legacy.routed_source_fence_rows().unwrap().len(), n);
            if extra {
                // One unexpected write during each ledger operation.
                legacy
                    .conn
                    .execute_batch(
                        "CREATE TEMP TABLE unexpected(x);
                     CREATE TEMP TRIGGER move AFTER UPDATE ON routed_graph_fence
                     BEGIN INSERT INTO unexpected VALUES (1); END;
                     CREATE TEMP TRIGGER restore AFTER INSERT ON routed_graph_fence
                     BEGIN INSERT INTO unexpected VALUES (1); END;
                     CREATE TEMP TRIGGER lift AFTER DELETE ON routed_graph_fence
                     WHEN EXISTS (SELECT 1 FROM routed_graph_reconcile WHERE state='proven')
                     BEGIN INSERT INTO unexpected VALUES (1); END;",
                    )
                    .unwrap();
            }
            let sealed = legacy.member_current_digest(graph).unwrap();
            let mut member = SetMember::read(legacy, lock.reader(), graph, &sealed).unwrap();
            let mut reads = 1;
            for state in [
                ReverseState::Reconciling,
                ReverseState::Proven,
                ReverseState::Lifted,
            ] {
                assert_eq!(
                    legacy
                        .retained_reverse_step(&plan, &mut member, AT)
                        .unwrap(),
                    state
                );
                assert_eq!(
                    legacy.retained_reverse_equal(&mut member).unwrap(),
                    state != ReverseState::Reconciling
                );
                // Import always reads once to prove the new facts.
                reads += usize::from(state == ReverseState::Proven) + usize::from(extra);
                assert_eq!(member.reads, [reads, 1], "{state:?}, n={n}, extra={extra}");
                let sources = legacy.routed_source_fence_rows().unwrap();
                assert_eq!(
                    sources.len(),
                    if state == ReverseState::Lifted { 0 } else { n }
                );
                assert!(
                    sources
                        .iter()
                        .all(|(_, g, r, v)| g == graph && (*r, *v) == (4, 8))
                );
            }
        }
    }
}

#[test]
fn failed_import_sort_rolls_back_and_resumes_after_repair() {
    use crate::store::bounded_sort::NEXT_SPILL_DIR;
    let mut lab = Lab::new();
    let lock = lab.lock();
    let graph = GRAPHS[0];
    let plan = ReversePlan {
        graph,
        catalog_revision: 3,
        generation: 7,
    };
    let sealed = lab.legacy.member_current_digest(graph).unwrap();
    let mut member = SetMember::read(&mut lab.legacy, lock.reader(), graph, &sealed).unwrap();
    lab.legacy
        .retained_reverse_step(&plan, &mut member, AT)
        .unwrap();
    let before = outcome(&lab);
    let head = lab.legacy.latest_tx_id().unwrap();
    let fences = lab.legacy.routed_graph_fence_rows().unwrap();

    // Fail the equality sort inside the savepoint, after reconciliation.
    let dir = lab.dir.path().join("spill");
    std::fs::write(&dir, []).unwrap();
    NEXT_SPILL_DIR.set(Some(dir.clone()));
    let error = lab
        .legacy
        .retained_reverse_step(&plan, &mut member, AT)
        .unwrap_err();
    assert!(
        matches!(error, Error::Store(ref msg) if msg.starts_with("sorting graph rows:")),
        "{error}"
    );
    assert_eq!(member.reads, [2, 1]);
    assert!(lab.legacy.conn.is_autocommit());
    assert_eq!(outcome(&lab), before);
    assert_eq!(lab.legacy.latest_tx_id().unwrap(), head);
    assert_eq!(lab.legacy.member_current_digest(graph).unwrap(), sealed);
    assert_eq!(lab.legacy.routed_graph_fence_rows().unwrap(), fences);
    assert_eq!(
        lab.legacy
            .retained_reverse_state(&plan, &mut member)
            .unwrap(),
        ReverseState::Reconciling
    );
    std::fs::remove_file(&dir).unwrap();
    std::fs::create_dir(&dir).unwrap();
    let mut retry = SetMember::read(&mut lab.legacy, lock.reader(), graph, &sealed).unwrap();
    NEXT_SPILL_DIR.set(Some(dir));
    assert_eq!(
        lab.legacy
            .retained_reverse_step(&plan, &mut retry, AT)
            .unwrap(),
        ReverseState::Proven
    );
    assert!(NEXT_SPILL_DIR.take().is_none());
    let result = lab.run(&lock, true).unwrap();
    assert!(result.catalog_published);
    assert!(result.members.iter().all(|m| m.state == "lifted"));
    let mut straight = Lab::new();
    let straight_lock = straight.lock();
    straight.run(&straight_lock, true).unwrap();
    let (facts, states, steps, catalog) = outcome(&lab);
    let (expected_facts, expected_states, expected_steps, _) = outcome(&straight);
    assert_eq!(facts, expected_facts);
    assert_eq!(states, expected_states);
    assert_eq!(steps, expected_steps);
    assert_eq!(catalog, lab.next);
}
