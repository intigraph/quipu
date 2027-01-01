//! Definitions stored before a load rule existed: they still open, run, and
//! travel out of the store and back. Only LOADING one is refused.
use super::*;
use crate::pack::PackOptions;
use crate::share::{ShareOptions, share};
use crate::share_scrub::ShareDestination;

const TS: &str = "2026-12-31T00:00:00Z";
const GRAPH: &str = "urn:test:graph";

/// Refused by today's load rules; `'{e}'` is ended by an apostrophe in an IRI.
fn earlier() -> StoredQuery {
    StoredQuery {
        name: "earlier".into(),
        description: "d".into(),
        template: "SELECT ?s WHERE { ?s <urn:test:p> ?o FILTER(STR(?o) = '{e}') }".into(),
        dataset: None,
        params: vec![StoredParam {
            name: "e".into(),
            kind: "iri".into(),
            required: true,
            default: None,
            description: "d".into(),
        }],
    }
}

/// A store holding [`earlier`], written as an older version would have.
fn store(path: &str) -> Store {
    let mut store = Store::open(path).unwrap();
    crate::share_scrub::seed_test_catalogue(&mut store);
    let g = store.graph_create(GRAPH).unwrap();
    for graph in [0, g] {
        crate::rdf::ingest_rdf_to_graph(
            &mut store,
            &b"<urn:test:s> <urn:test:p> <urn:test:o> ."[..],
            oxrdfio::RdfFormat::Turtle,
            None,
            TS,
            None,
            None,
            graph,
        )
        .unwrap();
    }
    let q = earlier();
    let err = store.query_load(&q, TS).unwrap_err().to_string();
    assert!(err.contains("iri param 'e'"), "{err}");
    let p = &q.params[0];
    store
        .conn
        .execute(
            "INSERT INTO queries (name, description, template, dataset, valid_from, valid_to, tx) \
             VALUES (?1, ?2, ?3, NULL, ?4, NULL, 0)",
            params![q.name, q.description, q.template, TS],
        )
        .unwrap();
    store
        .conn
        .execute(
            "INSERT INTO query_params \
             (name, valid_from, ord, param, kind, required, default_val, description) \
             VALUES (?1, ?2, 0, ?3, ?4, 1, NULL, ?5)",
            params![q.name, TS, p.name, p.kind, p.description],
        )
        .unwrap();
    store
}

fn assert_runs(store: &Store) {
    assert_eq!(store.query_get("earlier").unwrap(), Some(earlier()));
    assert_eq!(store.query_list().unwrap(), [earlier()]);
    let input = serde_json::json!({"name": "earlier", "params": {"e": "urn:test:o"}});
    let out = crate::mcp::named_query::tool_ask(store, &input).unwrap();
    assert_eq!(out["rows"], serde_json::json!([{"s": "urn:test:s"}]));
}

fn internal() -> PackOptions {
    PackOptions {
        destination: ShareDestination::Internal,
        queries: vec!["earlier".into()],
        ..Default::default()
    }
}

#[test]
fn an_earlier_definition_opens_runs_and_restores_from_a_backup() {
    let dir = tempfile::tempdir().unwrap();
    let at = |leaf: &str| dir.path().join(leaf).to_string_lossy().into_owned();
    let store = store(&at("store.db"));
    assert_runs(&store);
    crate::pack_full::pack_full(&store, &at("full.db"), &internal(), TS).unwrap();
    crate::pack_full_text::pack_full_text(&store, &at("full-text"), &internal(), TS).unwrap();
    drop(store);
    assert_runs(&Store::open(&at("store.db")).unwrap());

    for from in ["full.db", "full-text"] {
        let to = at(&format!("{from}.restored"));
        crate::pack_restore::restore(&at(from), &to, false).unwrap();
        assert_runs(&Store::open(&to).unwrap());
    }
    Store::restore(&at("store.db"), &at("snapshot.restored")).unwrap();
    assert_runs(&Store::open(&at("snapshot.restored")).unwrap());
}

#[test]
fn an_earlier_definition_is_exported_and_refused_where_it_is_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let at = |leaf: &str| dir.path().join(leaf).to_string_lossy().into_owned();
    let store = store(&at("store.db"));

    let artifact = at("out.pendant.db");
    crate::pack::pack(&store, GRAPH, &artifact, &internal(), TS).unwrap();
    assert_eq!(
        Store::open(&artifact).unwrap().query_list().unwrap(),
        [earlier()]
    );
    // Refused before the receiver holds any of the pack.
    let receiver = at("receiver.db");
    drop(Store::open(&receiver).unwrap());
    let err = crate::pack::unpack(&artifact, &receiver, Some("urn:test:in"), TS)
        .unwrap_err()
        .to_string();
    assert!(err.contains("iri param 'e'"), "{err}");
    let receiver = Store::open(&receiver).unwrap();
    assert!(receiver.lookup("urn:test:s").unwrap().is_none());
    assert!(receiver.query_list().unwrap().is_empty());

    let out = at("share");
    let opts = ShareOptions {
        no_shapes: true,
        ..Default::default()
    };
    share(&store, &out, &opts).unwrap();
    let member = std::fs::read_to_string(format!("{out}/queries.ttl")).unwrap();
    assert!(member.contains("earlier"), "{member}");
    let err = crate::share_queries::from_turtle(&member)
        .unwrap_err()
        .to_string();
    assert!(err.contains("iri param 'e'"), "{err}");
}
