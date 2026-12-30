use std::collections::BTreeSet;

use quipu::namespace::RDF_TYPE;

use super::*;

const CLASS: &str = "urn:class:Item";

// Read current facts independently of both change-page implementations.
fn snapshot(shared: &SharedStore, class: &Value) -> BTreeSet<String> {
    let store = shared.read();
    let graph = store.registered_graph_id(BOARD).unwrap().unwrap();
    let ty = store.lookup(RDF_TYPE).unwrap().unwrap();
    store
        .current_facts_in_graph(graph)
        .unwrap()
        .into_iter()
        .filter(|f| f.attribute == ty && &f.value == class)
        .map(|f| store.resolve(f.entity).unwrap())
        .collect::<BTreeSet<_>>()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumed_class_members_match_a_fresh_graph_snapshot() {
    const LEAVING: &str = "urn:item:leaving";
    const JOINING: &str = "urn:item:joining";
    const STAYING: &str = "urn:item:staying";

    let shared = shared();
    let hub = Hub::of(&shared);
    let class = Value::Ref(shared.lock().intern(CLASS).unwrap());
    let member = spec(&format!("<{RDF_TYPE}> <{CLASS}>"));
    let saved = tx(
        &shared,
        BOARD,
        &[
            (LEAVING, RDF_TYPE, class.clone(), Op::Assert),
            (STAYING, RDF_TYPE, class.clone(), Op::Assert),
        ],
    );
    let mut subjects = snapshot(&shared, &class);
    assert_eq!(subjects, BTreeSet::from([LEAVING.into(), STAYING.into()]));

    // No lease during the gap. Membership in OTHER must neither reach BOARD
    // nor admit the later status change on the departed subject.
    let exit = tx(
        &shared,
        BOARD,
        &[(LEAVING, RDF_TYPE, class.clone(), Op::Retract)],
    );
    let entry = tx(
        &shared,
        BOARD,
        &[(JOINING, RDF_TYPE, class.clone(), Op::Assert)],
    );
    tx(
        &shared,
        OTHER,
        &[(LEAVING, RDF_TYPE, class.clone(), Op::Assert)],
    );
    tx(&shared, BOARD, &[(LEAVING, STATUS, s("done"), Op::Assert)]);
    settled(&shared, &hub).await;

    let reconnect = |cursor| {
        let _lease = hub.lease_member(member.clone()).unwrap();
        follow(&hub, &shared, cursor, Some(BOARD), None, &member)
    };
    let (pages, catchups) = reconnect(saved);
    assert!(catchups > 0);
    assert_eq!(pages.iter().map(|p| p.0).collect::<Vec<_>>(), [exit, entry]);
    let mut cursor = saved;
    for (next, records) in pages {
        assert_eq!(records.len(), 1);
        let record = &records[0];
        assert_eq!(record["attribute"], RDF_TYPE);
        let subject = record["entity"].as_str().unwrap();
        if next == exit {
            assert_eq!(record["op"], "retract");
            assert_eq!(record["old_value"]["ref"], CLASS);
            assert!(subjects.remove(subject));
        } else {
            assert_eq!(record["op"], "assert");
            assert_eq!(record["value"]["ref"], CLASS);
            assert!(subjects.insert(subject.to_owned()));
        }
        cursor = next;
    }
    assert_eq!(subjects, BTreeSet::from([JOINING.into(), STAYING.into()]));
    assert_eq!(subjects, snapshot(&shared, &class));
    let (replayed, _) = reconnect(cursor);
    assert!(replayed.is_empty(), "unexpected replay: {replayed:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumed_class_members_match_snapshot_after_a_member_rejoins() {
    const RETURNING: &str = "urn:item:returning";
    const NEW: &str = "urn:item:new";
    const UNRELATED: &str = "urn:item:unrelated";

    let shared = shared();
    let hub = Hub::of(&shared);
    let class = Value::Ref(shared.lock().intern(CLASS).unwrap());
    let member = spec(&format!("<{RDF_TYPE}> <{CLASS}>"));
    let change = |graph, subject, op| tx(&shared, graph, &[(subject, RDF_TYPE, class.clone(), op)]);
    let saved = change(BOARD, RETURNING, Op::Assert);
    let mut subjects = snapshot(&shared, &class);
    assert_eq!(subjects, BTreeSet::from([RETURNING.into()]));

    // Keep the lease absent until the hub has seen the entire gap.
    change(BOARD, RETURNING, Op::Retract);
    change(OTHER, UNRELATED, Op::Assert);
    assert!(snapshot(&shared, &class).is_empty());
    change(BOARD, RETURNING, Op::Assert);
    // A net addition makes a missed catch-up observable even if the
    // returning member's two changes coalesce.
    change(BOARD, NEW, Op::Assert);
    change(OTHER, UNRELATED, Op::Retract);
    settled(&shared, &hub).await;

    let _lease = hub.lease_member(member.clone()).unwrap();
    let (pages, catchups) = follow(&hub, &shared, saved, Some(BOARD), None, &member);
    assert!(catchups > 0);
    for (_, records) in pages {
        for record in records {
            let subject = record["entity"].as_str().unwrap();
            assert!(matches!(subject, RETURNING | NEW), "out of scope: {record}");
            assert_eq!(record["attribute"], RDF_TYPE);
            match record["op"].as_str() {
                Some("assert") => {
                    assert_eq!(record["value"]["ref"], CLASS);
                    subjects.insert(subject.to_owned());
                }
                Some("retract") => {
                    assert_eq!(record["old_value"]["ref"], CLASS);
                    subjects.remove(subject);
                }
                _ => panic!("unexpected membership change: {record}"),
            }
        }
    }
    assert_eq!(subjects, BTreeSet::from([RETURNING.into(), NEW.into()]));
    assert_eq!(subjects, snapshot(&shared, &class));
}
