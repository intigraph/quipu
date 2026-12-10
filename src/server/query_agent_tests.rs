//! Real handler deadline attribution, isolated from global metric label budgets.
use super::*;

#[test]
fn worker_deadline_retains_declared_agent() {
    const CHILD: &str = "QUIPU_AGENT_DEADLINE_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "worker_deadline_retains_declared_agent",
                "--test-threads=1",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut store = Store::open_in_memory().unwrap();
        let turtle = (0..100)
            .map(|i| format!("<http://example.org/s{i}> <http://example.org/p> \"{i}\" ."))
            .collect::<Vec<_>>()
            .join("\n");
        quipu::rdf::ingest_rdf(
            &mut store,
            turtle.as_bytes(),
            oxrdfio::RdfFormat::Turtle,
            None,
            "2026-09-02T00:00:00Z",
            None,
            None,
        )
        .unwrap();
        store.search_config_mut().query_timeout_ms = 1;
        let shared = Arc::new(super::super::StoreHandle::writer_only(store));
        let mut headers = query_headers(
            "application/sparql-query",
            "application/sparql-results+json",
        );
        headers.insert("x-quipu-client", "seeds".parse().unwrap());
        headers.insert("x-quipu-agent", "Worker".parse().unwrap());
        let response = query_post(
            State(shared),
            headers,
            Bytes::from_static(b"SELECT ?s WHERE { ?s ?p ?o . ?a ?b ?c . ?d ?e ?f . ?g ?h ?i }"),
        )
        .await
        .expect_err("must really execute and interrupt")
        .into_response();
        assert_eq!(response.status(), axum::http::StatusCode::REQUEST_TIMEOUT);
        let text = quipu::metrics::metrics().render(0, 0, 0, None);
        assert!(
            text.contains(
                "quipu_query_agent_deadline_interrupts_total{client=\"seeds\",agent=\"worker\"} 1\n"
            ),
            "{text}"
        );
        // Direct handler invocation does not manufacture a middleware completion.
        assert!(text.contains(
            "quipu_http_agent_query_requests_total{client=\"seeds\",agent=\"worker\"} 0\n"
        ));
    });
}
