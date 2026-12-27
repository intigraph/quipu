use super::Store;
use crate::config::{GraphStoreConfig, QuipuConfig, open_with_configured_attachments};
use serde_json::{Value, json};

const GRAPH: &str = "https://example.org/graphs/library";
const AT: &str = "2026-01-01T00:00:00Z";

fn add(store: &mut Store, graph: i64, entity: &str) {
    crate::rdf::ingest_rdf_to_graph(
        store,
        format!("<{entity}> <http://www.w3.org/2000/01/rdf-schema#label> \"library dinosaur\" .")
            .as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        AT,
        None,
        None,
        graph,
    )
    .unwrap();
}

fn fixture() -> (tempfile::TempDir, Store, Store, QuipuConfig) {
    let dir = tempfile::tempdir().unwrap();
    let home_path = dir.path().join("home.db");
    let mut home = Store::open(home_path.to_str().unwrap()).unwrap();
    home.initialize_lexical_index().unwrap();
    add(&mut home, 0, "urn:home");
    home.backfill_lexical_batch(100).unwrap();
    let space = home.allocate_term_space("library").unwrap();
    let path = dir.path().join("library.db");
    let mut source = Store::create_in_space(path.to_str().unwrap(), space).unwrap();
    source.initialize_lexical_index().unwrap();
    let graph = source.graph_create(GRAPH).unwrap();
    add(&mut source, graph, "urn:book");
    source.backfill_lexical_batch(100).unwrap();
    drop(home);
    let config = QuipuConfig {
        graph_stores: vec![GraphStoreConfig {
            graph: GRAPH.into(),
            path,
            alias: "library".into(),
        }],
        ..QuipuConfig::default()
    };
    let mut home = open_with_configured_attachments(home_path.to_str().unwrap(), &config).unwrap();
    home.search_config_mut().keyword = true;
    home.search_config_mut().named_graphs = true;
    home.search_config_mut().shard_timeout_ms = 2000;
    (dir, home, source, config)
}

fn search(home: &Store) -> Value {
    crate::tool_search(
        home,
        &json!({"query":"library dinosaur","mode":"keyword","verbose":true}),
    )
    .unwrap()
}

fn query(home: &Store) -> Value {
    crate::tool_query(
        home,
        &json!({"query":format!("SELECT ?s FROM <{GRAPH}> WHERE {{ ?s ?p ?o }}"),"verbose":true}),
    )
    .unwrap()
}

#[test]
fn graph_store_mounts_query_search_live_writes_and_watermarks() {
    let (_dir, mut home, mut source, _) = fixture();
    assert_eq!(query(&home)["count"], 1);
    // Even an explicit legacy ROOT default includes mounted owners on omission.
    home.search_config_mut().default_graph_scope = Some("root".into());
    let out = search(&home);
    assert_eq!(out["count"], 2, "{out}");
    assert_eq!(out["search_scope"]["partial"], false, "{out}");
    let shards = out["search_scope"]["shards"].as_array().unwrap();
    let shard = shards.iter().find(|s| s["store"] == "library").unwrap();
    assert_eq!(shard["graph"], GRAPH);
    assert_eq!(shard["as_of_tx"], source.latest_tx_id().unwrap());
    let graph = source.lookup(GRAPH).unwrap().unwrap();
    add(&mut source, graph, "urn:later");
    assert_eq!(query(&home)["count"], 2);
    let out = search(&home);
    assert_eq!(out["count"], 3, "{out}");
    assert!(
        out["search_scope"]["shards"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["store"] == "library" && s["as_of_tx"] == source.latest_tx_id().unwrap())
    );
    let root = crate::tool_search(
        &home,
        &json!({"mode":"keyword","query":"library","graph":crate::schema::ROOT_GRAPH_IRI}),
    )
    .unwrap();
    assert_eq!(root["count"], 1);
    home.search_config_mut().exclude_graphs.push(GRAPH.into());
    assert_eq!(search(&home)["count"], 1);
    home.search_config_mut().exclude_graphs.clear();
    home.search_config_mut().default_graph_scope = None;
    home.search_config_mut().default_graphs = vec!["urn:not-registered".into()];
    let out = search(&home);
    assert_eq!(
        out["count"], 2,
        "mounted owners survive an unregistered default list"
    );
    assert_eq!(out["search_scope"]["partial"], false, "{out}");
    let shards = out["search_scope"]["shards"].as_array().unwrap();
    assert_eq!(shards.len(), 1, "{out}");
    assert_eq!(shards[0]["graph"], GRAPH);
    assert_eq!(shards[0]["as_of_tx"], source.latest_tx_id().unwrap());
}

#[test]
fn graph_store_mounts_unready_index_is_partial_not_a_request_error() {
    let (_dir, home, source, _) = fixture();
    source
        .conn
        .execute("UPDATE lexical_progress SET complete=0", [])
        .unwrap();
    let out = search(&home);
    assert_eq!(out["search_scope"]["partial"], true, "{out}");
    assert_eq!(out["count"], 1, "{out}");
    assert_eq!(out["complete"], false, "{out}");
    // Nothing was cut off: only the coverage makes this answer incomplete.
    assert_eq!(out["truncated"], false, "{out}");
    let mut strict = json!({"query":"library dinosaur","mode":"keyword","verbose":true,
        "require_complete":true});
    let error = crate::tool_search(&home, &strict).unwrap_err();
    assert!(
        matches!(&error, crate::Error::InvalidValue(message)
            if message.contains("keyword results are incomplete")),
        "{error}"
    );
    // Positive control: the same strict request on the healthy ROOT succeeds.
    strict["graph"] = json!(crate::schema::ROOT_GRAPH_IRI);
    let root = crate::tool_search(&home, &strict).unwrap();
    assert_eq!(root["search_scope"]["partial"], false, "{root}");
    assert_eq!(root["complete"], true, "{root}");
    assert_eq!(root["require_complete"], true, "{root}");
    assert_eq!(root["count"], 1, "{root}");
    assert_eq!(root["results"][0]["entity"], "urn:home", "{root}");
}

