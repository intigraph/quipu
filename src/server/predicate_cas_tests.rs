use super::*;
use crate::auth_guard::{Config, layer};
use axum::{body::Body, http::Request};
use quipu::{
    Datum, Op, Store, crew_credentials::CredentialRegistry, http_auth::BearerPolicy,
    store::lapse::EXPIRES_AT,
};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

const FIRST: &str = "2030-01-01T00:00:00Z";
const NEXT: &str = "2031-01-01T00:00:00Z";

fn registry() -> Value {
    json!({"version":1,"credentials":[{
        "credential_id":"timer","principal":"urn:timer","audience":"quipu",
        "token_sha256":format!("{:x}",Sha256::digest(b"fixture")),
        "grant":{"kind":"predicate-cas","predicate":EXPIRES_AT,
        "subject_classes":["urn:Allowed"],"datatype":"http://www.w3.org/2001/XMLSchema#dateTime"}
    }]})
}

fn app() -> (Router, SharedStore) {
    configured_app(&registry())
}

fn configured_app(config: &Value) -> (Router, SharedStore) {
    let mut store = Store::open_in_memory().unwrap();
    let ty = store.intern(quipu::namespace::RDF_TYPE).unwrap();
    for (subject, class) in [("urn:a", "urn:Allowed"), ("urn:b", "urn:Other")] {
        let fact = Datum {
            entity: store.intern(subject).unwrap(),
            attribute: ty,
            value: quipu::Value::Ref(store.intern(class).unwrap()),
            valid_from: FIRST.into(),
            valid_to: None,
            op: Op::Assert,
        };
        store.transact(&[fact], FIRST, None, None).unwrap();
    }
    let shared = std::sync::Arc::new(crate::StoreHandle::writer_only(store));
    let policy = BearerPolicy::new(Some("operator".into()), None, None, 0)
        .unwrap()
        .with_scoped_writers(
            CredentialRegistry::parse_scoped(config.to_string().as_bytes(), "quipu").unwrap(),
        )
        .unwrap();
    let routes = routes()
        .fallback(|| async { "unexpected access" })
        .with_state(shared.clone());
    (
        layer(
            routes,
            Config {
                auth_policy: policy,
                session_keys: Default::default(),
                attest_store: shared.clone(),
                replica_config: None,
                read_only: false,
                is_relay: false,
                scoped_enabled: false,
            },
        ),
        shared,
    )
}

