use super::*;
use crate::protection::COVERAGE;

fn app(store: &SharedStore) -> Router {
    crate::protected_app(
        crate::api_routes(),
        &crate::process_pool::in_process(),
        true,
        None,
        store.clone(),
        crate::auth_guard::Config {
            auth_policy: quipu::http_auth::BearerPolicy::new(
                None,
                None,
                None,
                quipu::time::epoch_secs(),
            )
            .unwrap(),
            session_keys: Default::default(),
            attest_store: store.clone(),
            replica_config: None,
            read_only: false,
            is_relay: false,
            scoped_enabled: false,
        },
    )
    .with_state(store.clone())
}

async fn send(app: &Router, path: &str, input: Value, status: StatusCode) -> Value {
    let request = if input.is_null() {
        Request::get(path).body(Body::empty())
    } else {
        Request::post(path)
            .header("content-type", "application/json")
            .body(Body::from(input.to_string()))
    };
    let response = app.clone().oneshot(request.unwrap()).await.unwrap();
    assert_eq!(response.status(), status, "{path}");
    if status == StatusCode::OK {
        assert_eq!(response.headers()["x-quipu-coverage"], COVERAGE);
        if path.contains("/stream") {
            return Value::Null;
        }
    }
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    if status == StatusCode::OK {
        assert_eq!(body["coverage"], COVERAGE);
    } else {
        assert_eq!(body["outcome"], "incomplete-read");
    }
    body
}

