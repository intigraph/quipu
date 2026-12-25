use super::*;
use crate::{Datum, Op, Value};
use serde_json::json;

const GRAPHS: [&str; 3] = ["urn:set:a", "urn:set:b", "urn:set:c"];
const AT: &str = "2026-11-01T00:00:00Z";

struct Lab {
    dir: tempfile::TempDir,
    source: Store,
    owner: Store,
    catalog: Vec<u8>,
}

fn write(store: &mut Store, graph: &str, tag: Option<&str>, name: &str, value: Value) {
    let g = store.graph_create(graph).unwrap();
    let d = Datum {
        entity: store.intern(name).unwrap(),
        attribute: store.intern("urn:set:p").unwrap(),
        value,
        valid_from: AT.into(),
        valid_to: None,
        op: Op::Assert,
    };
    store.transact_to_graph(&[d], AT, None, tag, g).unwrap();
}

fn lab() -> Lab {
    lab_with_empty(false)
}

fn lab_with_empty(empty: bool) -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("legacy.db");
    let owner = dir.path().join("owner.db");
    {
        let mut s = Store::open(legacy.to_str().unwrap()).unwrap();
        for graph in GRAPHS {
            if empty && graph == GRAPHS[2] {
                continue;
            }
            write(
                &mut s,
                graph,
                Some("snapshot:one"),
                "urn:set:tagged",
                Value::Lang {
                    lexical: "Hello@en".into(),
                    lang: "en".into(),
                },
            );
            write(
                &mut s,
                graph,
                Some("custom-source"),
                "urn:set:custom",
                Value::Typed {
                    lexical: "001".into(),
                    datatype: "http://www.w3.org/2001/XMLSchema#integer".into(),
                },
            );
            let ref_id = s.intern("urn:set:object").unwrap();
            write(&mut s, graph, None, "urn:set:untagged", Value::Ref(ref_id));
        }
        // Deliberately allocate unrelated dictionary IDs in the destination.
        let o = Store::open(owner.to_str().unwrap()).unwrap();
        for i in 0..30 {
            o.intern(&format!("urn:unrelated:{i}")).unwrap();
        }
    }
    Store::adopt(legacy.to_str().unwrap()).unwrap();
    Store::adopt(owner.to_str().unwrap()).unwrap();
    let source = Store::open(legacy.to_str().unwrap()).unwrap();
    let owner = Store::open(owner.to_str().unwrap()).unwrap();
    let pin = |s: &Store, graph: &str, file: &str| {
        json!({"graph":graph,"file_id":file,
        "store_id":s.store_id().unwrap(),"log_epoch":s.log_epoch().unwrap(),
        "generation":7,"policy":"test-v1"})
    };
    let catalog = serde_json::to_vec(&json!({"version":1,"revision":3,
        "legacy_store_id":source.store_id().unwrap(),"max_graphs":8,
        "budget":{"max_owners":1,"queued_per_owner":1,"readers_per_owner":1,
            "max_queued":1,"max_connections":4},
        "sets":[{"owner":pin(&owner,GRAPHS[0],"owner"),"graphs":GRAPHS}],
        "legacy":{"participant":pin(&source,crate::schema::ROOT_GRAPH_IRI,"legacy"),
            "graphs":[crate::schema::ROOT_GRAPH_IRI]}}))
    .unwrap();
    Lab {
        dir,
        source,
        owner,
        catalog,
    }
}

fn plan(lab: &Lab) -> Plan {
    lab.owner
        .plan_graph_set_prepare(&lab.source, &lab.catalog, GRAPHS[1])
        .unwrap()
}

