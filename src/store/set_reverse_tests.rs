use super::*;
use crate::{Datum, Op, Value};
use serde_json::json;
const GRAPHS: [&str; 3] = ["urn:set:a", "urn:set:b", "urn:set:c"];
const AT: &str = "2026-01-01T00:00:00Z";

fn write(store: &mut Store, graph: &str, subject: &str, value: &str, op: Op) {
    let g = store.graph_create(graph).unwrap();
    let d = Datum {
        entity: store.intern(subject).unwrap(),
        attribute: store.intern("urn:p").unwrap(),
        value: Value::Str(value.into()),
        valid_from: AT.into(),
        valid_to: None,
        op,
    };
    store
        .transact_to_graph(&[d], AT, None, Some("producer"), g)
        .unwrap();
}

struct Lab {
    dir: tempfile::TempDir,
    next: Vec<u8>,
    owner: Vec<Vec<super::super::GraphFact>>,
}
impl Lab {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("legacy.db");
        let candidate = dir.path().join("owner.db");
        {
            let mut l = Store::open(db.to_str().unwrap()).unwrap();
            for g in GRAPHS {
                for (s, v) in [
                    ("urn:keep", "keep"),
                    ("urn:delete", "deleted"),
                    ("urn:modify", "old"),
                ] {
                    write(&mut l, g, s, v, Op::Assert);
                }
            }
            Store::open(candidate.to_str().unwrap()).unwrap();
        }
        Store::adopt(db.to_str().unwrap()).unwrap();
        Store::adopt(candidate.to_str().unwrap()).unwrap();
        let l = Store::open(db.to_str().unwrap()).unwrap();
        let mut o = Store::open(candidate.to_str().unwrap()).unwrap();
        let pin = |s: &Store, graph: &str, file: &str| {
            json!({"graph":graph,"file_id":file,
            "store_id":s.store_id().unwrap(),"log_epoch":s.log_epoch().unwrap(),"generation":4,"policy":"test"})
        };
        let mut doc = json!({"version":1,"revision":7,"legacy_store_id":l.store_id().unwrap(),"max_graphs":8,
            "budget":{"max_owners":1,"queued_per_owner":1,"readers_per_owner":1,"max_queued":1,"max_connections":4},
            "sets":[{"owner":pin(&o,GRAPHS[0],"owner"),"graphs":GRAPHS}],
            "legacy":{"participant":pin(&l,crate::schema::ROOT_GRAPH_IRI,"legacy"),"graphs":[crate::schema::ROOT_GRAPH_IRI]}});
        let bytes = serde_json::to_vec(&doc).unwrap();
        let p = o.plan_graph_set_prepare(&l, &bytes, GRAPHS[0]).unwrap();
        o.begin_graph_set_prepare(&p).unwrap();
        o.recover_graph_set_prepare(&bytes, false).unwrap();
        let set_id = hex::encode(Sha256::digest(&bytes));
        let epoch = o.log_epoch().unwrap();
        let mut records = Vec::new();
        let mut owner = Vec::new();
        for g in GRAPHS {
            let cut = graph_multiset_sha256(g, &l.export_routed_graph(g).unwrap());
            l.fence_routed_graph(g, 7, 4).unwrap();
            for step in [
                Step::Admitted,
                Step::Fenced,
                Step::Forwarded,
                Step::Published,
            ] {
                records.push(Record {
                    set_id: set_id.clone(),
                    member_graph_iri: g.into(),
                    step,
                    legacy_current_digest: cut.clone(),
                    owner_file_epoch: epoch.clone(),
                    tx_id: l.latest_tx_id().unwrap(),
                    ts: AT.into(),
                });
            }
            write(&mut o, g, "urn:delete", "deleted", Op::Retract);
            write(&mut o, g, "urn:modify", "old", Op::Retract);
            write(&mut o, g, "urn:modify", "new", Op::Assert);
            write(&mut o, g, "urn:add", "added", Op::Assert);
            owner.push(o.export_routed_graph(g).unwrap());
        }
        std::fs::write(dir.path().join("catalog.json"), bytes).unwrap();
        let mut log = Vec::new();
        for record in records {
            log.extend(serde_json::to_vec(&record).unwrap());
            log.push(b'\n');
        }
        std::fs::write(dir.path().join("coordinator.jsonl"), log).unwrap();
        use std::os::unix::fs::PermissionsExt;
        for name in ["catalog.json", "coordinator.jsonl"] {
            std::fs::set_permissions(
                dir.path().join(name),
                std::fs::Permissions::from_mode(0o600),
            )
            .unwrap();
        }
        doc["revision"] = json!(8);
        doc["sets"] = json!([]);
        doc["legacy"]["graphs"] = json!([
            crate::schema::ROOT_GRAPH_IRI,
            GRAPHS[0],
            GRAPHS[1],
            GRAPHS[2]
        ]);
        let next = serde_json::to_vec(&doc).unwrap();
        Self { dir, next, owner }
    }
    fn run(&self, execute: bool, crash: Option<usize>) -> Result<serde_json::Value> {
        run(
            &SetReverse {
                legacy: &self.dir.path().join("legacy.db"),
                owner: &self.dir.path().join("owner.db"),
                catalog: &self.dir.path().join("catalog.json"),
                journal: &self.dir.path().join("coordinator.jsonl"),
                next_catalog: &self.next,
                graph: GRAPHS[1],
                execute,
            },
            |path, _| Store::open(path),
            crash,
        )
    }
}