#[test]
fn graph_store_mounts_refuse_conflicting_home_ownership() {
    let (dir, home, _source, config) = fixture();
    drop(home);
    let path = dir.path().join("home.db");
    let home = Store::open(path.to_str().unwrap()).unwrap();
    home.graph_create(GRAPH).unwrap();
    drop(home);
    assert!(open_with_configured_attachments(path.to_str().unwrap(), &config).is_err());
}

#[test]
fn graph_store_mounts_refuse_writes_without_local_terms_facts_or_transactions() {
    let (_dir, mut home, source, _) = fixture();
    let graph = home.lookup_all(GRAPH).unwrap()[0];
    let before = home.latest_tx_id().unwrap();
    let terms: i64 = home
        .conn
        .query_row("SELECT count(*) FROM main.terms", [], |r| r.get(0))
        .unwrap();
    let message = format!("graph {GRAPH} is owned by graph store library");
    assert!(
        home.graph_create(GRAPH)
            .unwrap_err()
            .to_string()
            .contains(&message)
    );
    assert!(
        home.assert_graph_is_writable(graph)
            .unwrap_err()
            .to_string()
            .contains(&message)
    );
    let error = crate::tool_knot(
        &mut home,
        &json!({"graph":GRAPH,"turtle":"<urn:denied> <urn:p> \"denied\" ."}),
    )
    .unwrap_err();
    assert!(error.to_string().contains(&message), "{error}");
    assert_eq!(home.latest_tx_id().unwrap(), before);
    assert_eq!(
        home.conn
            .query_row("SELECT count(*) FROM main.terms", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        terms
    );
    assert_eq!(
        home.conn
            .query_row("SELECT count(*) FROM main.facts WHERE g=?1", [graph], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(home.conn.execute("DELETE FROM library.facts", []).is_err());
    assert_eq!(query(&source)["count"], 1);
}

#[test]
fn graph_store_mounts_unavailable_shard_is_partial_and_preserves_home() {
    let (_dir, home, source, config) = fixture();
    drop(source);
    // The attachment remains mounted, but a cold independent shard cannot open it.
    let path = &config.graph_stores[0].path;
    std::fs::rename(path, path.with_extension("offline")).unwrap();
    let out = search(&home);
    assert_eq!(out["search_scope"]["partial"], true, "{out}");
    assert_eq!(out["count"], 1, "{out}");
    assert!(
        out["search_scope"]["shards"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["store"] == "library"
                && s["status"] != "complete"
                && s["as_of_tx"].is_null())
    );
}

#[test]
fn graph_store_mounts_slow_shard_has_bounded_partial_coverage() {
    let (_dir, mut home, _source, _) = fixture();
    search(&home);
    let reader = home
        .search_readers
        .borrow()
        .iter()
        .find(|((_, g), _)| g == GRAPH)
        .unwrap()
        .1
        .clone();
    reader
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .conn
        .progress_handler(
            1,
            Some(|| {
                std::thread::sleep(std::time::Duration::from_millis(250));
                true
            }),
        )
        .unwrap();
    drop(reader);
    home.search_config_mut().shard_timeout_ms = 60;
    let started = std::time::Instant::now();
    let out = search(&home);
    assert!(started.elapsed() < std::time::Duration::from_millis(200));
    assert_eq!(out["search_scope"]["partial"], true, "{out}");
    assert_eq!(out["count"], 1, "{out}");
    assert!(
        out["search_scope"]["shards"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["store"] == "library" && s["status"] == "timeout")
    );
}

#[test]
fn graph_store_mounts_parse_and_validate_declarations() {
    let (_dir, home, _source, config) = fixture();
    let parsed: QuipuConfig = toml::from_str(
        "[[graph_stores]]\ngraph='urn:library'\npath='library.db'\nalias='library'\n",
    )
    .unwrap();
    assert_eq!(parsed.graph_stores[0].graph, "urn:library");
    for change in ["duplicate", "mismatch", "reserved", "alias", "collision"] {
        let mut config = config.clone();
        match change {
            "duplicate" => config.graph_stores.push(config.graph_stores[0].clone()),
            "mismatch" => config.graph_stores[0].graph = "urn:other".into(),
            "reserved" => config.graph_stores[0].graph = crate::schema::ROOT_GRAPH_IRI.into(),
            "alias" => config.graph_stores[0].alias = "main".into(),
            _ => config
                .attachments
                .push(crate::config::AttachmentConfig::new(
                    "library",
                    &config.graph_stores[0].path,
                )),
        }
        assert!(
            open_with_configured_attachments(home.conn.path().unwrap(), &config).is_err(),
            "{change}"
        );
    }
}
