//! Runtime freeze/thaw must preserve every pooled connection's graph view.
use super::*;

const GRAPH: &str = "urn:example:window";
const TS: &str = "2026-01-01T00:00:00Z";

fn assert_pool_rows(handle: &super::super::StoreHandle, expected: usize) {
    // Hold each guard so the next acquisition must use another connection.
    let mut guards = Vec::new();
    if handle.readers.point_reserve {
        guards.push(handle.point_read());
    }
    guards.extend((0..handle.readers.ordinary_len().max(1)).map(|_| handle.read()));
    for reader in guards {
        let result = quipu::tool_query(
            &reader,
            &json!({"query": format!("SELECT ?s ?o FROM <{GRAPH}> WHERE {{ ?s <urn:example:value> ?o }}"), "verbose": true}),
        )
        .unwrap();
        assert_eq!(result["count"], expected, "{result}");
    }
}

#[test]
fn freeze_pool_keeps_rows_through_freeze_and_thaw() {
    let (dir, handle) = pooled_handle(3);
    {
        let mut writer = handle.lock();
        writer.graph_create(GRAPH).unwrap();
        quipu::tool_knot(
            &mut writer,
            &json!({"graph": GRAPH, "turtle": "<urn:example:one> <urn:example:value> \"one\" .", "timestamp": TS}),
        ).unwrap();
    }
    assert_pool_rows(&handle, 1);
    {
        let mut writer = handle.lock();
        writer
            .freeze_graph(GRAPH, dir.path().to_str().unwrap(), TS, None)
            .unwrap();
    }
    assert_pool_rows(&handle, 1);
    handle.lock().thaw_graph(GRAPH, TS, None).unwrap();
    assert_pool_rows(&handle, 1);
    quipu::tool_knot(
        &mut handle.lock(),
        &json!({"graph": GRAPH, "turtle": "<urn:example:two> <urn:example:value> \"two\" .", "timestamp": TS}),
    ).unwrap();
    assert_pool_rows(&handle, 2);
}

#[test]
fn freeze_pool_failed_sync_uses_composed_writer() {
    let (dir, handle) = pooled_handle(2);
    let report = {
        let mut writer = handle.lock();
        writer.graph_create(GRAPH).unwrap();
        quipu::tool_knot(
            &mut writer,
            &json!({"graph": GRAPH,
            "turtle": "<urn:example:one> <urn:example:value> \"one\" .",
            "timestamp": TS}),
        )
        .unwrap();
        writer
            .freeze_graph(GRAPH, dir.path().to_str().unwrap(), TS, None)
            .unwrap()
    };
    // The writer still owns its open pack. New readers cannot mount it.
    std::fs::rename(&report.path, format!("{}.moved", report.path)).unwrap();
    let reader = handle.read();
    let result = quipu::tool_query(
        &reader,
        &json!({"query": format!(
            "SELECT ?s FROM <{GRAPH}> WHERE {{ ?s <urn:example:value> ?o }}"
        )}),
    )
    .unwrap();
    assert_eq!(
        result["count"], 1,
        "sync failure must not silently empty the graph: {result}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn freeze_pool_transition_waits_for_active_readers() {
    let (dir, mut handle) = pooled_handle(3);
    handle.readers.reserve_point_reads(true);
    {
        let mut writer = handle.lock();
        writer.graph_create(GRAPH).unwrap();
        quipu::tool_knot(
            &mut writer,
            &json!({"graph": GRAPH,
            "turtle": "<urn:example:one> <urn:example:value> \"one\" .",
            "timestamp": TS}),
        )
        .unwrap();
    }
    let handle = Arc::new(handle);
    for freezing in [true, false] {
        let holding = handle.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let reader = holding.point_read();
            ready_tx.send(()).unwrap();
            release_rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            quipu::tool_query(
                &reader,
                &json!({"query": format!(
                    "SELECT ?s FROM <{GRAPH}> WHERE {{ ?s <urn:example:value> ?o }}"
                )}),
            )
            .unwrap()
        });
        ready_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let state = handle.clone();
        let out = dir.path().to_str().unwrap().to_owned();
        let mut transition = tokio::spawn(async move {
            let input = axum::Json(json!({"graph": GRAPH, "out_dir": out, "timestamp": TS}));
            if freezing {
                super::super::tools::graph_freeze(State(state), Default::default(), None, input)
                    .await
            } else {
                super::super::tools::graph_thaw(State(state), Default::default(), None, input).await
            }
        });
        let early = tokio::time::timeout(std::time::Duration::from_secs(2), &mut transition).await;
        release_tx.send(()).unwrap();
        let result = holder.join().unwrap();
        assert_eq!(
            result["count"], 1,
            "an acquired reader must keep its rows: {result}"
        );
        assert!(early.is_err(), "transition must wait for active readers");
        let _ = tokio::time::timeout(std::time::Duration::from_secs(10), transition)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        // Inspect BEFORE read() can lazily repair anything. This pins eager
        // propagation to every pool connection, including the point reserve.
        for connection in &handle.readers.conns {
            assert_eq!(connection.lock().attachments().len(), usize::from(freezing));
        }
        assert_pool_rows(&handle, 1);
    }
}
