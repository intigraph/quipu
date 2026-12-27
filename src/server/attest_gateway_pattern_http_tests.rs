//! Pattern through authenticated HTTP, blocking worker, and native signature.
use super::*;

#[tokio::test]
async fn gateway_http_pattern_preserves_exact_signed_proposal_and_receipt() {
    let (app, store, key, proposal, _) = fixture_with_pattern(true, false);
    let (status, response) = send(
        &app,
        "/attest/challenge",
        serde_json::to_value(&proposal).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let challenge: Challenge = serde_json::from_value(response["challenge"].clone()).unwrap();
    assert_eq!(challenge.proposal, proposal);
    let wrong = Ed25519KeyPair::from_seed_unchecked(&[65; 32]).unwrap();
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
    let (status, response) = send(&app, "/attest/commit", assertion(&key, &challenge)).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let (receipt, tx) = store
        .read()
        .attest_receipt(&challenge.nonce)
        .unwrap()
        .unwrap();
    assert!(tx.is_some());
    assert_eq!(receipt.challenge.proposal, proposal);
    assert!(
        store
            .read()
            .attest_verify_receipt(&challenge.nonce)
            .unwrap()
    );
    let before = store.read().attest_receipt(&challenge.nonce).unwrap();
    assert!(
        !send(&app, "/attest/commit", assertion(&key, &challenge))
            .await
            .0
            .is_success()
    );
    assert_eq!(
        store.read().attest_receipt(&challenge.nonce).unwrap(),
        before
    );
    // Read-only recovery carries no signing credential and does not resend.
    let response = app
        .clone()
        .oneshot(
            Request::post("/attest/receipt")
                .header("content-type", "application/json")
                .body(Body::from(json!({"nonce":challenge.nonce}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn gateway_http_concurrent_scopes_and_contextless_reuse_are_isolated() {
    let (first, _, _, p1, _) = fixture_with_pattern(true, false);
    let (second, _, _, p2, _) = fixture_with_pattern(true, true);
    let (one, two) = tokio::join!(
        send(
            &first,
            "/attest/challenge",
            serde_json::to_value(p1).unwrap()
        ),
        send(
            &second,
            "/attest/challenge",
            serde_json::to_value(p2).unwrap()
        )
    );
    assert_eq!(one.0, StatusCode::OK, "{}", one.1);
    assert_eq!(two.0, StatusCode::OK, "{}", two.1);
    for app in [first, second] {
        let response = app
            .oneshot(
                Request::post("/attest/commit")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"nonce":one.1["challenge"]["nonce"]}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(
            !response.status().is_success(),
            "no reused-worker authority without authentication"
        );
    }
}

#[tokio::test]
async fn gateway_http_query_string_refuses_before_reserving_authority() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.db");
    let (app, _store, _, proposal, _) =
        fixture_in(Store::open(path.to_str().unwrap()).unwrap(), false, false);
    // A later challenge succeeds either way, so the rows themselves are read.
    let rows = || {
        ["attest_challenges", "attest_gateway_uses"]
            .map(|table| count_in(&path, &format!("SELECT COUNT(*) FROM {table}")))
    };
    let body = serde_json::to_value(proposal).unwrap();
    assert!(
        !send(&app, "/attest/challenge?unexpected=1", body.clone())
            .await
            .0
            .is_success()
    );
    assert_eq!(rows(), [0, 0]);
    assert_eq!(
        send(&app, "/attest/challenge", body).await.0,
        StatusCode::OK
    );
    assert_eq!(rows(), [1, 1]);
}
