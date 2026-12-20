//! Acceptance tests for the composed local endpoint
//! (docs/design/local-endpoint.md, slices 1 to 3). Temporary stores only.
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;
use crate::Store;

const RELAY_GRAPH: &str = "urn:example:relay:catalog";
const A_WORK: &str = "urn:example:lead:a:work";
const A_DRAFT: &str = "urn:example:lead:a:draft";
const A_PRIVATE: &str = "urn:example:lead:a:private";
const B_DRAFT: &str = "urn:example:lead:b:draft";
const UNKNOWN: &str = "urn:example:lead:c:draft";
const UPSTREAM: &str = "home-store";
const PREFIX: &str = "@prefix ex: <urn:example:> .\n";

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    manifest: Value,
}

fn create(root: &Path, name: &str, space: i64, graphs: &[&str], no_export: bool) -> PathBuf {
    let path = root.join(name);
    let mut store = Store::create_in_space(path.to_str().unwrap(), space).unwrap();
    for graph in graphs {
        crate::tool_graph_create(&store, &json!({"graph": graph})).unwrap();
        if no_export {
            crate::tool_graph_label(
                &mut store,
                &json!({"graph": graph, "timestamp": "2026-12-19T00:00:00Z",
                        "policy": ["no-export"]}),
            )
            .unwrap();
        }
    }
    path
}

fn identity(path: &Path) -> (String, String) {
    let store = Store::open_read_only(path.to_str().unwrap()).unwrap();
    (store.store_id().unwrap(), store.log_epoch().unwrap())
}

fn set(id: &str, kind: &str, path: &Path, members: &[&str]) -> Value {
    let (store_id, log_epoch) = identity(path);
    json!({"id": id, "kind": kind, "path": path, "store_id": store_id,
           "log_epoch": log_epoch, "policy": "p1", "members": members})
}

fn actions() -> Value {
    json!({"urn:example:Note": "local", "urn:example:Directive": "home_required"})
}

/// A relay at coverage 41 holding one catalog fact, two leads with work and
/// draft graphs (identical sentinel text later) and A's standalone private set.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let relay = create(&root, "relay.db", 0, &[RELAY_GRAPH], false);
    {
        let mut store = Store::open(relay.to_str().unwrap()).unwrap();
        super::open::keyword_only(&mut store);
        store.initialize_lexical_index().unwrap();
        crate::tool_knot(
            &mut store,
            &json!({"graph": RELAY_GRAPH, "timestamp": "2026-12-19T00:00:00Z",
                    "turtle": format!("{PREFIX}ex:item1 ex:title \"relay sentinel entry\" ; ex:owner ex:lead-a .")}),
        )
        .unwrap();
        store
            .conn
            .execute_batch(&format!(
                "CREATE TABLE replica_coverage (id INTEGER PRIMARY KEY CHECK (id = 1),
                   store_id TEXT NOT NULL, log_epoch TEXT NOT NULL, watermark INTEGER NOT NULL);
                 CREATE TABLE replica_coverage_time (id INTEGER PRIMARY KEY CHECK (id = 1),
                   watermark INTEGER NOT NULL, timestamp TEXT NOT NULL);
                 INSERT INTO replica_coverage(id, store_id, log_epoch, watermark)
                   VALUES (1, '{UPSTREAM}', 'e1', 41);
                 INSERT INTO replica_coverage_time(id, watermark, timestamp)
                   VALUES (1, 41, '2026-12-19T00:00:41Z');"
            ))
            .unwrap();
    }
    let a = create(&root, "a.db", 2, &[A_WORK, A_DRAFT], false);
    let private = create(&root, "a_private.db", 3, &[A_PRIVATE], true);
    let b = create(&root, "b.db", 4, &[B_DRAFT], false);
    let state = root.join("state");
    std::fs::create_dir(&state).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut relay_set = set("relay", "relay", &relay, &[RELAY_GRAPH]);
    relay_set["upstream_store_id"] = json!(UPSTREAM);
    relay_set["upstream_log_epoch"] = json!("e1");
    let mut a_set = set("lead_a", "bound_mini", &a, &[A_WORK, A_DRAFT]);
    a_set["references"] = json!([RELAY_GRAPH]);
    a_set["actions"] = actions();
    let mut b_set = set("lead_b", "bound_mini", &b, &[B_DRAFT]);
    b_set["actions"] = actions();
    let manifest = json!({
        "generation": 1,
        "state_dir": state,
        "base_ns": "http://example.org/lead/",
        "sets": [relay_set, a_set, set("lead_a_private", "standalone", &private, &[A_PRIVATE]), b_set],
        "grants": [
            {"principal": "lead-a", "graph": RELAY_GRAPH, "mode": "read"},
            {"principal": "lead-a", "graph": A_WORK, "mode": "write"},
            {"principal": "lead-a", "graph": A_DRAFT, "mode": "write"},
            {"principal": "lead-a", "graph": A_PRIVATE, "mode": "write"},
            {"principal": "lead-b", "graph": RELAY_GRAPH, "mode": "read"},
            {"principal": "lead-b", "graph": B_DRAFT, "mode": "write"},
        ],
    });
    Fixture {
        _dir: dir,
        root,
        manifest,
    }
}

