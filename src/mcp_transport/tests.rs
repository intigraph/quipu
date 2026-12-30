use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_http_listener_observes_socket_not_forwarded_headers() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn inspect(request: axum::extract::Request) -> String {
        let peer = request
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|info| info.0);
        crate::request_usage::with_request_context("{}".into(), peer, None)
    }

    let reservation = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reservation.local_addr().unwrap();
    drop(reservation);
    let server = tokio::spawn(async move {
        serve(
            Router::new().route("/peer", axum::routing::get(inspect)),
            &[],
            vec![],
            &address.to_string(),
            "unused",
        )
        .await;
    });
    let mut socket = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Ok(socket) = tokio::net::TcpStream::connect(address).await {
                break socket;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("private listener did not start");
    let expected = socket.local_addr().unwrap().to_string();
    socket
        .write_all(b"GET /peer HTTP/1.1\r\nHost: fixture\r\nX-Forwarded-For: claimed-peer\r\nX-Quipu-Host: claimed-host\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut response = String::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        socket.read_to_string(&mut response),
    )
    .await
    .unwrap()
    .unwrap();
    server.abort();
    let body = response.split_once("\r\n\r\n").unwrap().1;
    let record: Value = serde_json::from_str(body).unwrap();
    assert_eq!(record["transport_peer"], expected);
    assert_eq!(record["transport_peer_source"], "socket");
    assert!(!body.contains("claimed-peer"));
    assert!(!body.contains("claimed-host"));
}

#[test]
fn every_advertised_tool_has_a_classified_registered_route() {
    let source = include_str!("../server.rs");
    for tool in crate::tool_definitions() {
        let name = tool["name"].as_str().unwrap();
        let (_, path) = endpoint(name);
        assert!(
            crate::http_auth::WRITE_ENDPOINTS.contains(&path.as_str())
                || crate::http_auth::READ_ENDPOINTS.contains(&path.as_str()),
            "{name}: {path}"
        );
        // Some endpoints are registered in separate router modules.
        assert!(
            source.contains(&format!("\"{path}\""))
                || include_str!("../server/align.rs").contains(&format!("\"{path}\""))
                || include_str!("../server/mapping.rs").contains(&format!("\"{path}\""))
                || include_str!("../server/mini_recovery.rs").contains(&format!("\"{path}\""))
                || include_str!("../server/merge_decisions.rs").contains(&format!("\"{path}\""))
                || include_str!("../server/snapshot_upload.rs").contains(&format!("\"{path}\""))
                || include_str!("../server/publication.rs").contains(&format!("\"{path}\""))
                || include_str!("../server/predicate_cas.rs").contains(&format!("\"{path}\""))
                || include_str!("../server/base.rs").contains(&format!("\"{path}\""))
                || include_str!("../server/graph_backfill.rs").contains(&format!("\"{path}\""))
                || include_str!("../query_endpoint/routes.rs").contains(&format!("\"{path}\"")),
            "{name}: {path}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn readiness_callback_runs_after_bind_and_does_not_block_http() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let reservation = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reservation.local_addr().unwrap();
    drop(reservation);
    let bound = Arc::new(AtomicBool::new(false));
    let witnessed = bound.clone();
    let server = tokio::spawn(async move {
        serve_with_ready(
            Router::new().route("/ready", axum::routing::get(|| async { "ready" })),
            &[],
            vec![],
            &address.to_string(),
            "unused",
            move || {
                assert!(
                    std::net::TcpStream::connect(address).is_ok(),
                    "maintenance callback ran before bind"
                );
                witnessed.store(true, Ordering::SeqCst);
            },
        )
        .await;
    });
    let mut socket = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Ok(socket) = tokio::net::TcpStream::connect(address).await {
                break socket;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    socket
        .write_all(b"GET /ready HTTP/1.1\r\nHost: fixture\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut response = String::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        socket.read_to_string(&mut response),
    )
    .await
    .unwrap()
    .unwrap();
    server.abort();
    assert!(bound.load(Ordering::SeqCst));
    assert!(
        response.ends_with("ready"),
        "HTTP must serve after callback"
    );
}

#[tokio::test]
async fn invalid_stdio_credential_refuses_before_readiness_work() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("empty-token");
    std::fs::write(&path, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let mut called = false;
    let result = McpServer::new(Router::new())
        .stdio_with_ready(Some(&path), || called = true)
        .await;
    assert!(result.is_err());
    assert!(!called, "invalid credential must not start readiness work");
}

#[tokio::test]
async fn native_http_attribution_is_request_local() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let app = Router::new().route(
        "/query",
        axum::routing::post(move |headers: HeaderMap| async move {
            tx.send(headers).unwrap();
            "{}"
        }),
    );
    let router = http_router(app, vec!["https://example.org".into()]);
    let oversized = "x".repeat(65);
    for (agents, expected) in [
        (vec!["Test.bot_1-2"], Some("Test.bot_1-2")),
        (vec![], None),
        (vec!["bad name"], None),
        (vec!["first", "second"], None),
        (vec!["first,second"], None),
        (vec![oversized.as_str()], None),
    ] {
        let mut request = Request::post("/mcp")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("x-quipu-client", "override")
            .header("x-quipu-task", "sample-task")
            .header("x-forwarded-user", "ignored");
        for agent in agents {
            request = request.header("x-quipu-agent", agent);
        }
        let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"quipu_query","arguments":{"query":"ASK {}"}}});
        let response = router
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        axum::body::to_bytes(response.into_body(), 65536)
            .await
            .unwrap();
        let headers = rx.try_recv().unwrap();
        assert_eq!(headers["x-quipu-client"], "native-mcp");
        assert_eq!(headers["x-quipu-task"], "sample-task");
        assert_eq!(
            headers.get("x-quipu-agent").map(|v| v.to_str().unwrap()),
            expected
        );
        assert!(!headers.contains_key("x-forwarded-user"));
        assert!(!headers.contains_key("authorization"));
    }
}

#[tokio::test]
async fn native_http_attribution_preflight_requires_allowed_origin() {
    let router = http_router(Router::new(), vec!["https://example.org".into()]);
    for (origin, status) in [("https://example.org", 200), ("https://other.example", 403)] {
        let request = Request::builder()
            .method(Method::OPTIONS)
            .uri("/mcp")
            .header("origin", origin)
            .header("access-control-request-method", "POST")
            .header(
                "access-control-request-headers",
                "x-quipu-agent,x-quipu-task",
            )
            .body(Body::empty())
            .unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), status);
        if status == 200 {
            let allowed = response.headers()["access-control-allow-headers"]
                .to_str()
                .unwrap();
            for name in ["x-quipu-agent", "x-quipu-task"] {
                assert!(allowed.split(',').any(|v| v.trim() == name));
            }
        }
    }
}

#[test]
fn native_query_pause_is_isolated_to_one_published_tool() {
    let tools = crate::tool_definitions();
    let callers: Vec<_> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .filter(|name| endpoint(name).1 == "/query")
        .collect();
    assert_eq!(callers, ["quipu_query"]);
    assert_eq!(endpoint("quipu_query").0, Method::POST);
    assert_eq!(endpoint("quipu_ask").1, "/ask");
    assert_eq!(endpoint("quipu_search").1, "/search");
}
