//! Exercise the HTTP credential boundary as well as cursor authorization.
use super::*;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
    response::Response,
};
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tower::ServiceExt;

fn app(store: &SharedStore, fixture: &Fixture) -> Router {
    let legacy =
        std::path::Path::new(&fixture.profile.credentials_file).with_file_name("legacy.json");
    std::fs::write(
        &legacy,
        json!({"version":1, "credentials":[{
            "credential_id":"legacy", "principal":"urn:standby", "audience":"quipu",
            "token_sha256":format!("{:x}", Sha256::digest(b"legacy"))
        }]})
        .to_string(),
    )
    .unwrap();
    let config = quipu::config::ServerConfig {
        auth_token: Some("server".into()),
        replication_credentials_file: Some(legacy.display().to_string()),
        scoped_replication: Some(fixture.profile.clone()),
        ..Default::default()
    };
    crate::auth_guard::layer(
        crate::feed_stream::routes()
            .route("/update", axum::routing::post(|| async { "write reached" }))
            .with_state(store.clone()),
        crate::auth_guard::Config {
            auth_policy: crate::auth::bearer_policy(&config),
            session_keys: Default::default(),
            attest_store: store.clone(),
            replica_config: None,
            read_only: false,
            is_relay: false,
            scoped_enabled: false,
        },
    )
}

async fn request(app: &Router, method: &str, path: &str, token: &str) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("Authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_scoped_replication_can_enter_feeds_beside_server_readers() {
    let mut fixture = Fixture::new();
    fixture.grant_root();
    let store = shared();
    let app = app(&store, &fixture);
    for path in ["/events/stream", "/changes/stream", "/feed/ws"] {
        assert_eq!(
            request(&app, "GET", path, "legacy").await.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            request(&app, "POST", path, "first").await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        request(&app, "POST", "/update", "first").await.status(),
        StatusCode::UNAUTHORIZED
    );
    for path in ["/events/stream", "/changes/stream"] {
        assert_eq!(
            request(&app, "GET", path, "server").await.status(),
            StatusCode::OK
        );
        for query in [
            String::new(),
            format!("?graph={ROOT}"),
            format!("?graph={WITHHELD}"),
        ] {
            let url = format!("{path}{query}");
            assert_eq!(
                request(&app, "GET", &url, "first").await.status(),
                StatusCode::FORBIDDEN,
                "{url}"
            );
        }
        let duplicate = format!("{path}?graph={WITHHELD}&graph={GRANTED}");
        assert_eq!(
            request(&app, "GET", &duplicate, "first").await.status(),
            StatusCode::BAD_REQUEST
        );
        let response = request(&app, "GET", &format!("{path}?graph={GRANTED}"), "first").await;
        assert_eq!(response.status(), StatusCode::OK);
        let mut stream = response.into_body().into_data_stream();
        let frame = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let text = std::str::from_utf8(&frame).unwrap();
        assert!(text.contains("urn:granted:seed"), "{text}");
        assert!(!text.contains("urn:withheld"), "{text}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sse_rechecks_after_headers_and_resumes_after_regrant() {
    let mut fixture = Fixture::new();
    let store = shared();
    let app = app(&store, &fixture);
    let start = store.read().latest_tx_id().unwrap();
    let first = write(&store, GRANTED, "urn:first");
    let url = |since| format!("/changes/stream?graph={GRANTED}&since={since}");
    let response = request(&app, "GET", &url(start), "first").await;
    let mut stream = response.into_body().into_data_stream();
    let text = |bytes: axum::body::Bytes| String::from_utf8(bytes.to_vec()).unwrap();
    let frame = async |stream: &mut axum::body::BodyDataStream| {
        tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .unwrap()
            .map(|b| text(b.unwrap()))
    };
    assert!(frame(&mut stream).await.unwrap().contains("urn:first"));
    fixture.set_revoked(true);
    write(&store, GRANTED, "urn:second");
    let error = frame(&mut stream).await.unwrap();
    assert!(
        error.contains(REVOKED) && !error.contains("urn:second"),
        "{error}"
    );
    assert!(frame(&mut stream).await.is_none());
    fixture.set_revoked(false);
    let response = request(&app, "GET", &url(first), "first").await;
    assert!(
        frame(&mut response.into_body().into_data_stream())
            .await
            .unwrap()
            .contains("urn:second")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ws_scoped_fluent_revocation_and_resume_on_one_connection() {
    let mut fixture = Fixture::new();
    fixture.grant_root();
    let store = shared();
    let app = app(&store, &fixture);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut req = format!("ws://{addr}/feed/ws")
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("Authorization", "Bearer first".parse().unwrap());
    let mut socket = tokio_tungstenite::connect_async(req).await.unwrap().0;
    let wait = Duration::from_secs(5);
    let duplicate = format!(
        r#"{{"op":"subscribe","sub":"dup","feed":"events","graph":"{WITHHELD}","graph":"{GRANTED}"}}"#
    );
    socket.send(Message::Text(duplicate.into())).await.unwrap();
    assert_eq!(
        next(&mut socket, wait).await.unwrap()["event"],
        "quipu.error"
    );
    for (sub, graph) in [
        ("root", json!(ROOT)),
        ("other", json!(WITHHELD)),
        ("missing", Json::Null),
        ("many", json!([GRANTED, WITHHELD])),
    ] {
        send(
            &mut socket,
            json!({"op":"subscribe","sub":sub,"feed":"events","graph":graph}),
        )
        .await;
        let result = next(&mut socket, wait).await.unwrap();
        assert_eq!(result["sub"], sub);
        assert_eq!(result["event"], "quipu.error");
    }
    let subscribe = |sub: &str, since| json!({"op":"subscribe","sub":sub,"feed":"fluent","graph":GRANTED,"fluent":COUNT,"since":since});
    let start = store.read().latest_tx_id().unwrap();
    let first = add(&store, GRANTED, COUNT, "one", 1);
    send(&mut socket, subscribe("first", start)).await;
    let delivered = next(&mut socket, wait).await.unwrap();
    assert_eq!(delivered["event"], "quipu.fluent");
    assert_eq!(delivered["id"], first.to_string());
    fixture.set_revoked(true);
    let second = add(&store, GRANTED, COUNT, "two", 2);
    let error = next(&mut socket, wait).await.unwrap();
    assert_eq!(error["data"], REVOKED);
    assert_eq!(error["last"], first);
    assert!(error.get("id").is_none());
    fixture.set_revoked(false);
    send(&mut socket, subscribe("again", first)).await;
    let resumed = next(&mut socket, wait).await.unwrap();
    assert_eq!(resumed["sub"], "again");
    assert_eq!(resumed["id"], second.to_string());
}
