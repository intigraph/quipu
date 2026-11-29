//! Real HTTP middleware/native handlers; disposable store and software key only.
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
    middleware,
    response::IntoResponse,
    routing::post,
};
use base64::Engine as _;
use quipu::{
    Store,
    attest_gateway::{Grant, proposal_digest},
    crew_credentials::CredentialRegistry,
    http_auth::{AccessDecision, BearerPolicy},
    store::attested_write::{Challenge, Proposal, Signer},
};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tower::ServiceExt;

const ANSWER: &str = "urn:test:answer";
const CONTEXT: &str = "urn:test:request";
const ORIGIN: &str = "https://signer.example.org";
const RP: &str = "signer.example.org";

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn fixture_with_pattern(
    pattern_enabled: bool,
    foreign: bool,
) -> (
    Router,
    crate::SharedStore,
    Ed25519KeyPair,
    Proposal,
    Arc<AtomicUsize>,
) {
    let key = Ed25519KeyPair::from_seed_unchecked(&[63; 32]).unwrap();
    let mut cose = vec![0xa4, 0x01, 0x01, 0x03, 0x27, 0x20, 0x06, 0x21, 0x58, 0x20];
    cose.extend_from_slice(key.public_key().as_ref());
    let mut store = Store::open_in_memory().unwrap();
    store.set_base_ns("https://example.org/ontology/");
    store.attest_protect_graph(ANSWER).unwrap();
    store.graph_create(CONTEXT).unwrap();
    store
        .attest_enroll_signer(&Signer {
            id: "dGVzdA".into(),
            scheme: "webauthn-eddsa".into(),
            cose_key: cose,
            origin: ORIGIN.into(),
            rp_id: RP.into(),
            actor: "fixture-human".into(),
            graphs: vec![ANSWER.into()],
            expires_at: quipu::time::epoch_secs() as i64 + 600,
        })
        .unwrap();
    store.attest_set_enabled(true).unwrap();
    let proposal: Proposal = serde_json::from_value(json!({"signer":"dGVzdA","graph":ANSWER,
        "datums":[{"s":"urn:test:decision","p":"urn:test:choice","o":{"kind":"str","value":"yes"}}],
        "expect":[{"graph":CONTEXT,"s":"urn:test:request-one","p":"urn:test:revision","o":null},
            {"graph":ANSWER,"s":"urn:test:decision","p":"urn:test:choice","o":null}]}))
    .unwrap();
    let pattern_data = pattern_enabled.then(|| {
        let raw = include_str!("../../tests/vectors/attest-gateway-pattern-v1.json")
            .replace("https://example.org/answers", ANSWER)
            .replace("https://example.org/requests", CONTEXT)
            .replace("https://example.org/items", "urn:test:items");
        serde_json::from_str::<Value>(&raw).unwrap()
    });
    let (proposal, pattern) = match pattern_data {
        Some(vector) => {
            let pattern: quipu::attest_gateway::pattern::Pattern =
                serde_json::from_value(vector["pattern"].clone()).unwrap();
            let proposal: Proposal = serde_json::from_value(vector["cases"][0].clone()).unwrap();
            for e in proposal.expect.iter().chain([&pattern.request.manifest]) {
                let graph = store.graph_create(&e.graph).unwrap();
                if let Some(value) = &e.o {
                    use quipu::store::attested_write::TypedValue;
                    let value = match value {
                        TypedValue::Int(i) => quipu::Value::Int(*i),
                        TypedValue::Str(s) => quipu::Value::Str(s.clone()),
                        TypedValue::Iri(i) => quipu::Value::Ref(store.intern(i).unwrap()),
                    };
                    let datum = quipu::Datum {
                        entity: store.intern(&e.s).unwrap(),
                        attribute: store.intern(&e.p).unwrap(),
                        value,
                        valid_from: quipu::time::now_iso(),
                        valid_to: None,
                        op: quipu::Op::Assert,
                    };
                    store
                        .transact_to_graph(&[datum], &quipu::time::now_iso(), None, None, graph)
                        .unwrap();
                }
            }
            (proposal, Some(pattern))
        }
        None => (proposal, None),
    };
    let time = quipu::time::epoch_secs();
    let grant = Grant {
        version: 1,
        id: "http-proof".into(),
        revision: 1,
        principal: if foreign {
            "urn:test:other-gateway"
        } else {
            "urn:test:gateway"
        }
        .into(),
        credential_id: "gateway-v1".into(),
        signer: proposal.signer.clone(),
        proposal_sha256: pattern.as_ref().map_or_else(
            || proposal_digest(&proposal).unwrap(),
            |p| p.digest().unwrap(),
        ),
        pattern,
        answer: store.writer_graph_instance(ANSWER).unwrap(),
        context: proposal
            .expect
            .iter()
            .filter(|e| e.graph != proposal.graph)
            .map(|e| e.graph.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .map(|g| store.writer_graph_instance(&g).unwrap())
            .collect(),
        valid_from: time,
        valid_until: time + 300,
        revoked: false,
    };
    store
        .attest_gateway_grant_apply(&grant, Some(&proposal))
        .unwrap();
    let mut handle = crate::StoreHandle::writer_only(store);
    handle.attest_http = true;
    let shared = Arc::new(handle);
    let registry = CredentialRegistry::parse(
        &serde_json::to_vec(&json!({"version":1,"credentials":[{
        "credential_id":"gateway-v1","principal":grant.principal,"audience":"quipu",
        "token_sha256":format!("{:x}",Sha256::digest(b"fixture-gateway"))}]}))
        .unwrap(),
        "quipu",
    )
    .unwrap();
    let policy = Arc::new(
        BearerPolicy::new(Some("fixture-operator".into()), None, None, 0)
            .unwrap()
            .with_attest_gateways(registry)
            .unwrap(),
    );
    let reached = Arc::new(AtomicUsize::new(0));
    let mut router = crate::attest::routes();
    for path in quipu::http_auth::WRITE_ENDPOINTS {
        if matches!(*path, "/attest/challenge" | "/attest/commit") {
            continue;
        }
        let reached = reached.clone();
        router = router.route(
            path,
            post(move || {
                let reached = reached.clone();
                async move {
                    reached.fetch_add(1, Ordering::SeqCst);
                    StatusCode::OK
                }
            }),
        );
    }
    let app = router
        .layer(middleware::from_fn(
            move |req: axum::extract::Request, next: middleware::Next| {
                let policy = policy.clone();
                async move {
                    let (header, auth) = super::authorize_request(&req, &policy, false);
                    if auth.decision != AccessDecision::Allow {
                        return (StatusCode::UNAUTHORIZED, "refused").into_response();
                    }
                    super::run_authorized(req, next, &policy, auth, header.as_deref()).await
                }
            },
        ))
        .with_state(shared.clone());
    (app, shared, key, proposal, reached)
}

async fn send(app: &Router, path: &str, body: Value) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::post(path)
                .header("content-type", "application/json")
                .header("authorization", "Bearer fixture-gateway")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 262144)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn assertion(key: &Ed25519KeyPair, challenge: &Challenge) -> Value {
    let client = serde_json::to_vec(&json!({"type":"webauthn.get","origin":ORIGIN,
        "challenge":b64(&challenge.webauthn_challenge().unwrap())}))
    .unwrap();
    let mut auth = Sha256::digest(RP.as_bytes()).to_vec();
    auth.push(0x05);
    auth.extend_from_slice(&1u32.to_be_bytes());
    let mut signed = auth.clone();
    signed.extend_from_slice(&Sha256::digest(&client));
    json!({"nonce":challenge.nonce,"client_data_json":b64(&client),"authenticator_data":b64(&auth),
        "signature":b64(key.sign(&signed).as_ref())})
}