fn endpoint(manifest: &Value) -> LocalEndpoint {
    LocalEndpoint::open(serde_json::from_value(manifest.clone()).unwrap()).unwrap()
}

fn refusal(manifest: &Value) -> String {
    match serde_json::from_value::<LocalManifest>(manifest.clone())
        .map_err(|e| crate::Error::InvalidValue(e.to_string()))
        .and_then(LocalEndpoint::open)
    {
        Ok(_) => panic!("manifest was admitted"),
        Err(e) => e.to_string(),
    }
}

fn knot(graph: &str, turtle: &str) -> Value {
    json!({"graph": graph, "timestamp": "2026-12-19T01:00:00Z",
           "turtle": format!("{PREFIX}{turtle}")})
}

fn head(path: &Path) -> (i64, i64) {
    let store = Store::open_read_only(path.to_str().unwrap()).unwrap();
    let facts: i64 = store
        .conn
        .query_row("SELECT count(*) FROM facts", [], |r| r.get(0))
        .unwrap();
    (store.latest_tx_id().unwrap(), facts)
}

fn select(graph: &str) -> Value {
    json!({"query": format!("SELECT ?s ?t FROM <{graph}> WHERE {{ ?s <urn:example:title> ?t }}")})
}

#[test]
fn manifest_refuses_invalid_generations_before_opening_files() {
    let f = fixture();
    let mut duplicate = f.manifest.clone();
    duplicate["sets"][3]["members"] = json!([A_DRAFT]);
    assert!(refusal(&duplicate).contains("duplicate graph-set membership"));

    let mut standalone_actions = f.manifest.clone();
    standalone_actions["sets"][2]["actions"] = actions();
    assert!(refusal(&standalone_actions).contains("standalone set takes no action table"));

    let mut relay_write = f.manifest.clone();
    relay_write["grants"][0]["mode"] = json!("write");
    assert!(refusal(&relay_write).contains("relay member cannot be granted write"));

    let mut bad_reference = f.manifest.clone();
    bad_reference["sets"][3]["references"] = json!([A_WORK]);
    assert!(refusal(&bad_reference).contains("admitted relay member"));

    let mut root = f.manifest.clone();
    root["sets"][3]["members"] = json!([crate::schema::ROOT_GRAPH_IRI]);
    assert!(refusal(&root).contains("non-ROOT"));

    let mut stray = f.manifest.clone();
    stray["grants"][0]["graph"] = json!(UNKNOWN);
    assert!(refusal(&stray).contains("outside every set"));

    let mut namespace = f.manifest.clone();
    namespace["base_ns"] = json!("relative");
    assert!(refusal(&namespace).contains("base_ns"));

    let mut conflicting = f.manifest.clone();
    conflicting["grants"]
        .as_array_mut()
        .unwrap()
        .push(json!({"principal": "lead-a", "graph": A_DRAFT, "mode": "read"}));
    assert!(refusal(&conflicting).contains("conflicting grants"));
}

#[test]
fn activation_refuses_mismatched_identity_shared_spaces_and_unpinned_standalone() {
    let f = fixture();
    let mut epoch = f.manifest.clone();
    epoch["sets"][1]["log_epoch"] = json!("other-epoch");
    assert!(refusal(&epoch).contains("identity or epoch"));

    let clash = create(&f.root, "clash.db", 2, &[B_DRAFT], false);
    let mut space = f.manifest.clone();
    space["sets"][3] = set("lead_b", "bound_mini", &clash, &[B_DRAFT]);
    assert!(refusal(&space).contains("share one term space"));

    let unpinned = create(&f.root, "unpinned.db", 5, &[A_PRIVATE], false);
    let mut pin = f.manifest.clone();
    pin["sets"][2] = set("lead_a_private", "standalone", &unpinned, &[A_PRIVATE]);
    assert!(refusal(&pin).contains("no-export policy pin"));
}

