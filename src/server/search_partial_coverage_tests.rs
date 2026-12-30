//! A timed-out graph is not an empty graph, on either public search surface.
//!
//! Each case sends one request to the real `/search` handler and one to the
//! real `/mcp` transport over the same routes. The named graph lives in its own
//! attached file. Replacing that file with a FIFO parks its cold shard reader
//! in `open(2)`, so exactly that graph reaches the shard deadline while ROOT
//! completes. All data is synthetic and nothing leaves the process.
use super::super::{StoreHandle, relay, request_middleware};
use axum::{
    Router,
    body::Body,
    extract::State,
    http::Request,
    middleware::{self, Next},
    response::Response,
    routing::post,
};
use quipu::search_outcome::observation::{Call, Event, Surface};
use quipu::search_outcome::{Operation, Outcome, ZeroKind};
use quipu::store::attach::Attachment;
use quipu::{Store, vector::KnowledgeVectorStore};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const AT: &str = "2026-01-01T00:00:00Z";
const ROOT: &str = quipu::schema::ROOT_GRAPH_IRI;
const NAMED: &str = "https://example.org/graphs/library";
const ROOT_NOTE: &str = "https://example.org/root-note";
const NAMED_NOTE: &str = "https://example.org/named-note";
const SHARD_TIMEOUT_MS: u64 = 1500;

type Calls = Arc<Mutex<Vec<Arc<Call>>>>;

/// Keep the call that owns each `/search` request. The MCP adapter supplies its
/// own; a plain HTTP request gets the one the server would have started.
async fn keep_call(State(calls): State<Calls>, mut request: Request<Body>, next: Next) -> Response {
    let supplied = request.extensions().get::<Arc<Call>>().cloned();
    let call = supplied.unwrap_or_else(|| Call::new(Surface::Http, Operation::Search));
    request.extensions_mut().insert(call.clone());
    calls.lock().unwrap().push(call);
    next.run(request).await
}

/// One home store per surface: a parked reader would otherwise answer `busy`.
struct Fixture {
    _dir: tempfile::TempDir,
    named: PathBuf,
    rest: Router,
    mcp: Router,
    calls: Calls,
}

impl Fixture {
    /// Terminal events since the last read: exactly one HTTP, then one MCP.
    fn events(&self) -> [Event; 2] {
        let calls = std::mem::take(&mut *self.calls.lock().unwrap());
        let mut events: Vec<_> = calls
            .iter()
            .map(|call| {
                assert!(call.finish(Some(200), None).is_none(), "counted twice");
                call.terminal_event().unwrap().clone()
            })
            .collect();
        events.sort_by_key(|event| event.surface);
        let surfaces: Vec<_> = events.iter().map(|event| event.surface).collect();
        assert_eq!(surfaces, [Surface::Http, Surface::Mcp]);
        events.try_into().unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Give any parked reader its writer, so no worker outlives the test.
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&self.named);
    }
}

fn add(store: &mut Store, graph: i64, entity: &str, text: &str, vector: &[f32]) {
    quipu::rdf::ingest_rdf_to_graph(
        store,
        format!("<{entity}> <http://www.w3.org/2000/01/rdf-schema#label> {text:?} .").as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        AT,
        None,
        None,
        graph,
    )
    .unwrap();
    let id = store.lookup(entity).unwrap().unwrap();
    store.embed_entity(id, text, vector, AT).unwrap();
    store.backfill_lexical_batch(100).unwrap();
}

fn router(home: &Path, named: &Path, calls: &Calls) -> Router {
    let mut store = Store::open_with_attachments(
        home.to_str().unwrap(),
        &[Attachment::read_only("library", named.to_str().unwrap())],
    )
    .unwrap();
    store.search_config_mut().keyword = true;
    store.search_config_mut().named_graphs = true;
    store.search_config_mut().shard_timeout_ms = SHARD_TIMEOUT_MS;
    Router::new()
        .route("/search", post(relay::search))
        .with_state(Arc::new(StoreHandle::writer_only(store)))
        .layer(middleware::from_fn(request_middleware::log_request))
        .layer(middleware::from_fn_with_state(calls.clone(), keep_call))
}

