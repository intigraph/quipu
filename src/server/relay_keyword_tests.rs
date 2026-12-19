//! Exercise the signed stream and the HTTP read handler on the same store.
use super::*;
use quipu::{Datum, Op, Value, schema::ROOT_GRAPH_IRI};
use serde_json::json;

const SLICE: [&str; 5] = [
    ROOT_GRAPH_IRI,
    BOARD,
    "urn:graph:board-provenance",
    "urn:graph:operations",
    "urn:graph:operations-provenance",
];
const OTHER: &str = "urn:graph:outside";

fn change(store: &mut Store, graph: &str, old: Option<&str>, new: Option<&str>) {
    let entity = store.intern(&format!("urn:entity:{graph}")).unwrap();
    let attribute = store
        .intern("http://www.w3.org/2000/01/rdf-schema#label")
        .unwrap();
    let graph = if graph == ROOT_GRAPH_IRI {
        0
    } else {
        store.graph_create(graph).unwrap()
    };
    let facts: Vec<_> = [(Op::Retract, old), (Op::Assert, new)]
        .into_iter()
        .filter_map(|(op, text)| {
            Some(Datum {
                entity,
                attribute,
                value: Value::Str(text?.into()),
                valid_from: super::super::T.into(),
                valid_to: None,
                op,
            })
        })
        .collect();
    store
        .transact_to_graph(&facts, super::super::T, None, None, graph)
        .unwrap();
}

async fn search(tree: &Tree, input: serde_json::Value, status: StatusCode) -> serde_json::Value {
    let response = crate::relay::search(
        State(tree.relay.clone()),
        Default::default(),
        axum::Json(input.clone()),
    )
    .await
    .unwrap();
    let actual = response.status();
    assert_eq!(
        response.headers()["x-quipu-replica-source-tx"],
        tree.master.read().latest_tx_id().unwrap().to_string()
    );
    let out = body(response).await;
    assert_eq!(actual, status, "{input} -> {out}");
    out
}

async fn hits(tree: &Tree, query: &str, count: usize) {
    let out = search(
        tree,
        json!({"mode":"keyword","query":query,"graphs":SLICE,"require_complete":true}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(out["ranking"], "keyword");
    assert_eq!(out["count"], count, "{out}");
    assert_eq!(out["complete"], true);
}

async fn catch_up(tree: &Tree) {
    let head = tree.master.read().latest_tx_id().unwrap();
    let relay = tree.relay.relay.as_ref().unwrap();
    assert!(relay.fresh_proof(Duration::from_secs(5)).await.unwrap() >= head);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_keyword_bootstrap_and_tail() {
    let (master, key) = source(true);
    for graph in SLICE {
        change(&mut master.lock(), graph, None, Some("amberneedle"));
    }
    change(&mut master.lock(), OTHER, None, Some("hiddenneedle"));
    let mut graphs = SLICE.map(String::from);
    graphs[0] = quipu::asof_share::ROOT.into();
    let tree = Tree::scoped(master, &key, None, None, graphs.into());
    tree.relay_covered().await;
    hits(&tree, "amberneedle", SLICE.len()).await;
    hits(&tree, "hiddenneedle", 0).await;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("x-quipu-require-shapes-revision", "stale".parse().unwrap());
    let response = crate::relay::search(
        State(tree.relay.clone()),
        headers,
        axum::Json(json!({"mode":"keyword","query":"amberneedle","graphs":SLICE})),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(body(response).await["reason"], "shapes_revision_mismatch");
    for graph in SLICE {
        let out = search(
            &tree,
            json!({"mode":"keyword","query":"amberneedle","graph":graph}),
            StatusCode::OK,
        )
        .await;
        assert_eq!(out["count"], 1, "{out}");
    }
    change(
        &mut tree.master.lock(),
        BOARD,
        Some("amberneedle"),
        Some("blueneedle"),
    );
    catch_up(&tree).await;
    hits(&tree, "amberneedle", SLICE.len() - 1).await;
    hits(&tree, "blueneedle", 1).await;
    change(&mut tree.master.lock(), BOARD, Some("blueneedle"), None);
    change(&mut tree.master.lock(), OTHER, None, Some("outsidetail"));
    catch_up(&tree).await;
    hits(&tree, "blueneedle", 0).await;
    hits(&tree, "outsidetail", 0).await;
    assert!(
        tree.relay
            .read()
            .registered_graph_id(OTHER)
            .unwrap()
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_keyword_refusals() {
    let tree = Tree::new();
    tree.relay_covered().await;
    for mut input in [
        json!({}),
        json!({"graph":"all"}),
        json!({"all_graphs":true}),
        json!({"graph":ROOT_GRAPH_IRI}),
        json!({"graphs":[BOARD,OTHER]}),
        json!({"graph":BOARD,"embedding":[1]}),
        json!({"graph":BOARD,"graphs":[OTHER]}),
    ] {
        input["mode"] = json!("keyword");
        input["query"] = json!("one");
        assert_eq!(
            search(&tree, input, StatusCode::FORBIDDEN).await["reason"],
            "outside_replica_scope"
        );
    }
    for mode in ["semantic", "hybrid", "auto"] {
        let out = search(
            &tree,
            json!({"mode":mode,"graph":BOARD,"query":"one"}),
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .await;
        assert_eq!(out["fallback"], "main");
        assert!(out.get("results").is_none());
    }
    tree.relay.lock().drop_lexical_index().unwrap();
    for incomplete in [false, true] {
        if incomplete {
            let store = tree.relay.lock();
            store.initialize_lexical_index().unwrap();
            assert!(!store.lexical_progress().unwrap().unwrap().complete);
        }
        let out = search(
            &tree,
            json!({"mode":"keyword","graph":BOARD,"query":"one"}),
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .await;
        assert_eq!(out["reason"], "index_unknown");
        assert!(out.get("results").is_none());
    }
    assert!(
        tree.relay
            .lock()
            .backfill_lexical_batch(100)
            .unwrap()
            .complete
    );
    let input = json!({"mode":"keyword","graph":BOARD,"query":"one"});
    let out = search(&tree, input.clone(), StatusCode::OK).await;
    assert_eq!(out["count"], 1, "{out}");
    let mut headers = axum::http::HeaderMap::new();
    let future = tree.master.read().latest_tx_id().unwrap() + 1;
    headers.insert("x-quipu-min-source-tx", future.into());
    let response = crate::relay::search(State(tree.relay.clone()), headers, axum::Json(input))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(body(response).await["reason"], "min_source_tx_not_covered");
}