#[test]
fn draft_is_read_after_write_for_its_lead_and_invisible_to_the_other_tenant() {
    let f = fixture();
    let e = endpoint(&f.manifest);
    let sentinel = "ex:shared ex:title \"identical sentinel text\" ; a ex:Note .";
    assert_eq!(e.knot(Some("lead-a"), &knot(A_DRAFT, sentinel)).status, 200);
    assert_eq!(e.knot(Some("lead-b"), &knot(B_DRAFT, sentinel)).status, 200);

    // Immediately readable through a query and a keyword search, as A.
    let read = e.query(Some("lead-a"), &select(A_DRAFT), &[]);
    assert_eq!(read.status, 200, "{:?}", read.body);
    assert_eq!(read.body["count"], 1, "{}", read.body);
    assert!(read.header("x-quipu-replica-source-tx").is_none());
    let search = json!({"query": "identical sentinel", "mode": "keyword", "graph": A_DRAFT});
    let hits = e.search(Some("lead-a"), &search, &[]);
    assert_eq!(hits.status, 200, "{:?}", hits.body);
    assert!(hits.body.to_string().contains("identical sentinel text"));

    // B probing A's draft gets exactly what B gets for a graph nobody has.
    for (probe, unknown) in [
        (select(A_DRAFT), select(UNKNOWN)),
        (
            json!({"query": format!("SELECT ?s WHERE {{ GRAPH <{A_DRAFT}> {{ ?s ?p ?o }} }}"), "graph": B_DRAFT}),
            json!({"query": format!("SELECT ?s WHERE {{ GRAPH <{UNKNOWN}> {{ ?s ?p ?o }} }}"), "graph": B_DRAFT}),
        ),
        (
            json!({"query": format!("SELECT (COUNT(*) AS ?n) FROM <{B_DRAFT}> FROM <{A_DRAFT}> WHERE {{ ?s ?p ?o }}")}),
            json!({"query": format!("SELECT (COUNT(*) AS ?n) FROM <{B_DRAFT}> FROM <{UNKNOWN}> WHERE {{ ?s ?p ?o }}")}),
        ),
        (
            json!({"query": "x", "graph": A_DRAFT}),
            json!({"query": "x", "graph": UNKNOWN}),
        ),
    ] {
        let seen = e.query(Some("lead-b"), &probe, &[]);
        assert!(matches!(seen.status, 403), "{:?}", seen.body);
        assert_eq!(seen, e.query(Some("lead-b"), &unknown, &[]));
    }
    for mode in ["keyword", "hybrid"] {
        let probe = json!({"query": "identical", "mode": mode, "graph": A_DRAFT});
        let unknown = json!({"query": "identical", "mode": mode, "graph": UNKNOWN});
        let seen = e.search(Some("lead-b"), &probe, &[]);
        assert_eq!(seen.reason(), Some("graph_not_authorized"));
        assert_eq!(seen, e.search(Some("lead-b"), &unknown, &[]));
    }
    let write = e.knot(Some("lead-b"), &knot(A_DRAFT, "ex:x a ex:Note ."));
    assert_eq!(
        write,
        e.knot(Some("lead-b"), &knot(UNKNOWN, "ex:x a ex:Note ."))
    );
    assert_eq!(write.reason(), Some("graph_not_authorized"));

    // B's own copy of the sentinel is B's alone.
    let b_hits = e.search(
        Some("lead-b"),
        &json!({"query": "identical sentinel", "mode": "keyword", "graph": B_DRAFT}),
        &[],
    );
    assert_eq!(b_hits.status, 200, "{:?}", b_hits.body);
    assert!(!b_hits.body.to_string().contains(A_DRAFT));

    // A reopened generation still serves the committed draft.
    drop(e);
    let reopened = endpoint(&f.manifest);
    assert_eq!(
        reopened.query(Some("lead-a"), &select(A_DRAFT), &[]).body["count"],
        1
    );
}