fn fixture(stalled: bool, legacy: bool) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let (home, named) = (dir.path().join("home.db"), dir.path().join("library.db"));
    {
        let mut store = Store::open(home.to_str().unwrap()).unwrap();
        store.initialize_lexical_index().unwrap();
        add(
            &mut store,
            0,
            ROOT_NOTE,
            "scheduler allocation notes",
            &[0.8, 0.6],
        );
        let mut store = Store::create_in_space(named.to_str().unwrap(), 1).unwrap();
        store.initialize_lexical_index().unwrap();
        let graph = store.graph_create(NAMED).unwrap();
        add(
            &mut store,
            graph,
            NAMED_NOTE,
            "quillmark scheduler allocation",
            &[1.0, 0.0],
        );
    }
    if legacy {
        // A store that predates the persisted search default has no marker.
        rusqlite::Connection::open(&home)
            .unwrap()
            .execute_batch("DROP TABLE search_default_policy")
            .unwrap();
    }
    let calls = Calls::default();
    let (rest, app) = (router(&home, &named, &calls), router(&home, &named, &calls));
    if stalled {
        std::fs::rename(&named, named.with_extension("offline")).unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&named)
                .status()
                .unwrap()
                .success()
        );
    }
    Fixture {
        _dir: dir,
        named,
        rest,
        mcp: quipu::mcp_transport::http_router(app, Vec::new()),
        calls,
    }
}

async fn send(router: &Router, path: &str, body: &Value) -> String {
    let request = Request::post(path)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert_eq!(status, 200, "{path}: {text}");
    text
}

/// The same request over both surfaces: `(REST body, MCP tool result body)`.
async fn both(fixture: &Fixture, input: &Value) -> (Value, Value) {
    let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"quipu_search","arguments":input}});
    let (rest, mcp) = tokio::join!(
        send(&fixture.rest, "/search", input),
        send(&fixture.mcp, "/mcp", &call)
    );
    let reply: Value = mcp
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .chain([mcp.as_str()])
        .find_map(|data| serde_json::from_str(data.trim()).ok())
        .unwrap_or_else(|| panic!("no JSON-RPC reply: {mcp}"));
    let result = &reply["result"];
    assert_ne!(result["isError"], true, "{input}: {reply}");
    let text = result["content"][0]["text"].as_str().unwrap();
    (
        serde_json::from_str(&rest).unwrap(),
        serde_json::from_str(text).unwrap(),
    )
}

fn assert_coverage(out: &Value, partial: bool) {
    let scope = &out["search_scope"];
    assert_eq!(scope["partial"], partial, "{out}");
    assert_eq!(scope["graphs"], json!([ROOT, NAMED]), "{out}");
    let status = |graph: &str| {
        let shards = scope["shards"].as_array().unwrap();
        shards.iter().find(|s| s["graph"] == graph).unwrap()["status"].clone()
    };
    assert_eq!(status(ROOT), "complete", "{out}");
    let named = if partial { "timeout" } else { "complete" };
    assert_eq!(status(NAMED), named, "{out}");
}

#[tokio::test]
async fn timed_out_graph_with_no_rows_never_reads_as_a_genuine_empty_result() {
    let keyword = |query: &str| json!({"mode":"keyword","query":query,"verbose":true});
    let healthy = fixture(false, false);
    // Positive control: the named graph does hold the only answer.
    let (rest, mcp) = both(&healthy, &keyword("quillmark")).await;
    for out in [&rest, &mcp] {
        assert_coverage(out, false);
        assert_eq!(out["results"][0]["entity"], NAMED_NOTE, "{out}");
    }
    let (rest, mcp) = both(&healthy, &keyword("zephyrine")).await;
    for out in [&rest, &mcp] {
        assert_coverage(out, false);
        assert_eq!(out["results"], json!([]), "{out}");
        assert_eq!(out["context"]["reason"], "no_candidates", "{out}");
        assert_eq!(out["context"]["coverage_partial"], false, "{out}");
        assert_eq!(out["complete"], true, "{out}");
    }
    // The same zero rows, now because the graph holding the answer timed out.
    let (rest, mcp) = both(&fixture(true, false), &keyword("quillmark")).await;
    for out in [&rest, &mcp] {
        assert_coverage(out, true);
        assert_eq!(out["results"], json!([]), "{out}");
        assert_eq!(out["context"]["coverage_partial"], true, "{out}");
        assert_eq!(out["complete"], false, "{out}");
        assert_eq!(out["retrieval"]["status"], "partial", "{out}");
    }
}

#[tokio::test]
async fn unsupported_candidate_stays_withheld_when_its_supporting_graph_times_out() {
    let input = json!({"mode":"semantic","query":"https://example.org/named-note scheduler allocation",
        "embedding":[1.0,0.0],"verbose":true});
    let (rest, mcp) = both(&fixture(false, false), &input).await;
    for out in [&rest, &mcp] {
        assert_coverage(out, false);
        assert_eq!(out["context"]["outcome"], "CONTEXT", "{out}");
        let admitted = out["context_results"].as_array().unwrap();
        assert_eq!(admitted.len(), 1, "{out}");
        assert_eq!(admitted[0]["entity"], NAMED_NOTE, "{out}");
    }
    let (rest, mcp) = both(&fixture(true, false), &input).await;
    for out in [&rest, &mcp] {
        assert_coverage(out, true);
        assert_eq!(out["context"]["outcome"], "NO CONTEXT", "{out}");
        assert_eq!(out["context"]["reason"], "identifier_not_covered", "{out}");
        assert_eq!(out["context"]["coverage_partial"], true, "{out}");
        assert_eq!(out["insufficient_context"], true, "{out}");
        assert_eq!(out["context_results"], json!([]), "{out}");
    }
    // REST keeps the rejected candidate as a diagnostic; MCP must not carry it.
    assert_eq!(rest["results"][0]["entity"], ROOT_NOTE, "{rest}");
    assert_eq!(mcp["results"], json!([]), "{mcp}");
    assert!(!mcp.to_string().contains(ROOT_NOTE), "{mcp}");
}

