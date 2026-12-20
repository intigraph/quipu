//! Exercise the ordinary POST route without a socket, daemon or network.
#[path = "../../tests/support/page.rs"]
mod page;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Instant};
use tower::ServiceExt;

async fn read(handle: &crate::SharedStore, query: &str, tx: i64) -> Vec<u8> {
    let response = Router::new()
        .merge(crate::query_endpoint::routes())
        .with_state(handle.clone())
        .layer(axum::middleware::from_fn(
            crate::request_middleware::log_request,
        ))
        .oneshot(
            Request::post("/query")
                .header("content-type", "application/json")
                .body(Body::from(json!({"query":query,"tx":tx}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    assert!(
        status.is_success(),
        "{status}: {}",
        String::from_utf8_lossy(&body)
    );
    body.to_vec()
}

#[tokio::test]
async fn indexed_page_http() {
    let (store, ctx) = page::fixture(200);
    let query = &page::queries()[0];
    let handle = Arc::new(crate::StoreHandle::writer_only(store));
    let pin = ctx.as_of_tx.unwrap();
    let expected = read(&handle, query, pin).await;
    assert!(handle.read().install_historical_page(query).unwrap());
    assert_eq!(expected, read(&handle, query, pin).await);
    assert_eq!(handle.read().historical_page_hits(), 1);
}

#[tokio::test]
#[ignore = "release profile of the ordinary pinned HTTP route"]
async fn indexed_page_scale() {
    let spec: Value = std::env::var("PAGE_FIXTURE")
        .ok()
        .map(|path| serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap())
        .unwrap_or_default();
    let term = |s: &str| spec["terms"][s].as_str().unwrap_or(s).to_string();
    let query = spec["query"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| page::queries()[0].clone());
    let mut cases = vec![];
    for n in [14000, 140000] {
        let start = Instant::now();
        let (mut store, ctx) = page::build(n, term);
        eprintln!("setup n={n} elapsed={:?}", start.elapsed());
        store.enable_statement_profile();
        store.search_config_mut().query_timeout_ms = 120000;
        let mut handle = crate::StoreHandle::writer_only(store);
        handle.log_query_phases = true;
        let handle = Arc::new(handle);
        let pin = ctx.as_of_tx.unwrap();
        let head = handle.read().latest_tx_id().unwrap();
        cases.push((n, handle, [pin, head], vec![]));
    }
    for round in 0..3 {
        for (n, h, pins, expected) in &mut cases {
            for (i, &pin) in pins.iter().enumerate() {
                eprintln!("baseline n={n} round={round} pin={pin}");
                let result = read(h, &query, pin).await;
                if round == 0 {
                    let parsed: Value = serde_json::from_slice(&result).unwrap();
                    assert_eq!(parsed["count"], 28);
                    let rows = parsed["rows"].as_array().unwrap();
                    assert_eq!(
                        rows[0]["total"].to_string().trim_matches('"'),
                        (if i == 0 { *n / 10 } else { *n / 10 - 1 }).to_string()
                    );
                    for (block, id) in
                        rows[1..]
                            .chunks(9)
                            .zip(if i == 0 { [15, 45, 75] } else { [45, 75, 105] })
                    {
                        assert_eq!(block[0]["s"], format!("urn:r{id}"));
                    }
                    expected.push(result);
                } else {
                    assert_eq!(expected[i], result)
                }
            }
        }
    }
    for (n, h, _, _) in &cases {
        let start = Instant::now();
        assert!(h.read().install_historical_page(&query).unwrap());
        eprintln!("index n={n} elapsed={:?}", start.elapsed());
    }
    for round in 0..3 {
        for (n, h, pins, expected) in &cases {
            for (i, &pin) in pins.iter().enumerate() {
                for phase in ["changed", "warm"] {
                    eprintln!("indexed n={n} round={round} pin={pin} phase={phase}");
                    let hits = h.read().historical_page_hits();
                    let result = read(h, &query, pin).await;
                    assert_eq!(h.read().historical_page_hits(), hits + 1);
                    assert_eq!(expected[i], result);
                }
            }
        }
    }
}