fn count(store: &Store) -> i64 {
    store
        .conn
        .query_row("SELECT count(*) FROM facts", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn prepares_three_members_losslessly_without_touching_legacy_and_is_idempotent() {
    let mut l = lab();
    let before = std::fs::read(l.dir.path().join("legacy.db")).unwrap();
    let head = l.source.latest_tx_id().unwrap();
    let p = plan(&l);
    assert_eq!(
        p.status.members.len(),
        3,
        "selecting one member includes the entire set"
    );
    assert!(l.owner.graph_set_prepare_status().unwrap().is_none());
    assert_eq!(count(&l.owner), 0, "planning is read-only");
    l.owner.begin_graph_set_prepare(&p).unwrap();
    assert_eq!(count(&l.owner), 0, "intent precedes every import");
    let status = l
        .owner
        .recover_graph_set_prepare(&l.catalog, false)
        .unwrap();
    assert_eq!(status.phase, Phase::AwaitingAdmission);
    assert_eq!(status.destination.log_epoch, l.owner.log_epoch().unwrap());
    assert_eq!(status.route_generation, 7);
    for member in &status.members {
        assert_eq!(member.count, 3);
        let facts = l.owner.export_routed_graph(&member.graph).unwrap();
        assert_eq!(
            graph_multiset_sha256(&member.graph, &facts),
            member.multiset_sha256
        );
    }
    let destination_head = l.owner.latest_tx_id().unwrap();
    assert_eq!(
        l.owner
            .recover_graph_set_prepare(&l.catalog, false)
            .unwrap(),
        status
    );
    assert_eq!(l.owner.latest_tx_id().unwrap(), destination_head);
    assert_eq!(l.owner.graph_set_prepare_status().unwrap(), Some(status));
    assert_eq!(l.source.latest_tx_id().unwrap(), head);
    assert!(l.source.routed_graphs_fenced().unwrap().is_empty());
    assert_eq!(
        std::fs::read(l.dir.path().join("legacy.db")).unwrap(),
        before
    );
}

#[test]
fn interrupted_import_rolls_back_every_member_then_resumes_the_sealed_cut() {
    let mut l = lab();
    let p = plan(&l);
    l.owner.begin_graph_set_prepare(&p).unwrap();
    // Reopen after the intent edge, as after process death.
    drop(l.owner);
    l.owner = Store::open(l.dir.path().join("owner.db").to_str().unwrap()).unwrap();
    // Legacy is still writable and may move; recovery imports the sealed P1
    // cut, never quietly relabels a newer cut. P3 must catch this delta up.
    write(
        &mut l.source,
        GRAPHS[0],
        None,
        "urn:set:later",
        Value::Int(99),
    );
    l.owner
        .conn
        .execute_batch(
            "CREATE TRIGGER fail_second BEFORE INSERT ON events
        WHEN NEW.type='graph.created' AND NEW.subject='urn:set:b'
        BEGIN SELECT RAISE(ABORT,'injected second-member failure'); END;",
        )
        .unwrap();
    assert!(
        l.owner
            .recover_graph_set_prepare(&l.catalog, false)
            .is_err()
    );
    assert_eq!(count(&l.owner), 0, "no partial member imports survive");
    assert_eq!(
        l.owner.graph_set_prepare_status().unwrap().unwrap().phase,
        Phase::Intent
    );
    l.owner
        .conn
        .execute_batch("DROP TRIGGER fail_second")
        .unwrap();
    let status = l
        .owner
        .recover_graph_set_prepare(&l.catalog, false)
        .unwrap();
    assert_eq!(status.members, p.status.members);
    assert_eq!(status.source_transaction, p.status.source_transaction);
    assert!(l.source.latest_tx_id().unwrap() > status.source_transaction);
}

#[test]
fn partial_catalog_epoch_change_and_corrupted_payload_refuse() {
    let mut l = lab();
    let p = plan(&l);
    l.owner.begin_graph_set_prepare(&p).unwrap();
    let mut partial: serde_json::Value = serde_json::from_slice(&l.catalog).unwrap();
    partial["sets"][0]["graphs"] = json!([GRAPHS[0], GRAPHS[1]]);
    assert!(
        l.owner
            .recover_graph_set_prepare(&serde_json::to_vec(&partial).unwrap(), false)
            .is_err()
    );
    assert_eq!(count(&l.owner), 0);
    let epoch = l.owner.log_epoch().unwrap();
    l.owner.mint_log_epoch("test stale plan").unwrap();
    assert!(
        l.owner
            .recover_graph_set_prepare(&l.catalog, false)
            .is_err()
    );
    l.owner
        .conn
        .execute("UPDATE log_epoch SET epoch=?1 WHERE id=1", [epoch])
        .unwrap();
    let mut tampered = p;
    tampered.facts[1].pop();
    l.owner
        .conn
        .execute(
            "UPDATE graph_set_prepare SET document=?1 WHERE id=1",
            [serde_json::to_string(&tampered).unwrap()],
        )
        .unwrap();
    assert!(l.owner.graph_set_prepare_status().is_err());
    assert!(
        l.owner
            .recover_graph_set_prepare(&l.catalog, false)
            .is_err()
    );
    assert_eq!(count(&l.owner), 0);
}

/// The mirror is part of the preparation, in the same transaction, and a file
/// that an older release prepared gets it from a repeated recovery.
#[test]
fn preparation_installs_the_compact_vector_mirror_before_enrollment() {
    let mut l = lab();
    let p = plan(&l);
    l.owner.begin_graph_set_prepare(&p).unwrap();
    assert!(!l.owner.compact_vectors_installed().unwrap());
    let prepared = l
        .owner
        .recover_graph_set_prepare(&l.catalog, false)
        .unwrap();
    assert!(l.owner.compact_vectors_installed().unwrap());
    assert!(!l.source.compact_vectors_installed().unwrap());

    // As an older release left it, with a vector that the backfill must copy.
    l.owner.drop_compact_vectors().unwrap();
    l.owner
        .conn
        .execute(
            "INSERT INTO vectors(entity_id, text, embedding, valid_from) VALUES (1, 'e', x'00', ?1)",
            [AT],
        )
        .unwrap();
    let (facts, head) = (count(&l.owner), l.owner.latest_tx_id().unwrap());
    l.owner
        .preview_graph_set_prepare_recovery(&l.catalog, false)
        .unwrap();
    assert!(!l.owner.compact_vectors_installed().unwrap(), "preview");
    let again = l
        .owner
        .recover_graph_set_prepare(&l.catalog, false)
        .unwrap();
    assert_eq!(again, prepared);
    assert_eq!(l.owner.ensure_compact_vectors().unwrap(), 1);
    assert_eq!(
        (count(&l.owner), l.owner.latest_tx_id().unwrap()),
        (facts, head)
    );
}

fn index_source(store: &Store) {
    while !store.backfill_substring_batch(2).unwrap().complete {}
}

/// Current facts whose text holds `needle`, through the index.
fn found(store: &Store, needle: &str) -> i64 {
    store
        .conn
        .query_row(
            "SELECT count(*) FROM substring_fts WHERE substring_fts MATCH ?1",
            [format!("\"{needle}\"")],
            |r| r.get(0),
        )
        .unwrap()
}

/// Enrollment freezes the schema and a composed read can require the index in
/// every file, so an indexed source gives an indexed owner. Recovery alone
/// must know this: it never opens the source.
#[test]
fn an_indexed_source_gives_an_indexed_owner_even_after_an_interruption() {
    let mut l = lab();
    index_source(&l.source);
    let source = std::fs::read(l.dir.path().join("legacy.db")).unwrap();
    let p = plan(&l);
    assert!(p.source_has_substring_index());
    assert!(l.owner.substring_progress().unwrap().is_none(), "read-only");
    l.owner.begin_graph_set_prepare(&p).unwrap();
    // The sealed journal is what an older release writes and reads.
    let sealed = serde_json::to_value(&p).unwrap();
    assert_eq!(sealed.as_object().unwrap().len(), 3, "{sealed}");

    // Process death after the intent, then a failed import.
    drop(l.owner);
    l.owner = Store::open(l.dir.path().join("owner.db").to_str().unwrap()).unwrap();
    l.owner
        .conn
        .execute_batch(
            "CREATE TRIGGER fail_second BEFORE INSERT ON events
        WHEN NEW.type='graph.created' AND NEW.subject='urn:set:b'
        BEGIN SELECT RAISE(ABORT,'injected second-member failure'); END;",
        )
        .unwrap();
    assert!(
        l.owner
            .recover_graph_set_prepare(&l.catalog, false)
            .is_err()
    );
    l.owner
        .conn
        .execute_batch("DROP TRIGGER fail_second")
        .unwrap();
    let prepared = l
        .owner
        .recover_graph_set_prepare(&l.catalog, false)
        .unwrap();
    assert!(l.owner.substring_index_ready().unwrap());
    assert_eq!(found(&l.owner, "hello@en"), 3);

    // Later writes and retractions keep it complete.
    write(
        &mut l.owner,
        GRAPHS[0],
        None,
        "urn:set:later",
        Value::Str("Later text".into()),
    );
    assert_eq!(found(&l.owner, "later text"), 1);
    l.owner
        .conn
        .execute(
            "DELETE FROM facts WHERE rowid=(SELECT max(rowid) FROM facts)",
            [],
        )
        .unwrap();
    assert_eq!(found(&l.owner, "later text"), 0);

    // A repeated recovery finishes an index that is there but incomplete.
    l.owner.drop_substring_index().unwrap();
    assert!(!l.owner.backfill_substring_batch(1).unwrap().complete);
    let again = l
        .owner
        .recover_graph_set_prepare(&l.catalog, false)
        .unwrap();
    assert_eq!(again, prepared);
    assert!(l.owner.substring_index_ready().unwrap());
    assert_eq!(found(&l.owner, "hello@en"), 3);
    assert_eq!(
        std::fs::read(l.dir.path().join("legacy.db")).unwrap(),
        source
    );
}

#[test]
fn a_source_without_a_complete_index_gives_an_owner_without_it() {
    for partial in [false, true] {
        let mut l = lab();
        if partial {
            assert!(!l.source.backfill_substring_batch(1).unwrap().complete);
        }
        let p = plan(&l);
        assert!(!p.source_has_substring_index());
        l.owner.begin_graph_set_prepare(&p).unwrap();
        for _ in 0..2 {
            l.owner
                .recover_graph_set_prepare(&l.catalog, false)
                .unwrap();
            assert!(l.owner.substring_progress().unwrap().is_none());
        }
    }
}

#[test]
fn abort_is_terminal_and_enrollment_is_an_offline_recovery_barrier() {
    for complete in [false, true] {
        let mut l = lab();
        let p = plan(&l);
        l.owner.begin_graph_set_prepare(&p).unwrap();
        if complete {
            l.owner
                .recover_graph_set_prepare(&l.catalog, false)
                .unwrap();
        }
        let facts = count(&l.owner);
        assert_eq!(
            l.owner
                .recover_graph_set_prepare(&l.catalog, true)
                .unwrap()
                .phase,
            Phase::Abandoned
        );
        assert_eq!(
            count(&l.owner),
            facts,
            "abort retains files and copied data"
        );
        assert!(
            l.owner
                .recover_graph_set_prepare(&l.catalog, false)
                .is_err()
        );
    }
    let mut l = lab();
    l.owner.begin_graph_set_prepare(&plan(&lab())).unwrap_err(); // Different physical file.
    let p = plan(&l);
    l.owner.begin_graph_set_prepare(&p).unwrap();
    l.owner
        .conn
        .execute_batch("CREATE TABLE ownership_handoff_enrollment(dummy)")
        .unwrap();
    for abort in [false, true] {
        assert!(
            l.owner
                .recover_graph_set_prepare(&l.catalog, abort)
                .is_err()
        );
    }
    assert_eq!(count(&l.owner), 0);
    assert_eq!(l.source.export_routed_graph(GRAPHS[0]).unwrap().len(), 3);
}

#[test]
fn competing_writer_nested_transaction_and_partial_journal_refuse() {
    let mut l = lab();
    let p = plan(&l);
    let path = l.dir.path().join("owner.db");
    let other = Store::open(path.to_str().unwrap()).unwrap();
    assert!(l.owner.begin_graph_set_prepare(&p).is_err());
    assert!(l.owner.graph_set_prepare_status().unwrap().is_none());
    drop(other);
    drop(l.owner);
    l.owner = Store::open(path.to_str().unwrap()).unwrap();
    l.owner
        .conn
        .execute_batch("SAVEPOINT outer_caller")
        .unwrap();
    assert!(l.owner.begin_graph_set_prepare(&p).is_err());
    l.owner
        .conn
        .execute_batch("ROLLBACK TO outer_caller; RELEASE outer_caller")
        .unwrap();
    l.owner.begin_graph_set_prepare(&p).unwrap();
    let mut partial = p;
    partial.status.members.pop();
    partial.facts.pop();
    l.owner
        .conn
        .execute(
            "UPDATE graph_set_prepare SET document=?1 WHERE id=1",
            [serde_json::to_string(&partial).unwrap()],
        )
        .unwrap();
    assert!(l.owner.graph_set_prepare_status().is_err());
    assert!(
        l.owner
            .recover_graph_set_prepare(&l.catalog, false)
            .is_err()
    );
    assert_eq!(count(&l.owner), 0);
}

#[test]
fn typed_values_and_overlapping_producer_claims_keep_the_same_multiset() {
    let mut l = lab();
    let values = [
        Value::Str("001@en".into()),
        Value::Bytes(vec![0, 255]),
        Value::Int(i64::MIN),
        Value::Float(-0.0),
        Value::Bool(true),
        Value::Triple(Box::new(
            crate::rdf_triple::TripleValue::new(
                "urn:triple:s".into(),
                "urn:triple:p".into(),
                crate::rdf_triple::TripleObject::Iri {
                    iri: "urn:triple:o".into(),
                },
            )
            .unwrap(),
        )),
    ];
    for (i, value) in values.into_iter().enumerate() {
        write(
            &mut l.source,
            GRAPHS[0],
            None,
            &format!("urn:typed:{i}"),
            value,
        );
    }
    for source in ["snapshot:alpha", "snapshot:beta"] {
        write(
            &mut l.source,
            GRAPHS[0],
            Some(source),
            "urn:overlap",
            Value::Str("same".into()),
        );
    }
    let p = plan(&l);
    l.owner.begin_graph_set_prepare(&p).unwrap();
    let status = l
        .owner
        .recover_graph_set_prepare(&l.catalog, false)
        .unwrap();
    for m in status.members {
        assert_eq!(
            graph_multiset_sha256(&m.graph, &l.owner.export_routed_graph(&m.graph).unwrap()),
            graph_multiset_sha256(&m.graph, &l.source.export_routed_graph(&m.graph).unwrap())
        );
    }
}

#[test]
fn pins_and_completed_equality_are_reverified() {
    let mut l = lab();
    let mut wrong: serde_json::Value = serde_json::from_slice(&l.catalog).unwrap();
    wrong["sets"][0]["owner"]["log_epoch"] = json!("stale-epoch");
    assert!(
        l.owner
            .plan_graph_set_prepare(&l.source, &serde_json::to_vec(&wrong).unwrap(), GRAPHS[0])
            .is_err()
    );
    let p = plan(&l);
    l.owner.begin_graph_set_prepare(&p).unwrap();
    l.owner
        .recover_graph_set_prepare(&l.catalog, false)
        .unwrap();
    write(
        &mut l.owner,
        GRAPHS[0],
        None,
        "urn:set:unexpected",
        Value::Int(1),
    );
    assert!(l.owner.graph_set_prepare_status().is_err());
    assert!(
        l.owner
            .recover_graph_set_prepare(&l.catalog, false)
            .is_err()
    );
}

#[test]
fn declared_absent_member_is_sealed_empty_and_verified() {
    let mut l = lab_with_empty(true);
    let p = plan(&l);
    let empty = &p.status.members[2];
    assert_eq!(empty.state, MemberState::Empty);
    assert_eq!(empty.count, 0);
    assert_eq!(
        p.status.source_transaction,
        l.source.latest_tx_id().unwrap()
    );
    l.owner.begin_graph_set_prepare(&p).unwrap();
    let status = l
        .owner
        .recover_graph_set_prepare(&l.catalog, false)
        .unwrap();
    assert_eq!(status.members[2], *empty);
    assert_eq!(l.owner.graph_set_prepare_status().unwrap(), Some(status));
    assert!(l.owner.committed_graph_id(GRAPHS[2]).unwrap().is_some());
    assert!(
        l.owner
            .plan_graph_set_prepare(&l.source, &l.catalog, "urn:undeclared")
            .is_err()
    );
}

#[test]
fn unreadable_source_is_never_sealed_empty() {
    let l = lab_with_empty(true);
    l.source
        .conn
        .execute_batch("ALTER TABLE facts RENAME TO unreadable_facts")
        .unwrap();
    assert!(
        l.owner
            .plan_graph_set_prepare(&l.source, &l.catalog, GRAPHS[2])
            .is_err()
    );
    assert!(l.owner.graph_set_prepare_status().unwrap().is_none());
}

#[test]
fn registered_zero_fact_member_is_empty_and_staging_member_refuses() {
    let l = lab_with_empty(true);
    let g = l.source.graph_create(GRAPHS[2]).unwrap();
    let p = plan(&l);
    assert_eq!(p.status.members[2].state, MemberState::Empty);
    l.source
        .conn
        .execute("UPDATE graphs SET class='overlay' WHERE g=?1", [g])
        .unwrap();
    assert!(
        l.owner
            .plan_graph_set_prepare(&l.source, &l.catalog, GRAPHS[0])
            .is_err()
    );
}

#[test]
fn copied_state_preserves_existing_journal_serialization() {
    let l = lab();
    let p = plan(&l);
    let value = serde_json::to_value(p.status()).unwrap();
    assert!(value["members"][0].get("state").is_none());
    let decoded: Status = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, *p.status());
}

#[test]
fn paged_journal_roundtrip_rollback_and_corruption() {
    let l = lab();
    let p = plan(&l);
    let original = serde_json::to_vec(&p).unwrap();
    // Rollback an interrupted page write: neither manifest nor pages survive.
    l.owner
        .conn
        .execute_batch("SAVEPOINT interrupted_pages")
        .unwrap();
    assert!(l.owner.write_prepare_chunks_bounded(&p, 128, 256).is_err());
    l.owner
        .conn
        .execute_batch("ROLLBACK TO interrupted_pages; RELEASE interrupted_pages")
        .unwrap();
    assert!(l.owner.graph_set_prepare_status().unwrap().is_none());
    l.owner.conn.execute_batch("SAVEPOINT pages").unwrap();
    l.owner
        .write_prepare_chunks_bounded(&p, 128, 1_000_000)
        .unwrap();
    l.owner.conn.execute_batch("RELEASE pages").unwrap();
    assert_eq!(
        serde_json::to_vec(&l.owner.read_prepare().unwrap().unwrap()).unwrap(),
        original
    );
    for damage in [
        "DELETE FROM graph_set_prepare_chunks WHERE id=1",
        "INSERT INTO graph_set_prepare_chunks VALUES(999999, x'00')",
        "UPDATE graph_set_prepare_chunks SET payload=zeroblob(129) WHERE id=0",
        "UPDATE graph_set_prepare_chunks SET id=-1 WHERE id=0",
        "UPDATE graph_set_prepare SET document=json_set(document, '$.sha256', 'wrong')",
    ] {
        l.owner.conn.execute_batch("SAVEPOINT damage").unwrap();
        l.owner.conn.execute_batch(damage).unwrap();
        assert!(l.owner.graph_set_prepare_status().is_err(), "{damage}");
        l.owner
            .conn
            .execute_batch("ROLLBACK TO damage; RELEASE damage")
            .unwrap();
    }
    // Reopen after durable intent without contacting the source.
    let Lab {
        dir,
        source,
        owner,
        catalog,
    } = l;
    drop(source);
    drop(owner);
    let mut owner = Store::open(dir.path().join("owner.db").to_str().unwrap()).unwrap();
    let status = owner.recover_graph_set_prepare(&catalog, false).unwrap();
    assert_eq!(status.phase, Phase::AwaitingAdmission);
    owner
        .conn
        .execute(
            "UPDATE graph_set_prepare_chunks SET payload=zeroblob(length(payload)) WHERE id=0",
            [],
        )
        .unwrap();
    assert!(owner.graph_set_prepare_status().is_err());
    assert!(owner.recover_graph_set_prepare(&catalog, false).is_err());
}

/// The streamed check accepts and refuses exactly what the full one does.
#[test]
fn streamed_check_equals_the_full_check() {
    type Damage = fn(&mut Plan);
    let damages: [(&str, Damage); 12] = [
        ("none", |_| ()),
        ("lost fact", |p| drop(p.facts[1].pop())),
        ("changed fact", |p| p.facts[0][0].subject.push('x')),
        ("changed source", |p| p.facts[0][0].source = None),
        ("moved fact", |p| {
            let fact = p.facts[0].pop().unwrap();
            p.facts[1].push(fact);
        }),
        ("lost member", |p| drop(p.facts.pop())),
        ("extra member", |p| p.facts.push(Vec::new())),
        ("unsorted members", |p| {
            p.status.members.swap(0, 1);
            p.facts.swap(0, 1);
        }),
        ("claimed empty", |p| {
            p.status.members[0].state = MemberState::Empty;
        }),
        ("other catalog", |p| p.catalog.push(b' ')),
        ("other destination", |p| p.status.destination.inode += 1),
        ("local reference", |p| {
            p.facts[0][0].object = Err(Value::Ref(1).to_bytes());
        }),
    ];
    for (name, damage) in damages {
        let l = lab();
        let mut p = plan(&l);
        damage(&mut p);
        for paged in [true, false] {
            if paged {
                l.owner
                    .write_prepare_chunks_bounded(&p, 128, 1_000_000)
                    .unwrap();
            } else {
                l.owner
                    .conn
                    .execute_batch("DROP TABLE graph_set_prepare_chunks")
                    .unwrap();
                l.owner
                    .conn
                    .execute(
                        "UPDATE graph_set_prepare SET document=?1",
                        [serde_json::to_string(&p).unwrap()],
                    )
                    .unwrap();
            }
            let full = l.owner.read_prepare().map(|p| p.unwrap().status);
            let streamed = l.owner.read_prepare_status().map(Option::unwrap);
            assert_eq!(full.is_ok(), name == "none", "{name}, paged {paged}");
            assert_eq!(full.ok(), streamed.ok(), "{name}, paged {paged}");
        }
    }
}

#[test]
fn legacy_single_row_journal_still_resumes() {
    let mut l = lab();
    let p = plan(&l);
    l.owner
        .conn
        .execute_batch(
            "CREATE TABLE graph_set_prepare(id INTEGER PRIMARY KEY, document TEXT NOT NULL)",
        )
        .unwrap();
    l.owner
        .conn
        .execute(
            "INSERT INTO graph_set_prepare VALUES(1,?1)",
            [serde_json::to_string(&p).unwrap()],
        )
        .unwrap();
    assert_eq!(l.owner.read_prepare().unwrap().unwrap().status, p.status);
    assert_eq!(
        l.owner
            .recover_graph_set_prepare(&l.catalog, false)
            .unwrap()
            .phase,
        Phase::AwaitingAdmission
    );
}

#[test]
fn scaled_journal_size_and_time() {
    let l = lab();
    let mut p = plan(&l);
    let n = 48_784; // Approximately one percent of the reference claim count.
    p.facts[0] = (0..n)
        .map(|i| Fact {
            source: Some("fixture".into()),
            subject: format!("urn:fixture:{i}"),
            predicate: "urn:fixture:predicate".into(),
            object: Ok(format!("urn:fixture:{}:{i}", "x".repeat(256))),
            valid_from: AT.into(),
        })
        .collect();
    p.status.members[0].count = n;
    p.status.members[0].multiset_sha256 = graph_multiset_sha256(
        GRAPHS[0],
        &p.facts[0]
            .iter()
            .map(Fact::unseal)
            .collect::<Result<Vec<_>>>()
            .unwrap(),
    );
    p.verify().unwrap();
    let sizing_start = std::time::Instant::now();
    let measured = p.journal_size(4 * 1024 * 1024 * 1024).unwrap();
    let sizing_elapsed = sizing_start.elapsed();
    let start = std::time::Instant::now();
    l.owner
        .conn
        .execute_batch("SAVEPOINT scaled_pages")
        .unwrap();
    l.owner
        .write_prepare_chunks_bounded(&p, 1024 * 1024, 4 * 1024 * 1024 * 1024)
        .unwrap();
    l.owner.conn.execute_batch("RELEASE scaled_pages").unwrap();
    let elapsed = start.elapsed();
    let (pages, bytes): (i64, i64) = l
        .owner
        .conn
        .query_row(
            "SELECT count(*), sum(length(payload)) FROM graph_set_prepare_chunks",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(measured, u64::try_from(bytes).unwrap());
    eprintln!("exact sizing: {measured} bytes in {sizing_elapsed:?}");
    let read_start = std::time::Instant::now();
    let roundtrip = l.owner.read_prepare().unwrap().unwrap();
    assert_eq!(roundtrip.status, p.status);
    assert_eq!(
        serde_json::to_vec(&roundtrip).unwrap(),
        serde_json::to_vec(&p).unwrap()
    );
    eprintln!(
        "scaled journal: {} claims, {bytes} bytes, {pages} pages, write {elapsed:?}, read {:?}",
        n + 6,
        read_start.elapsed()
    );
}

#[test]
fn journal_sizing_matches_json_and_refuses_before_writing() {
    let l = lab();
    let mut p = plan(&l);
    p.facts[0][0].subject = "escaped\n\t\r\u{0001}\"\\ and Unicode λ".into();
    p.facts[0][1].source = Some(String::new());
    p.facts[0][2].object = Err(vec![0, 9, 10, 99, 100, 255]);
    let actual = serde_json::to_vec(&p).unwrap().len() as u64;
    assert_eq!(p.journal_size(u64::MAX).unwrap(), actual);
    let start = std::time::Instant::now();
    assert!(
        p.journal_size(256)
            .unwrap_err()
            .to_string()
            .contains("measured at least")
    );
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
    assert!(l.owner.graph_set_prepare_status().unwrap().is_none());
}

#[test]
fn source_size_floor_precedes_export_and_never_exceeds_exact_json() {
    let l = lab();
    let actual = serde_json::to_vec(&plan(&l)).unwrap().len() as u64;
    let floor = l
        .source
        .prepare_source_size_floor(&GRAPHS, u64::MAX)
        .unwrap();
    assert!(floor > 0 && floor < actual);
    let start = std::time::Instant::now();
    assert!(
        l.source
            .prepare_source_size_floor(&GRAPHS, 1)
            .unwrap_err()
            .to_string()
            .contains("measured at least")
    );
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
    assert!(l.owner.graph_set_prepare_status().unwrap().is_none());
}

#[test]
fn source_preflight_counts_literal_expansion_before_export() {
    let mut l = lab();
    write(
        &mut l.source,
        GRAPHS[0],
        None,
        "urn:large",
        Value::Str("z".repeat(3000)),
    );
    let actual = plan(&l);
    let payload = serde_json::to_vec(&actual.facts).unwrap().len() as u64;
    assert_eq!(
        l.source
            .prepare_source_size_floor(&GRAPHS, u64::MAX)
            .unwrap(),
        payload
    );
    let start = std::time::Instant::now();
    assert!(l.source.prepare_source_size_floor(&GRAPHS, 7000).is_err());
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
    assert!(l.owner.graph_set_prepare_status().unwrap().is_none());
}

/// What the index adds to a preparation, on a board-like synthetic source of
/// 200,000 facts with 65 bytes of text for each fact on average:
/// `cargo test --release --no-default-features --lib substring_index_cost --
/// --ignored --nocapture`.
#[test]
#[ignore = "measurement"]
fn substring_index_cost() {
    const FACTS: u64 = 200_000;
    // A fixed generator over 20,000 made-up words.
    let mut state = 7u64;
    let mut word = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        let mut n = (state >> 33) % 20_000;
        n = n * n / 20_000; // Some words are frequent.
        let mut word = String::new();
        for _ in 0..3 {
            word.push(char::from(b"bcdfghklmnprstvz"[(n % 16) as usize]));
            word.push(char::from(b"aeiou"[(n / 16 % 5) as usize]));
            n = n.wrapping_mul(2_654_435_761) >> 7;
        }
        word
    };
    let mut l = lab();
    let (mut bytes, mut datums) = (0, Vec::new());
    for i in 0..FACTS {
        let length = [0, 1, 10, 28][(i % 4) as usize];
        let text = (0..length).map(|_| word()).collect::<Vec<_>>().join(" ");
        bytes += text.len();
        datums.push(Datum {
            entity: l.source.intern(&format!("urn:item:{}", i / 8)).unwrap(),
            attribute: l.source.intern(&format!("urn:field:{}", i % 8)).unwrap(),
            value: if length == 0 {
                Value::Ref(l.source.intern(&format!("urn:item:{}", i / 16)).unwrap())
            } else {
                Value::Str(text)
            },
            valid_from: AT.into(),
            valid_to: None,
            op: Op::Assert,
        });
    }
    let g = l.source.committed_graph_id(GRAPHS[0]).unwrap().unwrap();
    for part in datums.chunks(5_000) {
        l.source
            .transact_to_graph(part, AT, None, Some("snapshot:one"), g)
            .unwrap();
    }
    let size = |s: &Store| -> i64 {
        s.conn
            .query_row(
                "SELECT page_count * page_size FROM pragma_page_count, pragma_page_size",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    let path = l.dir.path().join("owner.db");
    for index in [false, true] {
        if index {
            while !l.source.backfill_substring_batch(10_000).unwrap().complete {}
        }
        let fresh = lab_owner(&path, &mut l);
        let start = std::time::Instant::now();
        let p = plan(&l);
        let planned = start.elapsed();
        l.owner.begin_graph_set_prepare(&p).unwrap();
        let start = std::time::Instant::now();
        l.owner
            .recover_graph_set_prepare(&l.catalog, false)
            .unwrap();
        let recovered = start.elapsed();
        assert_eq!(l.owner.substring_index_ready().unwrap(), index);
        let file = size(&l.owner);
        let wal = std::fs::metadata(format!("{}-wal", path.display())).map_or(0, |m| m.len());
        eprintln!(
            "index {index}: {FACTS} facts, {bytes} text bytes, plan {planned:?}, \
             recover {recovered:?}, file {file} (empty {fresh}), wal {wal}"
        );
        if index {
            let start = std::time::Instant::now();
            l.owner.rebuild_substring_index().unwrap();
            eprintln!("index alone: {:?}", start.elapsed());
            // The alternative: triggers during the import, which writes 256
            // rows with each statement in one transaction.
            l.owner.drop_substring_index().unwrap();
            l.owner.conn.execute_batch("VACUUM").unwrap();
            let without = size(&l.owner);
            l.owner.initialize_substring_index().unwrap();
            let start = std::time::Instant::now();
            l.owner.conn.execute_batch("SAVEPOINT import").unwrap();
            for first in (0..=FACTS + 9).step_by(256) {
                l.owner
                    .conn
                    .execute(
                        "UPDATE facts SET op=op WHERE rowid BETWEEN ?1 AND ?1+255",
                        [i64::try_from(first).unwrap()],
                    )
                    .unwrap();
            }
            l.owner.conn.execute_batch("RELEASE import").unwrap();
            eprintln!(
                "triggers over the same rows: {:?}, {} bytes",
                start.elapsed(),
                size(&l.owner) - without
            );
        }
    }
}

/// Replace the owner by a new empty file and pin it in the catalog.
fn lab_owner(path: &std::path::Path, l: &mut Lab) -> i64 {
    l.owner = Store::open_in_memory().unwrap();
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    let path = path.to_str().unwrap();
    drop(Store::open(path).unwrap());
    Store::adopt(path).unwrap();
    l.owner = Store::open(path).unwrap();
    let mut catalog: serde_json::Value = serde_json::from_slice(&l.catalog).unwrap();
    let pin = &mut catalog["sets"][0]["owner"];
    pin["store_id"] = json!(l.owner.store_id().unwrap());
    pin["log_epoch"] = json!(l.owner.log_epoch().unwrap());
    l.catalog = serde_json::to_vec(&catalog).unwrap();
    std::fs::metadata(path).unwrap().len().try_into().unwrap()
}
