use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
};

fn counter(name: &str) -> u64 {
    quipu::metrics::metrics()
        .render(0, 0, 0, None)
        .lines()
        .find_map(|line| line.strip_prefix(name))
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

#[tokio::test]
async fn disconnected_http_query_releases_only_its_reader() {
    let (_dir, handle) = crate::tests::pooled_handle(2);
    let shared = Arc::new(handle);
    let app = axum::Router::new()
        .route("/query", axum::routing::post(crate::query))
        .with_state(shared.clone())
        .layer(axum::middleware::from_fn(
            crate::request_middleware::log_request,
        ));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut socket = TcpStream::connect(addr).await.unwrap();
    // Disjoint literals exercise the nested join without materializing a product.
    let query = format!(
        "SELECT ?x WHERE {{ VALUES ?x {{ {} }} VALUES ?x {{ {} }} }}",
        "1 ".repeat(12000),
        "2 ".repeat(12000)
    );
    let body = json!({"query":query}).to_string();
    let request = format!(
        "POST /query HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(request.as_bytes()).await.unwrap();
    let readers = &shared.readers.conns;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !readers[0].is_locked() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let control = || {
        crate::query(
            axum::extract::State(shared.clone()),
            Default::default(),
            axum::Json(json!({"query":"SELECT ?x WHERE { VALUES ?x { 42 } }"})),
        )
    };
    assert_eq!(control().await.unwrap().status(), 200);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(readers[0].is_locked());
    let cancelled = "quipu_query_cancellations_total ";
    let closed = "quipu_http_requests_total{endpoint=\"/query\",status=\"499\"} ";
    let before = (counter(cancelled), counter(closed));
    let sibling = tokio::spawn(crate::query(
        axum::extract::State(shared.clone()),
        Default::default(),
        axum::Json(
            json!({"query":format!("SELECT ?x WHERE {{ VALUES ?x {{ {} }} VALUES ?x {{ {} }} }}",
        "1 ".repeat(400), "2 ".repeat(400))}),
        ),
    ));
    tokio::time::timeout(Duration::from_secs(5), async {
        while !readers[1].is_locked() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let start = Instant::now();
    drop(socket);
    while readers[0].is_locked() {
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "reader still held after disconnect"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    eprintln!("reader released after {:?}", start.elapsed());
    assert_eq!(control().await.unwrap().status(), 200);
    let response = sibling.await.unwrap().unwrap();
    assert_eq!(response.status(), 200);
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["count"],
        0
    );
    assert!(counter(cancelled) > before.0);
    assert!(counter(closed) > before.1);
    server.abort();
}
