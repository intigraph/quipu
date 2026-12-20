//! Exercise the ordinary POST route without a socket, daemon or network.
#[path = "../../tests/support/page.rs"]
mod page;
use axum::{Router, body::to_bytes};
use serde_json::{Value, json};
use std::{sync::Arc, time::Instant};
use tower::ServiceExt;

async fn read(handle: &crate::SharedStore, query: &str, tx: i64) -> Vec<u8> {
    post(handle, json!({"query":query,"tx":tx})).await
}

async fn post(handle: &crate::SharedStore, body: Value) -> Vec<u8> {
    static NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let (key, binding) = super::test_identity();

    let nonce = NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let request = super::signed_body(
        &key,
        &binding,
        &format!("{nonce:032x}"),
        "/query",
        &[],
        body.to_string(),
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

async fn page_read(handle: &crate::SharedStore, probe: &str, query: &str, pin: i64) -> Vec<u8> {
    let stats = crate::base::status_routes()
        .with_state(handle.clone())
        .oneshot(
            axum::http::Request::get("/stats")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(stats.status().is_success());
    let info: Value =
        serde_json::from_slice(&to_bytes(stats.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert!(info["store_id"].is_string());
    let preflight = post(handle, json!({"query":probe})).await;
    let result: Value = serde_json::from_slice(&preflight).unwrap();
    assert_eq!(result["count"], 1);
    read(handle, query, pin).await
}

#[tokio::test]
async fn indexed_page_http() {
    let (store, ctx) = page::fixture(200);
    let query = &page::page_queries(true)[0];
    store
        .attestation_register(&super::test_identity().1)
        .unwrap();
    let handle = Arc::new(crate::StoreHandle::writer_only(store));
    let pin = ctx.as_of_tx.unwrap();
    let expected = page_read(&handle, "SELECT * WHERE { VALUES ?x { 1 } }", query, pin).await;
    assert_eq!(handle.read().historical_page_hits(), 1);
    assert_eq!(expected, read(&handle, query, pin).await);
    assert_eq!(handle.read().historical_page_hits(), 2);
    // An explicit selection can still replace an automatically built plan.
    let explicit = &page::queries()[0];
    assert!(handle.read().install_historical_page(explicit).unwrap());
    assert_eq!(expected, read(&handle, explicit, pin).await);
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
        .map_or_else(|| page::page_queries(true)[0].clone(), str::to_owned);
    let probe = spec["probe"]
        .as_str()
        .unwrap_or("SELECT * WHERE { VALUES ?x { 1 } }");
    let mut cases = vec![];
    for n in [14000, 140000] {
        let start = Instant::now();
        let (store, ctx) = page::build(n, term);
        eprintln!("setup n={n} elapsed={:?}", start.elapsed());
        store
            .attestation_register(&super::test_identity().1)
            .unwrap();
        if std::env::var_os("PAGE_PROFILE").is_some() {
            store.enable_statement_profile();
        }
        let mut handle = crate::StoreHandle::writer_only(store);
        handle.log_query_phases = true;
        let handle = Arc::new(handle);
        let pin = ctx.as_of_tx.unwrap();
        let head = handle.read().latest_tx_id().unwrap();
        cases.push((n, handle, [pin, head], vec![]));
    }
    let mut warm = [Vec::new(), Vec::new()];
    for round in 0..4 {
        for (size, (n, h, pins, expected)) in cases.iter_mut().enumerate() {
            eprintln!("ordinary n={n} round={round}");
            let started = Instant::now();
            let result = page_read(h, probe, &query, pins[0]).await;
            let elapsed = started.elapsed();
            assert_eq!(h.read().historical_page_hits(), round + 1);
            if round == 0 {
                expected.push(result);
            } else {
                assert_eq!(expected[0], result);
                warm[size].push(elapsed);
            }
        }
    }
    for reads in &mut warm {
        reads.sort_unstable();
    }
    assert!(
        warm[1][1] <= warm[0][1] * 2 && warm[1][1].as_secs() == 0,
        "{warm:?}"
    );
    for round in 0..3 {
        for (n, h, pins, expected) in &mut cases {
            for (i, &pin) in pins.iter().enumerate() {
                eprintln!("refresh n={n} round={round} pin={pin}");
                let hits = h.read().historical_page_hits();
                let result = page_read(h, probe, &query, pin).await;
                assert_eq!(h.read().historical_page_hits(), hits + 1);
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
                    eprintln!("control n={n} pin={pin}");
                    assert_eq!(result, read(h, &format!("{query} # control"), pin).await);
                    if i == 1 {
                        expected.push(result);
                    } else {
                        assert_eq!(expected[0], result);
                    }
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
    for (n, h, pins, expected) in &cases {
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
        eprintln!("edge n={n}");
        let result = page_read(h, probe, &query, pin).await;
        assert_eq!(h.read().historical_page_hits(), hits + 1);
        let parsed: Value = serde_json::from_slice(&result).unwrap();
        assert_eq!(
            parsed["rows"][1]["n"].to_string().trim_matches('"'),
            (*n / 100 - 1).to_string()
        );
        assert_eq!(result, read(h, &format!("{query} # control"), pin).await);
        assert_eq!(expected[0], page_read(h, probe, &query, pins[0]).await);
    }
}
