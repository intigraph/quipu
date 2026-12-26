use super::*;
use crate::store::graph_multiset_sha256;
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
            let facts = lock.export_routed_graph(graph).unwrap();
            let plan = ReversePlan {
                graph,
                catalog_revision: 3,
                generation: 7,
            };
            for _ in 0..remaining.min(3) {
                lab.legacy
                    .retained_reverse_step(&plan, &facts, &sealed, AT)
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
    let facts = lock.export_routed_graph(GRAPHS[0]).unwrap();
    let plan = ReversePlan {
        graph: GRAPHS[0],
        catalog_revision: 3,
        generation: 7,
    };
    lab.legacy
        .retained_reverse_step(&plan, &facts, &sealed, AT)
        .unwrap();
    let before = lab.history();
    lab.legacy.conn.execute_batch("CREATE TRIGGER fail_reverse_assert BEFORE INSERT ON facts WHEN NEW.op=1 BEGIN SELECT RAISE(ABORT,'injected reconciliation failure'); END;").unwrap();
    assert!(
        lab.legacy
            .retained_reverse_step(&plan, &facts, &sealed, AT)
            .is_err()
    );
    assert_eq!(lab.history(), before);
    assert_eq!(lab.legacy.member_current_digest(GRAPHS[0]).unwrap(), sealed);
    assert_eq!(
        lab.legacy
            .retained_reverse_state(&plan, &facts, &sealed)
            .unwrap(),
        ReverseState::Reconciling
    );
    lab.legacy
        .conn
        .execute_batch("DROP TRIGGER fail_reverse_assert")
        .unwrap();
    lab.run(&lock, true).unwrap();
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
    legacy.fence_routed_graph(GRAPHS[0], 3, 7).unwrap();
    let plan = ReversePlan {
        graph: GRAPHS[0],
        catalog_revision: 3,
        generation: 7,
    };
    while legacy
        .retained_reverse_step(&plan, &owner, &sealed, "2026-11-03T00:00:00Z")
        .unwrap()
        != ReverseState::Lifted
    {}
    assert_eq!(
        legacy.member_current_digest(GRAPHS[0]).unwrap(),
        legacy.member_current_digest_of(GRAPHS[0], &owner).unwrap()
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
        .retained_reverse_step(&plan, &owner, &sealed, "2026-11-03T00:00:00Z")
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