#[test]
fn standalone_directive_commits_locally_and_bound_directive_requires_home() {
    let f = fixture();
    let relay = f.root.join("relay.db");
    let a = f.root.join("a.db");
    let relay_before = head(&relay);
    let e = endpoint(&f.manifest);
    let directive = "ex:d1 a ex:Directive ; ex:title \"private operator directive\" .";

    let local = e.knot(Some("lead-a"), &knot(A_PRIVATE, directive));
    assert_eq!(local.status, 200, "{:?}", local.body);
    assert_ne!(local.reason(), Some("home_required"));

    let a_before = head(&a);
    let home = e.knot(Some("lead-a"), &knot(A_DRAFT, directive));
    assert_eq!(home.status, 403);
    assert_eq!(home.reason(), Some("home_required"));
    assert_eq!(home.body["target"], "main");
    assert_eq!(
        head(&a),
        a_before,
        "a home_required refusal precedes mutation"
    );

    drop(e);
    let reopened = endpoint(&f.manifest);
    let back = reopened.query(Some("lead-a"), &select(A_PRIVATE), &[]);
    assert_eq!(back.body["count"], 1, "{}", back.body);
    assert_eq!(
        head(&relay),
        relay_before,
        "the relay (home's copy) is unchanged"
    );
}

#[test]
fn refused_writes_leave_every_store_unchanged() {
    let f = fixture();
    let files: Vec<PathBuf> = ["relay.db", "a.db", "a_private.db", "b.db"]
        .iter()
        .map(|n| f.root.join(n))
        .collect();
    let before: Vec<_> = files.iter().map(|p| head(p)).collect();
    let e = endpoint(&f.manifest);
    let note = "ex:n a ex:Note .";
    let cases = [
        (None, knot(A_DRAFT, note), 401, "local_identity_required"),
        (
            Some("intruder"),
            knot(A_DRAFT, note),
            401,
            "local_identity_required",
        ),
        (
            Some("lead-a"),
            json!({"turtle": note}),
            400,
            "graph_required",
        ),
        (
            Some("lead-a"),
            json!({"graph": A_DRAFT, "graphs": [A_WORK], "turtle": note}),
            400,
            "ambiguous_target",
        ),
        (
            Some("lead-a"),
            json!({"graph": format!(" {A_DRAFT}"), "turtle": note}),
            400,
            "ambiguous_target",
        ),
        (
            Some("lead-a"),
            knot(RELAY_GRAPH, note),
            403,
            "read_only_graph",
        ),
        (
            Some("lead-a"),
            knot(B_DRAFT, note),
            403,
            "graph_not_authorized",
        ),
        (
            Some("lead-a"),
            knot(A_DRAFT, "ex:o a ex:Other ."),
            403,
            "action_not_allowed",
        ),
        (
            Some("lead-a"),
            knot(A_DRAFT, "ex:o ex:title \"untyped\" ."),
            403,
            "action_not_allowed",
        ),
        (
            Some("lead-a"),
            knot(A_WORK, "ex:n a ex:Note . ex:d a ex:Directive ."),
            403,
            "home_required",
        ),
    ];
    for (principal, input, status, reason) in cases {
        let response = e.knot(principal, &input);
        assert_eq!(
            (response.status, response.reason()),
            (status, Some(reason)),
            "{input}"
        );
    }
    drop(e);
    let after: Vec<_> = files.iter().map(|p| head(p)).collect();
    assert_eq!(before, after);
}

