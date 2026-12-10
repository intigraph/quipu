use super::*;
use crate::attest_gateway::{Grant, proposal_digest};
use crate::transaction_auth::Identity;
fn with_identity<T>(identity: Option<Identity>, work: impl FnOnce() -> Result<T>) -> Result<T> {
    let context = identity
        .as_ref()
        .filter(|i| i.auth_class == "attest_gateway")
        .map(|i| {
            crate::attest_gateway::Context::authenticated(crate::crew_credentials::CrewPrincipal {
                iri: i.principal.clone(),
                credential_id: i.credential_id.clone().unwrap(),
            })
        });
    crate::transaction_auth::with_identity(identity, || match context {
        Some(c) => c.run(work),
        None => work(),
    })
}

fn identity() -> Identity {
    Identity {
        principal: "urn:test:gateway".into(),
        credential_id: Some("gateway-v1".into()),
        auth_class: "attest_gateway".into(),
        attestation: Default::default(),
    }
}

fn grant(store: &Store, proposal: &Proposal) -> Grant {
    let time = crate::time::epoch_secs();
    Grant {
        version: 1,
        id: "gateway-proof".into(),
        revision: 1,
        principal: identity().principal,
        credential_id: "gateway-v1".into(),
        signer: proposal.signer.clone(),
        pattern: None,
        proposal_sha256: proposal_digest(proposal).unwrap(),
        answer: store.writer_graph_instance(OUT).unwrap(),
        context: vec![store.writer_graph_instance(SIDE).unwrap()],
        valid_from: time,
        valid_until: time + 300,
        revoked: false,
    }
}

#[test]
fn gateway_native_crypto_forgery_and_replay_remain_enforced() {
    let auth = Authenticator::es256();
    let wrong = Authenticator::es256();
    let mut store = ready(&auth);
    let proposal = proposal("exact-first-choice");
    store
        .attest_gateway_grant_apply(&grant(&store, &proposal), Some(&proposal))
        .unwrap();
    let challenge = with_identity(Some(identity()), || store.attest_challenge(&proposal)).unwrap();
    let before = footprint(&store);
    // Possession of the gateway identity cannot replace the enrolled key.
    assert!(
        with_identity(Some(identity()), || store.attest_commit(
            &challenge.nonce,
            &sign(&wrong, &challenge, 1).as_assertion()
        ))
        .is_err()
    );
    assert_eq!(footprint(&store), before);
    let assertion = sign(&auth, &challenge, 1);
    with_identity(Some(identity()), || {
        store.attest_commit(&challenge.nonce, &assertion.as_assertion())
    })
    .unwrap();
    assert!(store.attest_verify_receipt(&challenge.nonce).unwrap());
    let landed = footprint(&store);
    assert_eq!(landed.0, 1);
    assert_eq!(landed.1, 1);
    assert!(
        with_identity(Some(identity()), || store
            .attest_commit(&challenge.nonce, &assertion.as_assertion()))
        .is_err()
    );
    assert_eq!(footprint(&store), landed);
}

#[test]
fn gateway_revocation_between_challenge_and_commit_is_atomic() {
    let auth = Authenticator::es256();
    let mut store = ready(&auth);
    let proposal = proposal("exact-first-choice");
    let mut g = grant(&store, &proposal);
    store
        .attest_gateway_grant_apply(&g, Some(&proposal))
        .unwrap();
    assert!(
        store
            .attest_gateway_grant_apply(&g, Some(&proposal))
            .is_err()
    );
    let challenge = with_identity(Some(identity()), || store.attest_challenge(&proposal)).unwrap();
    g.revision += 1;
    g.revoked = true;
    store.attest_gateway_grant_apply(&g, None).unwrap();
    let before = footprint(&store);
    assert!(
        with_identity(Some(identity()), || store.attest_commit(
            &challenge.nonce,
            &sign(&auth, &challenge, 1).as_assertion()
        ))
        .is_err()
    );
    assert_eq!(footprint(&store), before);
    assert!(store.attest_receipt(&challenge.nonce).unwrap().is_none());
}

#[test]
fn gateway_foreign_proposal_and_operator_enrollment_refused_before_nonce() {
    let auth = Authenticator::es256();
    let mut store = ready(&auth);
    let original = proposal("exact-first-choice");
    let g = grant(&store, &original);
    assert!(
        with_identity(Some(identity()), || store
            .attest_gateway_grant_apply(&g, Some(&original)))
        .is_err()
    );
    store
        .attest_gateway_grant_apply(&g, Some(&original))
        .unwrap();
    let before: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM attest_challenges", [], |r| r.get(0))
        .unwrap();
    assert!(
        with_identity(Some(identity()), || store
            .attest_challenge(&proposal("substituted")))
        .is_err()
    );
    let after: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM attest_challenges", [], |r| r.get(0))
        .unwrap();
    assert_eq!(before, after);
    assert_eq!(footprint(&store).0, 0);
}

