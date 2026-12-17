use super::*;
use std::sync::{Arc, Mutex};

fn capture(input: &Value, id: Option<u64>) -> (Observation, Arc<Mutex<Vec<Value>>>) {
    let records = Arc::new(Mutex::new(Vec::new()));
    let sink = records.clone();
    let observation = Observation::with_sink(
        input,
        id,
        false,
        Box::new(move |record| sink.lock().unwrap().push(record)),
    );
    (observation, records)
}

fn demo_store() -> quipu::Store {
    let mut store = quipu::Store::open_in_memory().unwrap();
    let turtle: String = (0..20_000)
        .map(|i| format!("<urn:demo:s{i}> <urn:demo:p> \"value number {i} with some padding\" .\n"))
        .collect();
    quipu::tool_knot(&mut store, &json!({"turtle": turtle})).unwrap();
    store
}

/// Run one query the way the server does: on a fresh worker thread inside an
/// allocation span, with the observation dropped on that thread. The store is
/// built on that thread before the span opens, so it is not counted.
fn observed_end(query: &'static str) -> Value {
    std::thread::spawn(move || {
        let store = demo_store();
        let _span = request_alloc::Span::begin(None);
        let (mut observation, records) = capture(&json!({"query": query}), Some(3));
        observation.dispatched();
        let result = quipu::tool_query(&store, &json!({"query": query}));
        observation.finished(result.is_ok());
        drop(result);
        drop(observation);
        records.lock().unwrap()[1].clone()
    })
    .join()
    .unwrap()
}

#[test]
fn a_large_query_reports_a_larger_peak_allocation_than_a_small_one() {
    let large = observed_end("SELECT ?s ?o WHERE { ?s <urn:demo:p> ?o }");
    let small = observed_end("ASK { <urn:demo:s1> <urn:demo:p> ?o }");
    assert_eq!(large["event"], "query_observation_end");
    assert_eq!(large["worker_outcome"], "ok");
    let large_peak = large["peak_alloc_bytes"].as_u64().unwrap();
    let small_peak = small["peak_alloc_bytes"].as_u64().unwrap();
    assert!(large_peak > small_peak, "large {large} small {small}");
    assert!(large_peak > 1 << 20, "{large}");
    assert!(
        large["alloc_bytes_total"].as_u64().unwrap() >= large_peak,
        "{large}"
    );
}

#[test]
fn an_observation_outside_a_worker_span_reports_unknown_allocation() {
    let (observation, records) = capture(&json!({"query": "ASK {}"}), Some(4));
    drop(observation);
    let end = records.lock().unwrap()[1].clone();
    assert!(end["peak_alloc_bytes"].is_null(), "{end}");
    assert!(end["alloc_bytes_total"].is_null(), "{end}");
}
