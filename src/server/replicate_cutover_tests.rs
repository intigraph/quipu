use super::*;
use axum::{body::Body, http::Request, response::Response};
use futures::StreamExt;
use ring::signature::Ed25519KeyPair;
use serde_json::{Value, json};
use std::time::Duration;
use tower::ServiceExt;

async fn post(app: &axum::Router, path: &str, body: Value) -> Response {
    app.clone()
        .oneshot(
            Request::post(path)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn event(stream: &mut axum::body::BodyDataStream) -> (String, Value) {
    let bytes = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let block = std::str::from_utf8(&bytes).unwrap();
    let mut lines = block.lines();
    (
        lines
            .next()
            .unwrap()
            .strip_prefix("event: ")
            .unwrap()
            .into(),
        serde_json::from_str(lines.next().unwrap().strip_prefix("data: ").unwrap()).unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replicate_stream_cutover() {
    let dir = tempfile::tempdir().unwrap();
    let mut legacy = Store::open(dir.path().join("legacy.db").to_str().unwrap()).unwrap();
    for graph in [P, PROV, EPH, Q, LEG] {
        legacy.graph_create(graph).unwrap();
    }
    let key = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    legacy.set_signing_identity(Arc::new(quipu::signing::SigningIdentity::new(
        Ed25519KeyPair::from_pkcs8(key.as_ref()).unwrap(),
        "quipu",
    )));
    let id = legacy.store_id().unwrap();
    let app = crate::publication::acquisition_routes()
        .with_state(Arc::new(StoreHandle::writer_only(legacy)));
    let request =
        json!({"graphs":[P,PROV],"context_graphs":[EPH],"since":0,"expected_store_id":id});
    let response = post(&app, "/replicate/stream", request.clone()).await;
    assert_eq!(response.status(), 200);
    let mut stream = response.into_body().into_data_stream();
    let (_, open) = event(&mut stream).await;
    let (_, before) = event(&mut stream).await;
    assert_eq!(before["watermark"], 0);
    let challenge = json!({"session":open["session"],"nonce":"aa".repeat(16)});
    assert_eq!(
        post(&app, "/replicate/challenge", challenge.clone())
            .await
            .status(),
        202
    );
    let (kind, proof) = event(&mut stream).await;
    assert_eq!(kind, "quipu.replicate.coverage");
    assert_eq!(proof["nonce"], challenge["nonce"]);

    let other = json!({"graphs":[LEG],"since":0,"expected_store_id":id});
    let mut unrelated = post(&app, "/replicate/stream", other)
        .await
        .into_body()
        .into_data_stream();
    let (_, other_open) = event(&mut unrelated).await;
    let _ = event(&mut unrelated).await;

    let f = fx_in(dir);
    let receipt = report(run(
        Some(&f.router),
        &f.legacy,
        &format!("INSERT DATA {{ GRAPH <{P}> {{ <urn:item> <urn:rev> 1 }} }}"),
    ));
    let tx = receipt["owner"]["local_tx"].as_i64().unwrap();
    assert_eq!(head(&f.root, "tracker.db").1, tx);
    let challenge = json!({"session":open["session"],"nonce":"bb".repeat(16)});
    let answer = post(&app, "/replicate/challenge", challenge).await;
    assert_eq!(answer.status(), 409);
    assert_moved(answer).await;
    assert!(
        tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .unwrap()
            .is_none()
    );
    let reopen = post(&app, "/replicate/stream", request).await;
    assert_eq!(reopen.status(), 400);
    assert_moved(reopen).await;

    let challenge = json!({"session":other_open["session"],"nonce":"cc".repeat(16)});
    assert_eq!(
        post(&app, "/replicate/challenge", challenge.clone())
            .await
            .status(),
        202
    );
    let (kind, proof) = event(&mut unrelated).await;
    assert_eq!(kind, "quipu.replicate.coverage");
    assert_eq!(proof["nonce"], challenge["nonce"]);
}

async fn assert_moved(response: Response) {
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(body["error"].as_str().unwrap().contains("moved"), "{body}");
}
