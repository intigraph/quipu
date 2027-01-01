//! Every POST outside the write fence that can name a graph, by its route.
//!
//! The first sweep went by tool function and missed a handler that calls past
//! it, so each request here goes over HTTP. Each one must answer on the file
//! before the server is told of the move: a request that fails for another
//! reason would prove nothing.
use super::*;

fn construct(dataset: &str, pattern: &str) -> Json {
    json!({"format":"ntriples",
           "construct":format!("CONSTRUCT {{ ?s ?p ?o }} {dataset} WHERE {{ {pattern} }}")})
}

fn exports(graph: &str) -> Vec<Json> {
    vec![
        json!({"format":"ntriples","graph":graph}),
        construct("", &format!("GRAPH <{graph}> {{ ?s ?p ?o }}")),
        construct(&format!("FROM <{graph}>"), "?s ?p ?o"),
    ]
}

async fn send_json(fx: &Fx, path: &str, body: &Json) -> (StatusCode, String) {
    let request = Request::post(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = fx.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

async fn refused(fx: &Fx, path: &str, input: &Json) {
    let (status, body) = send_json(fx, path, input).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{path} {input}: {body}");
    let body: Json = serde_json::from_str(&body).unwrap();
    assert_eq!(body["code"], "graph_moved", "{path} {input}: {body}");
    assert_eq!(body["graph"], MOVED, "{path} {input}: {body}");
}

#[tokio::test]
async fn an_export_never_downloads_the_frozen_copy() {
    let unbounded = construct("", "GRAPH ?g { ?s ?p ?o }");
    let (before, after) = (fx(false), fx(true));
    let held = format!("<urn:item:p> <{LABEL}> \"Harbor p\" .\n");
    let stayed = format!("<urn:item:q> <{LABEL}> \"Harbor q\" .\n");
    for input in exports(MOVED) {
        let answer = send_json(&before, "/export", &input).await;
        assert_eq!(answer, (StatusCode::OK, held.clone()), "{input}");
        refused(&after, "/export", &input).await;
    }
    let (status, body) = send_json(&before, "/export", &unbounded).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains(&held), "{body}");
    refused(&after, "/export", &unbounded).await;

    for fx in [&before, &after] {
        for input in exports(STAYED) {
            let answer = send_json(fx, "/export", &input).await;
            assert_eq!(answer, (StatusCode::OK, stayed.clone()), "{input}");
        }
        for input in [json!({"format":"ntriples"}), construct("", "?s ?p ?o")] {
            let (status, body) = send_json(fx, "/export", &input).await;
            assert_eq!(status, StatusCode::OK, "{input}: {body}");
            assert!(!body.contains("Harbor"), "{input}: {body}");
        }
    }
}

/// The store refuses here. A server with graph sets stops the request earlier,
/// at the catalog check that `local_feed_tests` covers.
#[tokio::test]
async fn projections_of_a_moved_graph_are_refused() {
    let named = |graph: &str| {
        vec![
            json!({"action":"rows","name":"labels","graph":graph}),
            json!({"action":"rows","name":"labels","graphs":[graph]}),
            json!({"action":"aggregate","name":"labels","graph":graph}),
            json!({"action":"summary","name":"labels","graph":graph,"dimensions":["key"]}),
            json!({"action":"validity","name":"labels","graph":graph}),
        ]
    };
    let both = json!({"action":"aggregate","name":"labels","graphs":[STAYED, MOVED]});
    let (before, after) = (fx(false), fx(true));
    let (_, rows) = post(&before, "/projections", named(MOVED)[0].clone()).await;
    assert_eq!(rows["rows"][0]["key"], "Harbor p", "{rows}");
    for input in named(MOVED).into_iter().chain([both]) {
        let (status, body) = send_json(&before, "/projections", &input).await;
        assert_eq!(status, StatusCode::OK, "{input}: {body}");
        refused(&after, "/projections", &input).await;
    }
    for input in named(STAYED) {
        let (status, body) = send_json(&after, "/projections", &input).await;
        assert_eq!(status, StatusCode::OK, "{input}: {body}");
    }
    // Without a graph the rows are ROOT's, which never moves.
    let (_, root) = post(
        &after,
        "/projections",
        json!({"action":"rows","name":"labels"}),
    )
    .await;
    assert_eq!(root["rows"], json!([]), "{root}");
}

/// The other POSTs that answered from the copy, as `(path, input)`.
fn silent(fx: &Fx, graph: &str) -> Vec<(&'static str, Json)> {
    let rule = format!(
        "@prefix rule: <http://quipu.local/rule#> .\n<urn:rule:r> a rule:Rule ; \
         rule:id \"r\" ; rule:prefix \"{}\" ; rule:head 'seen(?x, ?y)' ; \
         rule:body 'label(?x, ?y)' .",
        LABEL.trim_end_matches("label")
    );
    let ask = format!("ASK {{ GRAPH <{graph}> {{ $target ?p ?o }} }}");
    let store_id = fx.shared.read().store_id().unwrap();
    let item = format!("urn:item:{}", &graph[graph.len() - 1..]);
    vec![
        ("/policy/check", json!({"claim":ask,"target":item})),
        (
            "/policy/check",
            json!({"claim":"ASK {}","evidence_probe":ask,"target":item}),
        ),
        (
            "/entity_history",
            json!({"iri":item,"graph":graph,"source_store_id":store_id}),
        ),
        (
            "/retract/source",
            json!({"source":"producer","repair":"test","graph":graph}),
        ),
        // Nothing matches, so nothing meets the fence either.
        (
            "/retract/source",
            json!({"source":"none","repair":"test","graph":graph,"apply":true,"expect":0}),
        ),
        ("/reason", json!({"rules":rule,"graph":graph})),
        (
            "/knot",
            json!({"turtle":"","graph":graph,"replace_snapshot":true,"snapshot":"none"}),
        ),
    ]
}

#[tokio::test]
async fn posts_that_name_a_moved_graph_refuse_it() {
    let (before, after) = (fx(false), fx(true));
    for (path, input) in silent(&before, MOVED) {
        let (status, body) = send_json(&before, path, &input).await;
        assert_eq!(status, StatusCode::OK, "{path} {input}: {body}");
        assert!(!body.contains("moved"), "{path}: {body}");
    }
    for (path, input) in silent(&after, MOVED) {
        refused(&after, path, &input).await;
    }
    for (path, input) in silent(&after, STAYED) {
        let (status, body) = send_json(&after, path, &input).await;
        assert_eq!(status, StatusCode::OK, "{path} {input}: {body}");
    }
    // This server has no embedding provider; the move is reported first.
    refused(&after, "/embed_backfill_graph", &json!({"graph":MOVED})).await;
}

#[tokio::test]
async fn a_pinned_post_still_reads_the_history_of_a_moved_graph() {
    let fx = fx(true);
    let [(_, check), _, (_, history), ..] = &silent(&fx, MOVED)[..] else {
        panic!("the list changed");
    };
    let tx = fx.shared.read().latest_tx_id().unwrap();
    let mut check = check.clone();
    check["tx"] = json!(tx);
    let (status, verdict) = post(&fx, "/policy/check", check).await;
    assert_eq!(status, StatusCode::OK, "{verdict}");
    assert_eq!(verdict["outcome"], "satisfied");

    // The bounds are observed first; the observation returns no history.
    let mut observe = history.clone();
    observe["observation_only"] = json!(true);
    let (status, seen) = post(&fx, "/entity_history", observe).await;
    assert_eq!(status, StatusCode::OK, "{seen}");
    assert!(!seen.to_string().contains("Harbor"), "{seen}");
    let mut range = history.clone();
    range["expected_generation"] = seen["generation"].clone();
    range["until_tx"] = json!(tx);
    let (status, page) = post(&fx, "/entity_history", range.clone()).await;
    assert_eq!(status, StatusCode::OK, "{seen} {page}");
    assert!(page.to_string().contains("Harbor p"), "{page}");
    // An open upper bound claims to reach the present.
    range.as_object_mut().unwrap().remove("until_tx");
    range["since_tx"] = json!(0);
    refused(&fx, "/entity_history", &range).await;
}

#[tokio::test]
async fn an_episode_retraction_never_passes_over_a_moved_graph_in_silence() {
    let request = json!({"episode":"survey"});
    let (before, after) = (fx(false), fx(true));
    let (status, body) = send_json(&before, "/episode/retract", &request).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.contains("moved_graphs"), "{body}");
    // No owner is admitted in this fixture, so nobody can look in its file.
    let (status, body) = send_json(&after, "/episode/retract", &request).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let body: Json = serde_json::from_str(&body).unwrap();
    assert_eq!(body["complete"], false, "{body}");
    assert_eq!(body["moved_graphs"], json!([MOVED]), "{body}");

    // An episode with a fact in ROOT and in a graph that then moves.
    {
        let mut store = before.shared.lock();
        store.set_base_ns("https://example.org/");
        for graph in [None, Some(MOVED)] {
            let episode = json!({"name":"survey", "graph":graph,
                                 "nodes":[{"name":"pier", "type":"Place"}]});
            quipu::tool_episode(&mut store, &episode).unwrap();
        }
        store.fence_routed_graph(MOVED, 7, 3).unwrap();
    }
    refused(&before, "/episode/retract", &request).await;
    assert_eq!(
        before
            .shared
            .lock()
            .episode_fact_counts("survey")
            .unwrap()
            .len(),
        2
    );
}
