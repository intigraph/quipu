use super::*;
use crate::crew_credentials::CrewPrincipal;
use serde_json::json;

fn fixture() -> (
    Grant,
    CrewPrincipal,
    Proposal,
    BTreeMap<String, GraphInstance>,
) {
    let pin = |graph: &str| GraphInstance {
        store_id: "urn:test:store".into(),
        graph: graph.into(),
        generation: "a".repeat(64),
    };
    let proposal: Proposal = serde_json::from_value(json!({
        "signer":"c2lnbmVy", "graph":"urn:test:answer",
        "datums":[{"s":"urn:test:decision","p":"urn:test:choice","o":{"kind":"str","value":"yes"}}],
        "expect":[
            {"graph":"urn:test:item","s":"urn:test:item-one","p":"urn:test:revision","o":{"kind":"int","value":1}},
            {"graph":"urn:test:request","s":"urn:test:request-one","p":"urn:test:revision","o":{"kind":"int","value":1}}
        ]
    }))
    .unwrap();
    let identity = CrewPrincipal {
        iri: "urn:test:gateway".into(),
        credential_id: "gateway-v1".into(),
    };
    let grant = Grant {
        version: 1,
        id: "first-signature".into(),
        revision: 1,
        principal: identity.iri.clone(),
        credential_id: identity.credential_id.clone(),
        signer: proposal.signer.clone(),
        pattern: None,
        proposal_sha256: proposal_digest(&proposal).unwrap(),
        answer: pin("urn:test:answer"),
        context: vec![pin("urn:test:item"), pin("urn:test:request")],
        valid_from: 100,
        valid_until: 200,
        revoked: false,
    };
    let actual = std::iter::once(&grant.answer)
        .chain(&grant.context)
        .map(|p| (p.graph.clone(), p.clone()))
        .collect();
    (grant, identity, proposal, actual)
}

#[test]
fn only_two_exact_post_routes() {
    assert_eq!(
        Operation::for_route("POST", "/attest/challenge"),
        Some(Operation::AttestChallenge)
    );
    assert_eq!(
        Operation::for_route("POST", "/attest/commit"),
        Some(Operation::AttestCommit)
    );
    for route in crate::http_auth::WRITE_ENDPOINTS {
        if !matches!(*route, "/attest/challenge" | "/attest/commit") {
            assert_eq!(Operation::for_route("POST", route), None, "{route}");
        }
    }
    for method in ["GET", "HEAD", "OPTIONS", "PUT", "DELETE", "post"] {
        assert_eq!(Operation::for_route(method, "/attest/commit"), None);
    }
    for path in [
        "/attest/receipt",
        "/attest/commit/",
        "/attest/%63ommit",
        "/attest/commit?x=y",
        "/attest/commit/../challenge",
    ] {
        assert_eq!(Operation::for_route("POST", path), None);
    }
}

#[test]
fn exact_identity_proposal_and_owner_pins_required() {
    let (grant, identity, proposal, actual) = fixture();
    grant.check(&identity, &proposal, &actual, 100).unwrap();
    for now in [99, 200, 201] {
        assert!(grant.check(&identity, &proposal, &actual, now).is_err());
    }
    let mut foreign = identity.clone();
    foreign.credential_id = "operator".into();
    assert!(grant.check(&foreign, &proposal, &actual, 150).is_err());
    foreign = identity.clone();
    foreign.iri = "urn:test:other".into();
    assert!(grant.check(&foreign, &proposal, &actual, 150).is_err());
    let mut changed = proposal.clone();
    changed.signer = "b3RoZXI".into();
    assert!(grant.check(&identity, &changed, &actual, 150).is_err());
    changed = proposal.clone();
    changed.graph = "urn:test:foreign".into();
    assert!(grant.check(&identity, &changed, &actual, 150).is_err());
    changed = proposal.clone();
    changed.datums.clear();
    assert!(grant.check(&identity, &changed, &actual, 150).is_err());
    let mut pins = actual.clone();
    pins.get_mut("urn:test:request").unwrap().generation = "b".repeat(64);
    assert!(grant.check(&identity, &proposal, &pins, 150).is_err());
    pins = actual.clone();
    pins.remove("urn:test:item");
    assert!(grant.check(&identity, &proposal, &pins, 150).is_err());
    let mut revoked = grant;
    revoked.revoked = true;
    assert!(revoked.check(&identity, &proposal, &actual, 150).is_err());
}

#[test]
fn malformed_or_overlong_scope_refused() {
    let (grant, _, _, _) = fixture();
    for bad in ["", "F", &"f".repeat(65), &"G".repeat(64)] {
        let mut g = grant.clone();
        g.proposal_sha256 = bad.into();
        assert!(g.validate().is_err());
    }
    let mut g = grant.clone();
    g.valid_until = 1001;
    assert!(g.validate().is_err());
    g = grant.clone();
    g.context.reverse();
    assert!(g.validate().is_err());
    g = grant.clone();
    g.context.push(g.context[0].clone());
    assert!(g.validate().is_err());
    g = grant.clone();
    g.context.clear();
    assert!(g.validate().is_err());
    let mut value = serde_json::to_value(grant).unwrap();
    value["operations"] = json!(["update"]);
    assert!(serde_json::from_value::<Grant>(value).is_err());
}

#[test]
fn exact_proposal_requires_every_and_only_pinned_context_instance() {
    let (grant, identity, mut proposal, actual) = fixture();
    // Keep the exact proposed content hash correct while omitting its native
    // request-instance pin. A content hash cannot stand in for that instance.
    proposal.expect[1].graph = "urn:test:unpinned".into();
    let mut changed = grant.clone();
    changed.proposal_sha256 = proposal_digest(&proposal).unwrap();
    assert!(changed.check(&identity, &proposal, &actual, 150).is_err());
    let (mut grant, identity, proposal, mut actual) = fixture();
    grant.context.retain(|p| p.graph != "urn:test:request");
    actual.remove("urn:test:request");
    assert!(grant.check(&identity, &proposal, &actual, 150).is_err());
}