fn pattern_fixture(auth: &Authenticator) -> (Store, Grant, Vec<Proposal>) {
    let vector: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/vectors/attest-gateway-pattern-v1.json"
    ))
    .unwrap();
    let pattern: crate::attest_gateway::pattern::Pattern =
        serde_json::from_value(vector["pattern"].clone()).unwrap();
    let proposals: Vec<Proposal> = serde_json::from_value(vector["cases"].clone()).unwrap();
    let mut store = Store::open_in_memory_test_ns().unwrap();
    let mut signer = signer(auth);
    signer.graphs = vec![proposals[0].graph.clone()];
    for e in proposals[0]
        .expect
        .iter()
        .chain([&pattern.request.manifest])
    {
        store.graph_create(&e.graph).unwrap();
        if let Some(value) = &e.o {
            let value = match value {
                TypedValue::Int(i) => Value::Int(*i),
                TypedValue::Str(s) => Value::Str(s.clone()),
                TypedValue::Iri(i) => Value::Ref(store.intern(i).unwrap()),
            };
            set(&mut store, &e.graph, &e.s, &e.p, None, value);
        }
    }
    store.attest_protect_graph(&proposals[0].graph).unwrap();
    store.attest_enroll_signer(&signer).unwrap();
    store.attest_set_enabled(true).unwrap();
    let mut context: Vec<_> = proposals[0]
        .expect
        .iter()
        .filter(|e| e.graph != proposals[0].graph)
        .map(|e| e.graph.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|g| store.writer_graph_instance(&g).unwrap())
        .collect();
    context.sort_by(|a, b| a.graph.cmp(&b.graph));
    let time = crate::time::epoch_secs();
    let grant = Grant {
        version: 1,
        id: "pattern-one-shot".into(),
        revision: 1,
        principal: identity().principal,
        credential_id: "gateway-v1".into(),
        signer: signer.id,
        proposal_sha256: pattern.digest().unwrap(),
        pattern: Some(pattern),
        answer: store.writer_graph_instance(&proposals[0].graph).unwrap(),
        context,
        valid_from: time,
        valid_until: time + 300,
        revoked: false,
    };
    store
        .attest_gateway_grant_apply(&grant, Some(&proposals[0]))
        .unwrap();
    (store, grant, proposals)
}

#[test]
fn gateway_pattern_reserves_once_and_preserves_full_receipt() {
    let auth = Authenticator::es256();
    let wrong = Authenticator::es256();
    let (mut store, _, proposals) = pattern_fixture(&auth);
    let challenge =
        with_identity(Some(identity()), || store.attest_challenge(&proposals[0])).unwrap();
    assert_eq!(challenge.proposal, proposals[0]);
    let count: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM attest_challenges", [], |r| r.get(0))
        .unwrap();
    assert!(with_identity(Some(identity()), || store.attest_challenge(&proposals[1])).is_err());
    assert_eq!(
        count,
        store
            .conn
            .query_row("SELECT COUNT(*) FROM attest_challenges", [], |r| r
                .get::<_, i64>(0))
            .unwrap()
    );
    assert!(
        with_identity(Some(identity()), || store.attest_commit(
            &challenge.nonce,
            &sign(&wrong, &challenge, 1).as_assertion()
        ))
        .is_err()
    );
    assert!(store.attest_receipt(&challenge.nonce).unwrap().is_none());
    with_identity(Some(identity()), || {
        store.attest_commit(&challenge.nonce, &sign(&auth, &challenge, 1).as_assertion())
    })
    .unwrap();
    let (receipt, tx) = store.attest_receipt(&challenge.nonce).unwrap().unwrap();
    assert!(tx.is_some());
    assert_eq!(receipt.challenge.proposal, proposals[0]);
    assert!(store.attest_verify_receipt(&challenge.nonce).unwrap());
    assert!(with_identity(Some(identity()), || store.attest_challenge(&proposals[3])).is_err());
}

#[test]
fn gateway_pattern_live_manifest_change_at_same_revision_refuses() {
    let auth = Authenticator::es256();
    let (mut store, grant, proposals) = pattern_fixture(&auth);
    let challenge =
        with_identity(Some(identity()), || store.attest_challenge(&proposals[0])).unwrap();
    let manifest = &grant.pattern.as_ref().unwrap().request.manifest;
    let Some(TypedValue::Str(raw)) = &manifest.o else {
        unreachable!()
    };
    set(
        &mut store,
        &manifest.graph,
        &manifest.s,
        &manifest.p,
        Some(Value::Str(raw.clone())),
        Value::Str(raw.replace("yes", "foreign")),
    );
    assert!(
        with_identity(Some(identity()), || store.attest_commit(
            &challenge.nonce,
            &sign(&auth, &challenge, 1).as_assertion()
        ))
        .is_err()
    );
    assert!(store.attest_receipt(&challenge.nonce).unwrap().is_none());
    let consumed: i64 = store
        .conn
        .query_row(
            "SELECT consumed FROM attest_challenges WHERE nonce=?1",
            [challenge.nonce],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(consumed, 0);
}

#[test]
fn gateway_lost_context_and_worker_reuse_never_fall_through() {
    let auth = Authenticator::es256();
    let (mut store, _, proposals) = pattern_fixture(&auth);
    assert!(
        crate::transaction_auth::with_identity(Some(identity()), || store
            .attest_challenge(&proposals[0]))
        .is_err()
    );
    let context =
        crate::attest_gateway::Context::authenticated(crate::crew_credentials::CrewPrincipal {
            iri: identity().principal,
            credential_id: "gateway-v1".into(),
        });
    let result = std::panic::catch_unwind(|| {
        let _: Result<()> = crate::transaction_auth::with_identity(Some(identity()), || {
            context.run(|| panic!("fixture panic"))
        });
    });
    assert!(result.is_err());
    assert!(crate::transaction_auth::current_identity().is_none());
    assert!(crate::attest_gateway::carrier::current().unwrap().is_none());
    assert!(
        context
            .run(|| store.attest_challenge(&proposals[0]))
            .is_err()
    );
    assert!(with_identity(Some(identity()), || store.attest_challenge(&proposals[0])).is_ok());
}

#[path = "gateway_races.rs"]
mod races;

#[path = "gateway_requests.rs"]
mod requests;