#[test]
fn composed_join_carries_relay_coverage_and_enforces_minimum() {
    let f = fixture();
    let e = endpoint(&f.manifest);
    let note = "ex:item1 ex:draftNote \"local annotation\" . ex:item1 a ex:Note .";
    assert_eq!(e.knot(Some("lead-a"), &knot(A_DRAFT, note)).status, 200);
    let join = json!({"query": format!(
        "SELECT ?t ?n FROM <{RELAY_GRAPH}> FROM <{A_DRAFT}> WHERE {{ ?s <urn:example:title> ?t ; <urn:example:draftNote> ?n }}"
    )});
    let joined = e.query(Some("lead-a"), &join, &[]);
    assert_eq!(joined.status, 200, "{:?}", joined.body);
    assert_eq!(joined.body["count"], 1, "{}", joined.body);
    assert_eq!(joined.header("x-quipu-replica-source-tx"), Some("41"));
    assert_eq!(
        joined.header("x-quipu-replica-source-time"),
        Some("2026-12-19T00:00:41Z")
    );
    assert_eq!(joined.header("x-quipu-relay-staleness-ms"), Some("unknown"));

    assert_eq!(e.query(Some("lead-a"), &join, &["41"]).status, 200);
    let ahead = e.query(Some("lead-a"), &join, &["42"]);
    assert_eq!(
        (ahead.status, ahead.reason()),
        (409, Some("min_source_tx_not_covered"))
    );
    assert_eq!(ahead.body["source_tx"], 41);
    assert!(ahead.body.get("rows").is_none());
    for bad in [&["41", "41"][..], &["x"][..], &[""][..]] {
        assert_eq!(
            e.query(Some("lead-a"), &join, bad).reason(),
            Some("invalid_min_source_tx")
        );
    }
    // A mini-only read cannot prove a source minimum.
    let mini = e.query(Some("lead-a"), &select(A_DRAFT), &["1"]);
    assert_eq!(
        (mini.status, mini.body["source_tx"].as_str()),
        (409, Some("unknown"))
    );

    // Scoped variables are bounded by FROM NAMED; anything unbounded refuses.
    let scoped = json!({"query": format!(
        "SELECT ?g ?s FROM NAMED <{RELAY_GRAPH}> FROM NAMED <{A_DRAFT}> WHERE {{ GRAPH ?g {{ ?s <urn:example:title> ?t }} }}"
    )});
    assert_eq!(e.query(Some("lead-a"), &scoped, &[]).status, 200);
    for unbounded in [
        json!({"query": "SELECT ?s WHERE { ?s ?p ?o }"}),
        json!({"query": "SELECT ?g WHERE { GRAPH ?g { ?s ?p ?o } }"}),
        json!({"query": format!("SELECT ?s FROM <{RELAY_GRAPH}> WHERE {{ SERVICE <http://example.org/sparql> {{ ?s ?p ?o }} }}")}),
    ] {
        assert_eq!(
            e.query(Some("lead-a"), &unbounded, &[]).reason(),
            Some("scope_not_contained")
        );
    }
}

#[test]
fn hybrid_and_semantic_return_typed_main_fallback_never_keyword_hits() {
    let f = fixture();
    let e = endpoint(&f.manifest);
    let note = "ex:k ex:title \"fallback sentinel\" ; a ex:Note .";
    assert_eq!(e.knot(Some("lead-a"), &knot(A_DRAFT, note)).status, 200);
    for (mode, graph, retry) in [
        (Some("hybrid"), A_DRAFT, false),
        (Some("semantic"), A_DRAFT, false),
        (None, A_DRAFT, false),
        (Some("hybrid"), RELAY_GRAPH, true),
        (Some("semantic"), RELAY_GRAPH, true),
    ] {
        let mut input = json!({"query": "fallback sentinel", "graph": graph});
        if let Some(mode) = mode {
            input["mode"] = json!(mode);
        }
        let response = e.search(Some("lead-a"), &input, &[]);
        assert_eq!(response.status, 409);
        assert_eq!(response.reason(), Some("main_fallback_required"));
        assert_eq!(response.body["target"], "main");
        assert_eq!(response.body["mode"], mode.unwrap_or("hybrid"));
        assert_eq!(response.body["retry_allowed"], retry, "{graph}");
        assert!(response.body.get("results").is_none());
        assert!(!response.body.to_string().contains("fallback sentinel text"));
    }
    let mixed = json!({"query": "x", "mode": "hybrid", "graphs": [RELAY_GRAPH, A_DRAFT]});
    assert_eq!(
        e.search(Some("lead-a"), &mixed, &[]).body["retry_allowed"],
        false
    );
    let across = json!({"query": "x", "mode": "keyword", "graphs": [RELAY_GRAPH, A_DRAFT]});
    assert_eq!(
        e.search(Some("lead-a"), &across, &[]).reason(),
        Some("multiple_owners")
    );
    let rootless = json!({"query": "x", "mode": "keyword"});
    assert_eq!(
        e.search(Some("lead-a"), &rootless, &[]).reason(),
        Some("graph_required")
    );
}

#[test]
fn relay_keyword_search_carries_coverage_or_refuses() {
    let f = fixture();
    let e = endpoint(&f.manifest);
    let input = json!({"query": "relay sentinel", "mode": "keyword", "graph": RELAY_GRAPH});
    let response = e.search(Some("lead-a"), &input, &[]);
    assert_eq!(response.header("x-quipu-replica-source-tx"), Some("41"));
    assert_eq!(response.status, 200, "{:?}", response.body);
    assert!(response.body.to_string().contains("relay sentinel entry"));
    let ahead = e.search(Some("lead-a"), &input, &["42"]);
    assert_eq!(ahead.reason(), Some("min_source_tx_not_covered"));
}

#[cfg(all(feature = "server", unix))]
mod listen;
mod row_graphs;
mod s3;
#[cfg(all(feature = "server", unix))]
mod serve;
mod shapes;

#[cfg(unix)]
mod state;