#[test]
fn set_reverse_resumes_after_every_durable_checkpoint_and_publication() {
    for crash in 1..=16 {
        let l = Lab::new();
        let error = l.run(true, Some(crash)).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("injected coordinator interruption"),
            "checkpoint {crash}: {error}"
        );
        l.run(true, None).unwrap();
        let db = l.dir.path().join("legacy.db");
        let store = Store::open_read_only(db.to_str().unwrap()).unwrap();
        for (g, facts) in GRAPHS.iter().zip(&l.owner) {
            assert_eq!(
                graph_multiset_sha256(g, &store.export_routed_graph(g).unwrap()),
                graph_multiset_sha256(g, facts)
            );
        }
        let tx = store.latest_tx_id().unwrap();
        drop(store);
        assert_eq!(
            std::fs::read(l.dir.path().join("catalog.json")).unwrap(),
            l.next
        );
        l.run(true, None).unwrap();
        assert_eq!(
            Store::open_read_only(db.to_str().unwrap())
                .unwrap()
                .latest_tx_id()
                .unwrap(),
            tx
        );
    }
}

#[test]
fn set_reverse_dry_run_and_partial_fence_refusal_do_not_write() {
    let l = Lab::new();
    let before = std::fs::read(l.dir.path().join("legacy.db")).unwrap();
    let journal = std::fs::read(l.dir.path().join("coordinator.jsonl")).unwrap();
    let catalog = std::fs::read(l.dir.path().join("catalog.json")).unwrap();
    l.run(false, None).unwrap();
    assert_eq!(
        std::fs::read(l.dir.path().join("legacy.db")).unwrap(),
        before
    );
    assert_eq!(
        std::fs::read(l.dir.path().join("coordinator.jsonl")).unwrap(),
        journal
    );
    let path = l.dir.path().join("coordinator.jsonl");
    let lines = String::from_utf8(journal).unwrap();
    let mut partial = String::new();
    for line in lines.lines() {
        let r: Record = serde_json::from_str(line).unwrap();
        if r.member_graph_iri != GRAPHS[2] {
            partial.push_str(line);
            partial.push('\n');
        }
    }
    std::fs::write(path, partial).unwrap();
    assert!(l.run(true, None).is_err());
    assert_eq!(
        std::fs::read(l.dir.path().join("legacy.db")).unwrap(),
        before
    );
    assert_eq!(
        std::fs::read(l.dir.path().join("catalog.json")).unwrap(),
        catalog
    );
}
