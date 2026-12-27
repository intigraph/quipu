use super::*;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};

const SUBJECT: &str = "urn:subject";
const PREDICATE: &str = "urn:status";
const NOW: &str = "2025-01-01T00:00:00Z";

fn fixture() -> (tempfile::TempDir, Store, Store, PredicateGrant) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cas.db");
    let reader = Store::open(path.to_str().unwrap()).unwrap();
    reader.intern(SUBJECT).unwrap();
    // Reach the facts query before the subject has its first type.
    reader.intern(crate::namespace::RDF_TYPE).unwrap();
    let writer = Store::open(path.to_str().unwrap()).unwrap();
    let grant = serde_json::from_value(serde_json::json!({
        "kind": "predicate-cas", "predicate": PREDICATE,
        "subject_classes": ["urn:Allowed"],
        "datatype": "http://www.w3.org/2001/XMLSchema#string"
    }))
    .unwrap();
    (dir, reader, writer, grant)
}

fn eligibility(store: &Store, op: Op) -> Datum {
    Datum {
        entity: store.intern(SUBJECT).unwrap(),
        attribute: store.intern(crate::namespace::RDF_TYPE).unwrap(),
        value: Value::Ref(store.intern("urn:Allowed").unwrap()),
        valid_from: NOW.into(),
        valid_to: None,
        op,
    }
}

fn initialize(store: &mut Store) -> i64 {
    let class = eligibility(store, Op::Assert);
    let value = Datum {
        attribute: store.intern(PREDICATE).unwrap(),
        value: Value::Str("first".into()),
        ..class.clone()
    };
    store.transact(&[class, value], NOW, None, None).unwrap()
}

fn race_first_grant(read: impl FnOnce(&PredicateGrant, &mut Store) -> Result<()>) {
    let (_dir, mut reader, mut writer, grant) = fixture();
    assert_eq!(reader.lookup(PREDICATE).unwrap(), None);
    // SQLite prepares the facts query after the dictionary miss. Commit on
    // the independent WAL connection before that query starts stepping.
    let mut pending = true;
    reader
        .conn
        .authorizer(Some(move |ctx: AuthContext<'_>| {
            if pending
                && matches!(
                    ctx.action,
                    AuthAction::Read {
                        table_name: "facts",
                        ..
                    }
                )
            {
                pending = false;
                initialize(&mut writer);
            }
            Authorization::Allow
        }))
        .unwrap();
    assert!(matches!(
        read(&grant, &mut reader),
        Err(Error::PolicyDenied(_))
    ));
    let (value, _) = grant.current(&reader, SUBJECT, PREDICATE).unwrap().unwrap();
    assert_eq!(value, "first");
}

#[test]
fn current_cannot_observe_eligibility_with_a_stale_predicate_miss() {
    race_first_grant(|grant, store| grant.current(store, SUBJECT, PREDICATE).map(drop));
}

#[test]
fn absent_noop_cannot_succeed_during_first_grant() {
    race_first_grant(|grant, store| {
        grant
            .compare_and_set(store, SUBJECT, PREDICATE, None, None, "urn:actor")
            .map(drop)
    });
}

#[test]
fn revocation_before_write_reservation_denies_replacement() {
    let (_dir, mut reader, mut writer, grant) = fixture();
    let tx = initialize(&mut writer);
    let revoke = eligibility(&writer, Op::Retract);
    // Keep the slot and its assertion transaction identical so that only
    // the eligibility recheck can reject this otherwise valid replacement.
    let mut pending = Some(revoke);
    reader
        .conn
        .authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(
                ctx.action,
                AuthAction::Savepoint {
                    savepoint_name: "quipu_transact",
                    ..
                }
            ) && let Some(revoke) = pending.take()
            {
                writer.transact(&[revoke], NOW, None, None).unwrap();
            }
            Authorization::Allow
        }))
        .unwrap();
    let result = grant.compare_and_set(
        &mut reader,
        SUBJECT,
        PREDICATE,
        Some(tx),
        Some("second"),
        "urn:actor",
    );
    assert!(matches!(result, Err(Error::PolicyDenied(_))), "{result:?}");
    let entity = reader.lookup(SUBJECT).unwrap().unwrap();
    let facts = reader.entity_facts_in_graph(entity, 0).unwrap();
    assert_eq!(facts.len(), 1);
    assert_eq!(
        facts[0].attribute,
        reader.lookup(PREDICATE).unwrap().unwrap()
    );
    assert_eq!(facts[0].value, Value::Str("first".into()));
    assert_eq!(facts[0].tx, tx);
}

#[test]
fn current_preserves_callers_snapshot() {
    let (_dir, reader, mut writer, grant) = fixture();
    let snapshot = reader.conn.unchecked_transaction().unwrap();
    assert_eq!(reader.lookup(PREDICATE).unwrap(), None);
    let tx = initialize(&mut writer);
    assert!(matches!(
        grant.current(&reader, SUBJECT, PREDICATE),
        Err(Error::PolicyDenied(_))
    ));
    snapshot.commit().unwrap();
    assert_eq!(
        grant.current(&reader, SUBJECT, PREDICATE).unwrap(),
        Some(("first".into(), tx))
    );
}

#[test]
fn moved_permissions_recheck_fence_under_reservation() {
    let (_dir, mut reader, mut writer, mut grant) = fixture();
    let graph = writer.graph_create("urn:classes").unwrap();
    let class = eligibility(&writer, Op::Assert);
    writer
        .transact_to_graph(&[class], NOW, None, None, graph)
        .unwrap();
    grant.class_graph = Some("urn:classes".into());
    let mut pending = Some(writer);
    reader
        .conn
        .authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(
                ctx.action,
                AuthAction::Savepoint {
                    savepoint_name: "quipu_transact",
                    ..
                }
            ) && let Some(writer) = pending.take()
            {
                writer.fence_routed_graph("urn:classes", 1, 1).unwrap();
            }
            Authorization::Allow
        }))
        .unwrap();
    let result = grant.compare_and_set(
        &mut reader,
        SUBJECT,
        PREDICATE,
        None,
        Some("second"),
        "urn:actor",
    );
    assert!(
        matches!(&result, Err(Error::GraphMoved { graph, .. }) if graph == "urn:classes"),
        "{result:?}"
    );
    let entity = reader.lookup(SUBJECT).unwrap().unwrap();
    assert!(reader.entity_facts_in_graph(entity, 0).unwrap().is_empty());
}

#[test]
fn moved_permissions_unreadable_fence_only_blocks_named_grants() {
    let (_dir, mut reader, _, mut grant) = fixture();
    let tx = initialize(&mut reader);
    reader
        .conn
        .execute_batch("CREATE TABLE routed_graph_fence (broken TEXT)")
        .unwrap();
    assert_eq!(
        grant.current(&reader, SUBJECT, PREDICATE).unwrap(),
        Some(("first".into(), tx))
    );
    grant.class_graph = Some("urn:classes".into());
    let err = grant.current(&reader, SUBJECT, PREDICATE).unwrap_err();
    assert!(
        err.to_string().contains("cannot read routed graph fence"),
        "{err}"
    );
}