#[tokio::test]
async fn gateway_http_scope_and_native_signature_are_both_required() {
    let (app, store, key, proposal, reached) = fixture();
    for path in quipu::http_auth::WRITE_ENDPOINTS {
        if matches!(*path, "/attest/challenge" | "/attest/commit") {
            continue;
        }
        assert!(!send(&app, path, json!({})).await.0.is_success(), "{path}");
    }
    assert_eq!(reached.load(Ordering::SeqCst), 0);
    let (status, response) = send(
        &app,
        "/attest/challenge",
        serde_json::to_value(proposal).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let challenge: Challenge = serde_json::from_value(response["challenge"].clone()).unwrap();
    let wrong = Ed25519KeyPair::from_seed_unchecked(&[64; 32]).unwrap();
    assert!(
        !send(&app, "/attest/commit", assertion(&wrong, &challenge))
            .await
            .0
            .is_success()
    );
    assert!(
        store
            .read()
            .attest_receipt(&challenge.nonce)
            .unwrap()
            .is_none()
    );
    assert!(
        !send(&app, "/attest/commit", json!({"nonce":challenge.nonce}))
            .await
            .0
            .is_success()
    );
    let body = assertion(&key, &challenge);
    let (status, response) = send(&app, "/attest/commit", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert!(
        store
            .read()
            .attest_verify_receipt(&challenge.nonce)
            .unwrap()
    );
    let before = store.read().attest_receipt(&challenge.nonce).unwrap();
    assert!(!send(&app, "/attest/commit", body).await.0.is_success());
    assert_eq!(
        store.read().attest_receipt(&challenge.nonce).unwrap(),
        before
    );
}

#[tokio::test]
async fn gateway_http_concurrent_challenges_share_one_reservation() {
    let (app, store, _, proposal, _) = fixture();
    let body = serde_json::to_value(proposal).unwrap();
    let (first, second) = tokio::join!(
        send(&app, "/attest/challenge", body.clone()),
        send(&app, "/attest/challenge", body)
    );
    assert_eq!(
        usize::from(first.0.is_success()) + usize::from(second.0.is_success()),
        1
    );
    let accepted = if first.0.is_success() {
        first.1
    } else {
        second.1
    };
    let challenge: Challenge = serde_json::from_value(accepted["challenge"].clone()).unwrap();
    assert!(
        store
            .read()
            .attest_receipt(&challenge.nonce)
            .unwrap()
            .is_none()
    );
}

fn fixture() -> (
    Router,
    crate::SharedStore,
    Ed25519KeyPair,
    Proposal,
    Arc<AtomicUsize>,
) {
    fixture_with_pattern(false, false)
}
#[path = "attest_gateway_pattern_http_tests.rs"]
mod pattern_tests;
