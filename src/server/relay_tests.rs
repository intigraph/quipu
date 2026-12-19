//! The relay's SSE parsing: events split across chunks arrive whole.
use super::SseParser;

#[test]
fn events_split_across_chunks_arrive_whole_and_in_order() {
    let mut parser = SseParser::default();
    assert!(
        parser
            .push("event: quipu.replicate.tx\ndata: {\"a\"")
            .is_empty()
    );
    let events = parser.push(":1}\n\nevent: quipu.replicate.coverage\ndata: {}\n\n:keep\n\n");
    assert_eq!(
        events,
        vec![
            ("quipu.replicate.tx".to_string(), "{\"a\":1}".to_string()),
            ("quipu.replicate.coverage".to_string(), "{}".to_string()),
        ]
    );
}

#[test]
fn a_multi_line_data_field_is_joined_with_newlines() {
    let mut parser = SseParser::default();
    let events = parser.push("event: e\ndata: one\ndata: two\n\n");
    assert_eq!(events, vec![("e".to_string(), "one\ntwo".to_string())]);
}

fn relay_config(key: &str) -> quipu::config::RelayConfig {
    serde_json::from_value(serde_json::json!({
        "upstream_url": "http://upstream.invalid", "upstream_store_id": "s",
        "upstream_key": key, "graphs": ["urn:graph:board"],
    }))
    .unwrap()
}

fn signing(store: &mut quipu::Store) {
    use ring::signature::Ed25519KeyPair;
    let doc = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let identity = quipu::signing::SigningIdentity::new(
        Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap(),
        "quipu",
    );
    store.set_signing_identity(std::sync::Arc::new(identity));
}

#[test]
fn a_relay_starts_only_on_an_empty_signing_store_with_a_pinned_key() {
    let key = "ab".repeat(32);
    let mut empty = quipu::Store::open_in_memory().unwrap();
    signing(&mut empty);
    assert!(super::open(&empty, &relay_config(&key)).is_ok());

    // No signing key: it could not sign its children's coverage.
    let unsigned = quipu::Store::open_in_memory().unwrap();
    assert!(super::open(&unsigned, &relay_config(&key)).is_err());

    // A malformed pinned key would never verify upstream coverage.
    assert!(super::open(&empty, &relay_config("not-a-key")).is_err());

    // Local facts: the relay would serve transactions with no source.
    let mut local = quipu::Store::open_in_memory().unwrap();
    signing(&mut local);
    let datum = quipu::store::Datum {
        entity: local.intern("urn:item:1").unwrap(),
        attribute: local.intern("urn:p:title").unwrap(),
        value: quipu::types::Value::Str("one".into()),
        valid_from: "2026-10-24T00:00:00Z".into(),
        valid_to: None,
        op: quipu::types::Op::Assert,
    };
    local
        .transact(&[datum], "2026-10-24T00:00:00Z", None, None)
        .unwrap();
    assert!(super::open(&local, &relay_config(&key)).is_err());
}

#[test]
fn relay_requires_bootstrap_and_the_original_subscription() {
    let mut store = quipu::Store::open_in_memory().unwrap();
    signing(&mut store);
    let mut config = relay_config(&"ab".repeat(32));
    let relay = super::open(&store, &config).unwrap();
    let response = relay.ready(&store);
    assert_eq!(
        response.status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );
    for name in [
        "x-quipu-replica-source-tx",
        "x-quipu-replica-source-time",
        "x-quipu-relay-staleness-ms",
    ] {
        assert_eq!(response.headers()[name], "unknown");
    }
    config.graphs.push("urn:new".into());
    assert!(super::open(&store, &config).is_err());
}

#[test]
fn scoped_datasets_admit_bounded_graph_variables_and_explicit_graph_fields() {
    use quipu::sparql::check_relay_scope;
    use serde_json::json;
    let store = quipu::Store::open_in_memory().unwrap();
    let graphs = ["urn:board".to_owned()];
    let mut input = json!({"query":"SELECT * WHERE { ?s ?p ?o }","graph":"urn:board"});
    assert!(check_relay_scope(&store, &input, &graphs).is_ok());
    input["graph"] = json!("urn:other");
    assert!(check_relay_scope(&store, &input, &graphs).is_err());
    for (clause, accepted) in [
        ("FROM NAMED <urn:board>", true),
        ("FROM NAMED <urn:board> FROM NAMED <urn:other>", false),
        ("", false),
    ] {
        let query = format!("SELECT * {clause} WHERE {{ GRAPH ?g {{ ?s ?p ?o }} }}");
        assert_eq!(
            check_relay_scope(&store, &json!({"query":query}), &graphs).is_ok(),
            accepted
        );
    }
}

#[test]
fn relay_scope_refuses_request_fields_outside_its_allowlist() {
    use quipu::sparql::check_relay_scope;
    use serde_json::json;
    let store = quipu::Store::open_in_memory().unwrap();
    let graphs = ["urn:board".to_owned()];
    let base = json!({"query":"SELECT * WHERE { ?s ?p ?o }","graph":"urn:board",
        "verbose":true,"row_labels":false,"limit":5});
    assert!(check_relay_scope(&store, &base, &graphs).is_ok());
    for field in [
        "include_kinds",
        "tx",
        "entailment",
        "valid_at",
        "fork",
        "federated",
    ] {
        let mut input = base.clone();
        input[field] = json!(null);
        assert!(
            matches!(
                check_relay_scope(&store, &input, &graphs),
                Err(quipu::Error::InvalidValue(m)) if m.contains(field)
            ),
            "{field}"
        );
    }
}

#[tokio::test]
async fn empty_complete_index_before_signed_bootstrap_is_unknown() {
    let mut store = quipu::Store::open_in_memory().unwrap();
    signing(&mut store);
    crate::base::apply_search(&mut store, &Default::default());
    store.search_config_mut().parallel = false;
    assert!(store.scoped_lexical_ready().unwrap());
    let relay = super::open(&store, &relay_config(&"ab".repeat(32))).unwrap();
    let mut handle = crate::StoreHandle::writer_only(store);
    handle.relay = Some(relay);
    let response = super::search(
        axum::extract::State(std::sync::Arc::new(handle)),
        Default::default(),
        axum::Json(serde_json::json!({"mode":"keyword","graph":"urn:graph:board","query":"one"})),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), 503);
    assert_eq!(response.headers()["x-quipu-replica-source-tx"], "unknown");
    let bytes = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .unwrap();
    let out: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(out["reason"], "index_unknown");
    assert!(out.get("results").is_none());
}
