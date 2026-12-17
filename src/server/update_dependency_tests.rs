//! Declared mutation membership must preserve dependency authorization.
use super::*;
use quipu::writer_scope::{WriteGrant, WriteOperation};

fn grant(f: &Fx, graph: &str) {
    let Ok(Route::Owner(owner, members)) =
        super::super::route(Some(&f.router), &format!("{BASE}{CREATE}"))
    else {
        panic!("tracker owner")
    };
    owner
        .update(&members, |store| {
            store.writer_grant_apply(&WriteGrant {
                version: 1,
                id: graph.into(),
                principal: "urn:crew:dependency".into(),
                credential_id: "dependency".into(),
                instance: store.writer_graph_instance(graph)?,
                operations: BTreeSet::from([WriteOperation::Update]),
                valid_from: 0,
                valid_until: i64::MAX as u64,
                revision: 1,
                revoked: false,
                mint_scope: None,
                cas_scope: None,
                append_scope: None,
            })
        })
        .unwrap();
}

fn scoped(f: &Fx, text: &str, id: char) -> Result<Dispatched, AppError> {
    let mut identity = who("dependency").unwrap();
    identity.auth_class = "scoped_named_bearer".into();
    with_identity(Some(identity), || {
        dispatch_with_membership(
            Some(&f.router),
            &f.legacy,
            &format!("{BASE}{text}"),
            &seeds(),
            "test",
            Some(&wid(id)),
            Some(&BTreeSet::from([P.to_string()])),
        )
    })
}

#[test]
fn declared_membership_cannot_copy_an_ungranted_dependency() {
    let f = fx();
    report(run(Some(&f.router), &f.legacy, CREATE));
    grant(&f, P);
    // Prove the credential really has a valid P grant, rather than merely
    // testing a bearer that cannot write anything.
    report(
        scoped(
            &f,
            &format!("INSERT DATA {{ GRAPH <{P}> {{ <urn:allowed> <urn:ok> 1 }} }}"),
            'a',
        )
        .unwrap(),
    );
    let copy = format!(
        "INSERT {{ GRAPH <{P}> {{ ?s <urn:copied> ?v }} }} \
         WHERE {{ GRAPH <{PROV}> {{ ?s <urn:of> ?v }} }}"
    );
    let before = head(&f.root, "tracker.db");
    let admitted = ledger_rows(&f.root);
    assert!(
        scoped(&f, &copy, 'b').is_err(),
        "ungranted WHERE dependency must refuse"
    );
    assert_eq!(head(&f.root, "tracker.db"), before, "no data committed");
    assert_eq!(ledger_rows(&f.root), admitted, "no admission consumed");
    assert!(!holds(&f.root, "tracker.db", P, "urn:w1", "urn:copied"));
    // The same copy works once the dependency is authorized too, while the
    // declared mutation set still contains only P.
    grant(&f, PROV);
    let receipt = report(scoped(&f, &copy, 'b').unwrap());
    assert_eq!(receipt["owner"]["write_authorized"], serde_json::json!([P]));
    assert!(holds(&f.root, "tracker.db", P, "urn:w1", "urn:copied"));
}

#[test]
fn unauthorized_updates_cannot_reserve_ids_from_another_writer() {
    let f = fx();
    let text = format!("INSERT DATA {{ GRAPH <{P}> {{ <urn:allowed> <urn:ok> 1 }} }}");
    for id in ['a', 'b', 'c'] {
        assert!(scoped(&f, &text, id).is_err());
    }
    assert_eq!(ledger_rows(&f.root).unwrap_or(0), 0);
    // A different writer can still use an ID the unauthorized caller tried.
    report(durable(&f, "authorized", Some(&wid('a')), &text));
    assert_eq!(ledger_rows(&f.root), Some(1));
    assert!(holds(&f.root, "tracker.db", P, "urn:allowed", "urn:ok"));
}

#[test]
fn scoped_cas_checks_revision_in_the_routed_owner_only() {
    use quipu::writer_scope::cas::{CasScope, Request};

    let f = fx();
    report(run(Some(&f.router), &f.legacy, CREATE));
    grant(&f, P);
    let legacy = head(&f.root, "legacy.db");
    let Ok(Route::Owner(owner, _)) =
        super::super::route(Some(&f.router), &format!("{BASE}{CREATE}"))
    else {
        panic!("expected a routed graph");
    };
    let policy = CasScope {
        subject_prefix: "urn:".into(),
        predicates: BTreeSet::from(["urn:detail".into()]),
        revision_predicate: "urn:rev".into(),
        modified_predicate: "urn:modified".into(),
    };
    let attempt = |revision| {
        let mut identity = who("dependency").unwrap();
        identity.auth_class = "scoped_named_bearer".into();
        let request: Request = serde_json::from_value(serde_json::json!({
            "graph":P, "subject":"urn:i", "expected_revision":revision,
            "absent_subject":"urn:i/1",
            "additions":[{"subject":"urn:i/1","predicate":"urn:detail","value":{"iri":"urn:i"}}]
        }))
        .unwrap();
        with_identity(Some(identity), || {
            owner.compare_and_append(&request, Some(&policy))
        })
    };
    let before = head(&f.root, "tracker.db");
    assert!(matches!(
        attempt(0),
        Err(quipu::Error::ConditionalWriteConflict)
    ));
    assert_eq!(head(&f.root, "tracker.db"), before);
    assert_eq!(attempt(1).unwrap().revision, 2);
    assert!(holds(&f.root, "tracker.db", P, "urn:i/1", "urn:detail"));
    assert_eq!(head(&f.root, "legacy.db"), legacy);
}