async fn call(app: &Router, path: &str, body: Value, token: &str) -> (u16, Value) {
    let req = Request::post(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 65536)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

fn slot() -> Value {
    json!({"subject":"urn:a","predicate":EXPIRES_AT})
}
fn change(expected: Value, value: Value) -> Value {
    let mut input = slot();
    input["expected"] = expected;
    input["value"] = value;
    input
}

#[tokio::test]
async fn conditional_replace_conflict_expiry_and_clear() {
    let (app, store) = app();
    assert_eq!(
        call(&app, "/current", slot(), "fixture").await,
        (200, Value::Null)
    );
    let create = change(json!("absent"), json!(FIRST));
    let (status, created) = call(&app, "/predicate/cas", create.clone(), "fixture").await;
    assert_eq!(status, 200, "{created}");
    let tx = created["fact_tx"].as_i64().unwrap();
    assert_eq!(
        store
            .lock()
            .transaction_auth(tx)
            .unwrap()
            .unwrap()
            .principal,
        "urn:timer"
    );
    assert_eq!(call(&app, "/predicate/cas", create, "fixture").await.0, 409);
    let replace = change(json!(tx), json!(NEXT));
    let (status, updated) = call(&app, "/predicate/cas", replace.clone(), "fixture").await;
    assert_eq!(status, 200, "{updated}");
    assert_eq!(
        call(&app, "/predicate/cas", replace, "fixture").await.0,
        409
    );
    assert_eq!(
        call(&app, "/current", slot(), "fixture").await,
        (200, json!({"value":NEXT,"fact_tx":updated["fact_tx"]}))
    );
    assert_eq!(
        store
            .lock()
            .emit_lapses("2032-01-01T00:00:00Z", 10)
            .unwrap()
            .emitted,
        1
    );
    assert_eq!(
        call(
            &app,
            "/predicate/cas",
            change(updated["fact_tx"].clone(), Value::Null),
            "fixture"
        )
        .await
        .0,
        200
    );
    assert_eq!(
        call(&app, "/current", slot(), "fixture").await,
        (200, Value::Null)
    );
}

#[tokio::test]
async fn simultaneous_absence_has_one_winner() {
    let (app, _) = app();
    let write = |v| {
        call(
            &app,
            "/predicate/cas",
            change(json!("absent"), json!(v)),
            "fixture",
        )
    };
    let (a, b) = tokio::join!(write(FIRST), write(NEXT));
    assert!(matches!((a.0, b.0), (200, 409) | (409, 200)));
    let (status, head) = call(&app, "/current", slot(), "fixture").await;
    assert_eq!(status, 200);
    assert_eq!(head["value"], if a.0 == 200 { FIRST } else { NEXT });
}

#[tokio::test]
async fn credential_is_exclusive_and_bound_to_class_predicate_and_datatype() {
    let (app, _) = app();
    for path in [
        "/query",
        "/search",
        "/unravel",
        "/episode",
        "/knot",
        "/update",
        "/cas",
        "/set",
        "/graph/writer-instance",
        "/grants",
        "/retract",
        "/identity",
    ] {
        assert_eq!(call(&app, path, slot(), "fixture").await.0, 401, "{path}");
    }
    for (path, input) in [
        ("/current", slot()),
        ("/predicate/cas", change(json!("absent"), json!(FIRST))),
    ] {
        for token in ["operator", "unknown"] {
            assert_eq!(call(&app, path, input.clone(), token).await.0, 401);
        }
        for (key, value) in [("subject", "urn:b"), ("predicate", "urn:other")] {
            let mut bad = input.clone();
            bad[key] = json!(value);
            assert_eq!(call(&app, path, bad, "fixture").await.0, 403);
        }
    }
    assert_eq!(
        call(
            &app,
            "/predicate/cas",
            change(json!("absent"), json!("bad")),
            "fixture"
        )
        .await
        .0,
        400
    );
}

#[test]
fn grants_are_scoped_and_fail_closed() {
    let mut null = registry();
    null["credentials"][0]["grant"] = Value::Null;
    assert!(CredentialRegistry::parse_scoped(null.to_string().as_bytes(), "quipu").is_err());
    assert!(CredentialRegistry::parse(registry().to_string().as_bytes(), "quipu").is_err());
    for (field, value) in [
        ("kind", json!("other")),
        ("predicate", json!("*")),
        ("subject_classes", json!([])),
        ("class_graph", Value::Null),
        ("class_graph", json!("relative")),
        ("class_graph", json!(quipu::schema::ROOT_GRAPH_IRI)),
        ("datatype", json!("unknown")),
    ] {
        let mut input = registry();
        input["credentials"][0]["grant"][field] = value;
        assert!(CredentialRegistry::parse_scoped(input.to_string().as_bytes(), "quipu").is_err());
    }
}

#[tokio::test]
async fn ambiguous_slot_refuses_read_replace_and_clear() {
    let (app, shared) = app();
    let tx = {
        let mut store = shared.lock();
        let entity = store.lookup("urn:a").unwrap().unwrap();
        let attribute = store.intern(EXPIRES_AT).unwrap();
        let facts = [FIRST, NEXT].map(|s| Datum {
            entity,
            attribute,
            op: Op::Assert,
            valid_from: FIRST.into(),
            valid_to: None,
            value: quipu::Value::Typed {
                lexical: s.into(),
                datatype: "http://www.w3.org/2001/XMLSchema#dateTime".into(),
            },
        });
        store.transact(&facts, FIRST, None, None).unwrap()
    };
    assert_eq!(call(&app, "/current", slot(), "fixture").await.0, 409);
    for value in [json!(FIRST), Value::Null] {
        assert_eq!(
            call(&app, "/predicate/cas", change(json!(tx), value), "fixture")
                .await
                .0,
            409
        );
    }
}

#[tokio::test]
async fn returning_to_the_same_literal_does_not_revive_a_stale_tx() {
    let (app, _) = app();
    let mut expected = json!("absent");
    let mut stale = Value::Null;
    for value in [FIRST, NEXT, FIRST] {
        let (status, body) = call(
            &app,
            "/predicate/cas",
            change(expected, json!(value)),
            "fixture",
        )
        .await;
        assert_eq!(status, 200);
        expected = body["fact_tx"].clone();
        if stale.is_null() {
            stale = expected.clone();
        }
    }
    assert_ne!(stale, expected);
    assert_eq!(
        call(
            &app,
            "/predicate/cas",
            change(stale, Value::Null),
            "fixture"
        )
        .await
        .0,
        409
    );
}

#[tokio::test]
async fn class_graph_only_controls_eligibility() {
    let mut config = registry();
    config["credentials"][0]["grant"]["class_graph"] = json!("urn:classes");
    let (app, shared) = configured_app(&config);
    let create = change(json!("absent"), json!(FIRST));
    // The graph is unknown and the subject has an allowed ROOT type.
    assert_eq!(call(&app, "/current", slot(), "fixture").await.0, 403);
    let (graph, entity) = {
        let mut store = shared.lock();
        let graph = store.intern("urn:classes").unwrap();
        let entity = store.intern("urn:named").unwrap();
        store.intern("urn:untyped").unwrap();
        let fact = Datum {
            entity,
            attribute: store.intern(quipu::namespace::RDF_TYPE).unwrap(),
            value: quipu::Value::Ref(store.intern("urn:Allowed").unwrap()),
            valid_from: FIRST.into(),
            valid_to: None,
            op: Op::Assert,
        };
        store
            .transact_to_graph(&[fact], FIRST, None, None, graph)
            .unwrap();
        (graph, entity)
    };
    for subject in ["urn:a", "urn:untyped"] {
        for (path, mut input) in [("/current", slot()), ("/predicate/cas", create.clone())] {
            input["subject"] = json!(subject);
            assert_eq!(call(&app, path, input, "fixture").await.0, 403);
        }
    }
    let mut write = create;
    write["subject"] = json!("urn:named");
    let (status, result) = call(&app, "/predicate/cas", write, "fixture").await;
    assert_eq!(status, 200, "{result}");
    let mut read = slot();
    read["subject"] = json!("urn:named");
    assert_eq!(
        call(&app, "/current", read, "fixture").await,
        (200, json!({"value": FIRST, "fact_tx": result["fact_tx"]}))
    );
    let store = shared.lock();
    let expiry = store.lookup(EXPIRES_AT).unwrap().unwrap();
    assert!(
        store
            .entity_facts_in_graph(entity, 0)
            .unwrap()
            .iter()
            .any(|f| f.attribute == expiry)
    );
    assert!(
        store
            .entity_facts_in_graph(entity, graph)
            .unwrap()
            .iter()
            .all(|f| f.attribute != expiry)
    );
}

#[tokio::test]
async fn moved_permissions_refuse_even_an_unknown_subject() {
    let mut config = registry();
    config["credentials"][0]["grant"]["class_graph"] = json!("urn:classes");
    let (app, shared) = configured_app(&config);
    shared.lock().set_moved_graphs(vec!["urn:classes".into()]);
    for (path, mut input) in [
        ("/current", slot()),
        ("/predicate/cas", change(json!("absent"), json!(FIRST))),
    ] {
        input["subject"] = json!("urn:only-in-owner");
        let (status, body) = call(&app, path, input, "fixture").await;
        assert_eq!(status, 400, "{body}");
        assert_eq!(body["code"], "graph_moved");
        assert_eq!(body["graph"], "urn:classes");
    }
}
