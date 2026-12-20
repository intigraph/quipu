use super::*;

const QUERY: &str = "SELECT ?o WHERE { GRAPH <urn:app> { <urn:s> <urn:p> ?o } }";

#[tokio::test]
async fn rdf_terms_v2_composed_matches_direct_without_widening_authority() {
    let f = fx(false);
    let input = json!({"query":"SELECT ?iri ?literal ?unbound FROM <urn:app> WHERE { VALUES (?iri ?literal) { (<urn:s> \"urn:s\") } }"});
    let expected = contract_request(
        f.legacy.clone(),
        input.clone(),
        quipu::rdf_terms_v2::MEDIA_TYPE,
        Some("named_bearer"),
        None,
    )
    .await;
    let actual = contract_request(
        f.state.clone(),
        input.clone(),
        quipu::rdf_terms_v2::MEDIA_TYPE,
        Some("named_bearer"),
        None,
    )
    .await;
    assert_eq!(actual.0, StatusCode::OK);
    assert_eq!(actual.1["content-type"], quipu::rdf_terms_v2::MEDIA_TYPE);
    assert_eq!(actual.1["x-quipu-truncated"], "false");
    assert_eq!(actual.2, expected.2);
    let value: JsonValue = serde_json::from_slice(&actual.2).unwrap();
    assert_eq!(value["rows"][0]["iri"]["type"], "uri");
    assert_eq!(value["rows"][0]["literal"]["type"], "literal");
    let denied = request(
        f.state.clone(),
        input,
        quipu::rdf_terms_v2::MEDIA_TYPE,
        None,
    )
    .await;
    assert_eq!(denied.0, StatusCode::FORBIDDEN);
    let f = fx_bounded(false, false, None, 1);
    let (status, body) = request(
        f.state,
        json!({"query":QUERY}),
        quipu::rdf_terms_v2::MEDIA_TYPE,
        Some("named_bearer"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(String::from_utf8_lossy(&body).contains("response-limit"));
}

#[test]
fn changed_binding_is_incomplete() {
    let response = evaluation_error(EvaluationFailure::BindingChanged).unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let response = evaluation_error(quipu::Error::CannotVerify("evaluation failure".into()).into())
        .unwrap_err()
        .into_response();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

async fn direct(f: &Fx, input: JsonValue) -> axum::response::Response {
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer test-shared".parse().unwrap());
    answer(
        f.state.central_reads.get().unwrap().clone(),
        headers,
        input,
        BTreeSet::from([GRAPH.to_string()]),
    )
    .await
    .unwrap_or_else(IntoResponse::into_response)
}

fn usage(response: &axum::response::Response, size: Option<usize>) {
    let usage = response
        .extensions()
        .get::<quipu::request_usage::RequestUsage>()
        .unwrap();
    assert_eq!(usage.query_shape, quipu::request_usage::QueryShape::Select);
    assert_eq!(usage.result_size, size);
}

#[tokio::test]
async fn composed_query_logs_start_and_one_observation() {
    const CHILD: &str = "COMPOSED_OBSERVATION_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "query_endpoint::composed::tests::acceptance_tests::composed_query_logs_start_and_one_observation", "--nocapture"])
            .env(CHILD, "1")
            .output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{stderr}");
        assert_eq!(
            stderr.matches(&format!("query start: {QUERY}")).count(),
            1,
            "{stderr}"
        );
        let records: Vec<JsonValue> = stderr
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        let events: Vec<_> = records
            .iter()
            .filter(|r| {
                r["event"] == "query_observation_start" || r["event"] == "query_observation_end"
            })
            .collect();
        assert_eq!(events.len(), 2, "{stderr}");
        assert_eq!(events[0]["event"], "query_observation_start");
        let end = events[1];
        assert_eq!(end["worker_outcome"], "ok");
        for field in [
            "dispatch_ms",
            "admission_ms",
            "store_wait_ms",
            "store_held_ms",
        ] {
            assert!(end[field].is_number(), "{field}: {stderr}");
        }
        return;
    }
    let f = fx_configured(false, false, None, 1 << 20, Duration::from_secs(10), true);
    let response = direct(&f, json!({"query": QUERY})).await;
    assert_eq!(response.status(), StatusCode::OK);
    usage(&response, Some(1));
}

#[tokio::test]
async fn composed_evaluation_error_keeps_legacy_status() {
    let f = fx(false);
    let input = json!({"query": QUERY, "tx": -1});
    let expected = request(f.legacy.clone(), input.clone(), "", Some("named_bearer")).await;
    assert_eq!(expected.0, StatusCode::BAD_REQUEST);
    let response = direct(&f, input).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    usage(&response, None);
}

#[tokio::test]
async fn composed_response_byte_cap_keeps_legacy_status() {
    let f = fx_bounded(false, false, None, 1);
    let response = direct(&f, json!({"query": QUERY})).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    usage(&response, None);
}

#[tokio::test]
async fn composed_view_refusal_keeps_legacy_status() {
    let f = fx(false);
    let response = direct(
        &f,
        json!({"query": format!("{QUERY} #{}", "x".repeat(65_536))}),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    usage(&response, None);
}

#[tokio::test]
async fn composed_deadline_keeps_legacy_status() {
    let f = fx_configured(false, false, None, 1 << 20, Duration::ZERO, false);
    let response = direct(&f, json!({"query": QUERY})).await;
    assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
    usage(&response, None);
}

#[tokio::test]
async fn composed_admission_exhaustion_is_incomplete() {
    let f = fx_configured(
        false,
        false,
        None,
        1 << 20,
        Duration::from_millis(50),
        false,
    );
    let _permit = f
        .state
        .central_reads
        .get()
        .unwrap()
        .admission
        .try_reserve()
        .unwrap();
    let response = direct(&f, json!({"query": QUERY})).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    usage(&response, None);
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<JsonValue>(&body).unwrap()["outcome"],
        "incomplete-read"
    );
}

#[tokio::test]
async fn session_attested_caller_cannot_compose() {
    let f = fx(false);
    let (status, _) = request(
        f.state,
        json!({"query": QUERY}),
        "",
        Some("attested_session"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[test]
fn central_expiry_covers_only_the_seconds_touched_by_the_request() {
    let timeout = Duration::from_secs(10);
    let start = Duration::from_millis(100_500);
    let recheck = start + Duration::from_millis(9_640);
    assert!(recheck.as_secs() < central_expiry(start, timeout));
    assert_eq!(central_expiry(start, timeout), 111);
    assert_eq!(central_expiry(Duration::from_secs(100), timeout), 110);
    assert_eq!(central_expiry(start, Duration::from_millis(500)), 101);
}

#[tokio::test]
async fn two_members_join_on_all_three_terms_in_one_owner() {
    let f = fx_indexed(false, Some(2));
    let query = json!({"query": "SELECT ?s WHERE { GRAPH <urn:app> { ?s ?p ?o } GRAPH <urn:ephemeral> { ?s ?p ?o } }"});
    let expected = request(f.legacy, query.clone(), "", Some("named_bearer")).await;
    let actual = request(f.state, query, "", Some("named_bearer")).await;
    assert_eq!(actual.0, StatusCode::OK);
    assert_eq!(actual, expected);
    assert_eq!(
        serde_json::from_slice::<JsonValue>(&actual.1).unwrap()["count"],
        1
    );
}
