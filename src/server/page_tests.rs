//! Exercise the ordinary POST route without a socket, daemon or network.
#[path = "../../tests/support/page.rs"]
mod page;
use axum::{Router, body::to_bytes};
use serde_json::{Value, json};
use std::{sync::Arc, time::Instant};
use tower::ServiceExt;

async fn read(handle: &crate::SharedStore, query: &str, tx: i64) -> Vec<u8> {
    static NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let (key, binding) = super::test_identity();

    let nonce = NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let request = super::signed_body(
        &key,
        &binding,
        &format!("{nonce:032x}"),
        "/query",
        &[],
        json!({"query":query,"tx":tx}).to_string(),
    );
    let verify = handle.clone();
    let response = Router::new()
        .merge(crate::query_endpoint::routes())
        .with_state(handle.clone())
        .layer(axum::middleware::from_fn(move |req, next| {
            super::super::handle(verify.clone(), false, req, next)
        }))
        .layer(axum::middleware::from_fn(
            crate::request_middleware::log_request,
        ))
        .oneshot(request)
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
    store
        .attestation_register(&super::test_identity().1)
        .unwrap();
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
        .map_or_else(Value::default, |path| {
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
        });
    let term = |s: &str| spec["terms"][s].as_str().unwrap_or(s).to_string();
    let query = spec["query"]
        .as_str()
        .map_or_else(|| page::queries()[0].clone(), str::to_owned);
    let mut cases = vec![];
    for n in [14000, 140000] {
        let start = Instant::now();
        let (mut store, ctx) = page::build(n, term);
        eprintln!("setup n={n} elapsed={:?}", start.elapsed());
        store
            .attestation_register(&super::test_identity().1)
            .unwrap();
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
                        let expected_count = *n / 100;
                        assert_eq!(
                            block[0]["n"].to_string().trim_matches('"'),
                            expected_count.to_string()
                        );
                    }
                    expected.push(result);
                } else {
                    assert_eq!(expected[i], result);
                }
            }
        }
    }
    if let Some(stages) = spec["stages"].as_array() {
        for (n, h, pins, _) in &cases {
            for (stage, q) in stages.iter().enumerate() {
                eprintln!("stage n={n} stage={stage}");
                read(h, q.as_str().unwrap(), pins[0]).await;
            }
        }
    }
    let mut first_reads = [Vec::new(), Vec::new()];
    for round in 0..3 {
        for (size, (n, h, pins, expected)) in cases.iter().enumerate() {
            {
                let start = Instant::now();
                let span = crate::query_usage::request_alloc::Span::begin(None);
                assert!(h.read().install_historical_page(&query).unwrap());
                eprintln!("build peak={:?}", span.usage().map(|u| u.peak_alloc_bytes));
                eprintln!("index n={n} round={round} elapsed={:?}", start.elapsed());
            }
            for (i, &pin) in pins.iter().enumerate() {
                for phase in ["changed", "warm"] {
                    eprintln!("indexed n={n} round={round} pin={pin} phase={phase}");
                    let hits = h.read().historical_page_hits();
                    let started = Instant::now();
                    let result = read(h, &query, pin).await;
                    if phase == "changed" {
                        first_reads[size].push(started.elapsed());
                    }
                    assert_eq!(h.read().historical_page_hits(), hits + 1);
                    assert_eq!(expected[i], result);
                }
            }
        }
    }

    // Keep a broad wall-time tripwire even when statement row counts
    // hide an index range scan that filters out almost every row.
    for reads in &mut first_reads {
        reads.sort_unstable();
    }
    assert!(
        first_reads[1][3] < first_reads[0][3] * 4,
        "pin refresh scaled with the corpus: {first_reads:?}"
    );
    for (n, h, _, _) in &cases {
        let mut writer = h.lock();
        let graph = writer.lookup(&term("urn:a")).unwrap().unwrap();
        let date = "2025-03-01T00:00:00Z";
        let change = quipu::Datum {
            entity: writer.lookup("urn:r145").unwrap().unwrap(),
            attribute: writer.lookup(&term("urn:e0")).unwrap().unwrap(),
            value: quipu::Value::Ref(writer.lookup("urn:r45").unwrap().unwrap()),
            op: quipu::Op::Retract,
            valid_from: date.into(),
            valid_to: None,
        };
        let start = Instant::now();
        let pin = writer
            .transact_to_graph(&[change], date, None, None, graph)
            .unwrap();
        eprintln!("write n={n} elapsed={:?}", start.elapsed());
        drop(writer);
        let hits = h.read().historical_page_hits();
        let result = read(h, &query, pin).await;
        assert_eq!(h.read().historical_page_hits(), hits + 1);
        let parsed: Value = serde_json::from_slice(&result).unwrap();
        assert_eq!(
            parsed["rows"][1]["n"].to_string().trim_matches('"'),
            (*n / 100 - 1).to_string()
        );
        assert_eq!(result, read(h, &format!("{query} # control"), pin).await);
    }
}