#[tokio::test]
async fn local_reader_admitted_catalog_without_central_reads() {
    let f = fx();
    let state = &f.legacy;
    assert!(state.central_reads.get().is_none());
    assert!(state.local_catalog.set(f.catalog.clone()).is_ok());
    {
        let mut s = state.writer.lock();
        quipu::tool_knot(&mut s, &json!({"turtle":"<urn:r> <urn:p> \"root\" ."})).unwrap();
        let d = quipu::store::Datum {
            entity: s.intern("urn:l").unwrap(),
            attribute: s.intern("urn:p").unwrap(),
            value: quipu::Value::Str("local".into()),
            valid_from: "2026-01-01T00:00:00Z".into(),
            valid_to: None,
            op: quipu::Op::Assert,
        };
        let g = s.registered_graph_id(LEG).unwrap().unwrap();
        s.transact_to_graph(&[d], "2026-01-01T00:00:00Z", None, None, g)
            .unwrap();
        let def = quipu::config::ProjectionConfig {
            validity: false,
            name: "facts".into(),
            key: "urn:p".into(),
            columns: vec![quipu::config::ProjectionColumnConfig {
                name: "text".into(),
                predicate: "urn:text".into(),
                time: false,
                equals: None,
            }],
        };
        s.set_projection_defs(vec![def.clone()]);
        s.install_projections(&[def]).unwrap();
    }
    let app = app(state);
    let ok = StatusCode::OK;
    let refused = StatusCode::SERVICE_UNAVAILABLE;
    let response = app
        .clone()
        .oneshot(
            Request::post("/ask")
                .header("content-type", "application/json")
                .body(Body::from(json!({"name":"list"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), ok);
    for graph in [LEG, "ROOT"] {
        let page = send(&app, &format!("/changes?graph={graph}"), Value::Null, ok).await;
        assert_eq!(page["records"][0]["graph"], graph);
        send(
            &app,
            &format!("/changes/stream?graph={graph}&since=0"),
            Value::Null,
            ok,
        )
        .await;
    }
    send(&app, "/changes", Value::Null, ok).await;
    send(&app, "/events", Value::Null, ok).await;
    send(&app, &format!("/events/graph?graph={LEG}"), Value::Null, ok).await;
    send(
        &app,
        &format!("/events/stream?graph={LEG}&since=0"),
        Value::Null,
        ok,
    )
    .await;
    send(&app, "/events/stream?since=0", Value::Null, ok).await;
    send(&app, "/projections", json!({"action":"list"}), ok).await;
    for graph in [Value::Null, json!(LEG)] {
        let page = send(
            &app,
            "/projections",
            json!({"action":"aggregate","name":"facts","group_by":"key","graph":graph}),
            ok,
        )
        .await;
        assert_eq!(page["total"], 1);
    }
    for path in [
        "/changes",
        "/changes/stream",
        "/events/graph",
        "/events/stream",
        "/feed/ws",
    ] {
        let body = send(&app, &format!("{path}?%67raph={EPH}"), Value::Null, refused).await;
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .contains(&format!("owner {P}"))
        );
    }
    for input in [
        json!({"action":"rows","graph":Q}),
        json!({"action":"aggregate","graphs":[LEG, Q]}),
    ] {
        let body = send(&app, "/projections", input, refused).await;
        assert!(body["error"].as_str().unwrap().contains(Q));
    }
    let mut old =
        json!({"records":[{"graph":P,"tx":2,"sequence":0},{"graph":LEG,"tx":2,"sequence":1}]});
    crate::protection::local_changes(state, &mut old);
    assert_eq!(old["records"], json!([{"graph":LEG,"tx":2,"sequence":0}]));
}

#[tokio::test]
async fn local_reader_socket_checks_each_subscription() {
    use futures::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let f = fx();
    assert!(f.legacy.local_catalog.set(f.catalog.clone()).is_ok());
    quipu::tool_knot(
        &mut f.legacy.writer.lock(),
        &json!({"turtle":"<urn:r> <urn:p> \"root\" ."}),
    )
    .unwrap();
    let router = app(&f.legacy);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (mut socket, response) = tokio_tungstenite::connect_async(format!("ws://{addr}/feed/ws"))
        .await
        .unwrap();
    assert_eq!(response.headers()["x-quipu-coverage"], COVERAGE);
    for graph in [json!(EPH), Value::Null] {
        let mut request = json!({"op":"subscribe","sub":"test","feed":"changes","since":0});
        if !graph.is_null() {
            request["graph"] = graph.clone();
        }
        socket
            .send(Message::Text(request.to_string().into()))
            .await
            .unwrap();
        let frame = tokio::time::timeout(std::time::Duration::from_secs(5), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let body: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        if graph.is_null() {
            assert_eq!(body["event"], "quipu.changes");
            assert_eq!(body["coverage"], COVERAGE);
            let page: Value = serde_json::from_str(body["data"].as_str().unwrap()).unwrap();
            assert_eq!(page["records"][0]["graph"], "ROOT");
            assert_eq!(page["coverage"], COVERAGE);
        } else {
            assert_eq!(body["event"], "quipu.error");
            assert!(
                body["data"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("owner {P}"))
            );
        }
    }
}

/// A reader of every graph from an old cursor, over transactions that are all
/// of a moved graph: a small one and one over the page budget. The pull answers
/// them without records, and the stream passes over both to the next local one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_records_of_a_moved_graph_are_passed_over_at_any_size() {
    use futures::StreamExt as _;
    let over = quipu::store::changes::PAGE_MAX_ROWS + 1;
    let write = |s: &mut Store, graph: &str, tag: &str, rows: usize| {
        let datums = crate::feed::page::tests::facts(s, tag, rows, "v");
        let g = s.registered_graph_id(graph).unwrap().unwrap();
        s.transact_to_graph(&datums, "2026-01-01T00:00:00Z", None, None, g)
            .unwrap()
    };
    let (mut since, mut small, mut big, mut local) = (0, 0, 0, 0);
    let f = fx_with(|s| {
        since = s.latest_tx_id().unwrap();
        small = write(s, P, "small", 1);
        big = write(s, P, "big", over);
        local = write(s, LEG, "local", over);
    });
    let state = &f.legacy;
    assert!(state.local_catalog.set(f.catalog.clone()).is_ok());
    let app = app(state);
    let pull = |since: i64| {
        let request = Request::get(format!("/changes?since={since}"));
        let app = app.clone();
        async move {
            let response = app.oneshot(request.body(Body::empty()).unwrap()).await;
            let body = response.unwrap().into_body();
            let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
            let page: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(page["coverage"], COVERAGE);
            let records = page["records"].as_array().unwrap().clone();
            (page["next_tx"].as_i64().unwrap(), records)
        }
    };
    assert_eq!(pull(since).await, (small, vec![]));
    assert_eq!(pull(small).await, (big, vec![]));
    let (next, records) = pull(big).await;
    assert_eq!((next, records.len()), (local, over));
    assert!(records.iter().enumerate().all(|(i, r)| r["sequence"] == i));

    let request = Request::get(format!("/changes/stream?since={since}"));
    let response = app.oneshot(request.body(Body::empty()).unwrap()).await;
    let mut body = response.unwrap().into_body().into_data_stream();
    let first = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        loop {
            let frame = body.next().await.unwrap().unwrap();
            let frame = String::from_utf8(frame.to_vec()).unwrap();
            if !frame.starts_with(':') {
                return frame;
            }
        }
    })
    .await
    .expect("the stream reaches the local transaction");
    assert!(first.contains("quipu.changes.begin"), "{first}");
    assert!(first.contains(&format!("\"source_tx\":{local}")), "{first}");
}