#[tokio::test]
async fn automatic_lexical_search_keeps_healthy_rows_and_partial_coverage() {
    let input = json!({"query":"scheduler","verbose":true});
    for (stalled, count, status) in [(false, 2, "degraded"), (true, 1, "partial")] {
        let (rest, mcp) = both(&fixture(stalled, false), &input).await;
        for out in [&rest, &mcp] {
            assert_coverage(out, stalled);
            assert_eq!(out["count"], count, "{out}");
            let retrieval = &out["retrieval"];
            assert_eq!(retrieval["contract"], "quipu-lexical-results/v1", "{out}");
            assert_eq!(retrieval["status"], status, "{out}");
        }
        assert_eq!(rest["results"], mcp["results"]);
    }
}

#[tokio::test]
async fn legacy_store_defaults_to_root_and_reports_only_root_as_searched() {
    let input = json!({"mode":"keyword","query":"quillmark","verbose":true});
    // The named graph is stalled, so any attempt to read it would be visible.
    let legacy = fixture(true, true);
    let (rest, mcp) = both(&legacy, &input).await;
    for out in [&rest, &mcp] {
        let scope = &out["search_scope"];
        assert_eq!(scope["selection"], "default", "{out}");
        assert_eq!(scope["default"], "root", "{out}");
        assert_eq!(
            scope["default_source"], "store_legacy_compatibility",
            "{out}"
        );
        assert_eq!(scope["graphs"], json!([ROOT]), "{out}");
        assert_eq!(scope["shards"].as_array().unwrap().len(), 1, "{out}");
        assert_eq!(scope["partial"], false, "{out}");
        assert_eq!(out["results"], json!([]), "{out}");
    }
    // An explicit wider selection on that store exposes the same timeout.
    let mut wide = input;
    wide["all_graphs"] = json!(true);
    let (rest, mcp) = both(&legacy, &wide).await;
    for out in [&rest, &mcp] {
        assert_coverage(out, true);
        assert_eq!(out["search_scope"]["selection"], "explicit", "{out}");
        assert_eq!(out["complete"], false, "{out}");
    }
}

#[tokio::test]
async fn zero_rows_count_as_empty_only_when_every_graph_answered() {
    let keyword = |query: &str| json!({"mode":"keyword","query":query,"verbose":true});
    let healthy = fixture(false, false);
    both(&healthy, &keyword("zephyrine")).await;
    for event in healthy.events() {
        assert_eq!(event.summary.outcome, Outcome::Empty, "{event:?}");
        assert_eq!(event.summary.zero_kind, Some(ZeroKind::NoCandidates));
    }
    // The graph that holds the only answer timed out.
    let stalled = fixture(true, false);
    both(&stalled, &keyword("quillmark")).await;
    for event in stalled.events() {
        assert_eq!(event.status, Some(200), "{event:?}");
        assert_eq!(event.summary.outcome, Outcome::Unknown, "{event:?}");
        assert_eq!(event.summary.zero_kind, None, "{event:?}");
        assert_eq!(event.summary.candidate_count, Some(0), "{event:?}");
    }
}

#[tokio::test]
async fn partial_hits_and_rejected_candidates_keep_their_own_outcomes() {
    for (query, outcome, admitted) in [
        ("scheduler allocation notes", Outcome::Hits, 1),
        ("quillmark-42 scheduler allocation", Outcome::NoContext, 0),
    ] {
        let stalled = fixture(true, false);
        let input = json!({"mode":"semantic","query":query,"embedding":[1.0,0.0],"verbose":true});
        let (rest, mcp) = both(&stalled, &input).await;
        for out in [&rest, &mcp] {
            assert_coverage(out, true);
            let rows = out["context_results"].as_array().unwrap();
            assert_eq!(rows.len(), admitted, "{out}");
        }
        for event in stalled.events() {
            assert_eq!(event.summary.outcome, outcome, "{event:?}");
            assert_eq!(event.summary.candidate_count, Some(1), "{event:?}");
            assert_eq!(event.summary.admitted_count, Some(admitted), "{event:?}");
        }
    }
}
