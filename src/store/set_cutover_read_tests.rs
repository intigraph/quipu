//! Reads that name one graph, after a real cutover.
//!
//! Each test first runs the read without the moved-graph list and gets the
//! frozen copy: the defect. The same read must then refuse or say so.
use super::*;
use crate::asof_share::{CutError, Limits};
use crate::changeset::{ChangeSet, SPARQL_UPDATE};
use crate::changeset_store::{DiffSide, classify, diff};
use oxrdfio::RdfFormat::NTriples;

/// An embedding provider that is configured but cannot answer.
struct Broken;

impl EmbeddingProvider for Broken {
    fn embed_text(&self, _: &str) -> Result<Vec<f32>> {
        Err(Error::InvalidValue("embedding service is down".into()))
    }
    fn dimension(&self) -> usize {
        2
    }
}

fn moved<T: std::fmt::Debug>(result: &Result<T>) {
    assert!(
        matches!(result, Err(Error::GraphMoved { graph, .. }) if graph == MOVED),
        "expected a refusal of {MOVED}, got {result:?}"
    );
}

/// The frozen copy: the item from before the move, not the one after it.
fn frozen(bytes: &[u8]) {
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(text.contains("Harbor a"), "{text}");
    assert!(!text.contains("Compass after"), "{text}");
}

#[test]
fn a_whole_graph_download_refuses_a_moved_graph() {
    let mut m = Moved::new();
    let plain = |m: &Moved, g: &str| crate::export_rdf_subset(m.store(), NTriples, Some(g));
    let compact = |m: &Moved, g: &str| crate::export_compact_graph(m.store(), g);
    frozen(&plain(&m, MOVED).unwrap().0);
    frozen(&compact(&m, MOVED).unwrap().bytes);
    let other = (
        plain(&m, OTHER).unwrap(),
        compact(&m, OTHER).unwrap().bytes,
        crate::export_rdf_subset(m.store(), NTriples, None).unwrap(),
    );
    m.tell();
    moved(&plain(&m, MOVED));
    moved(&compact(&m, MOVED).map(|c| c.triples));
    moved(&m.store().refuse_moved_graph(MOVED));
    // Graphs that stayed, ROOT included, answer the same bytes.
    let after = (
        plain(&m, OTHER).unwrap(),
        compact(&m, OTHER).unwrap().bytes,
        crate::export_rdf_subset(m.store(), NTriples, None).unwrap(),
    );
    assert_eq!(other, after);
}

/// The fence refuses these, so they need no list of moved graphs.
#[test]
fn graph_store_writes_to_a_moved_graph_were_already_refused() {
    let mut m = Moved::new();
    let new = "<urn:item:new> <urn:p> \"new\" .";
    let held = format!("<urn:item:a> <{LABEL}> \"Harbor a\" .");
    let tx = m.store().latest_tx_id().unwrap();
    let before = crate::export_rdf_subset(m.store(), NTriples, Some(MOVED)).unwrap();
    let refused = |result: Result<(i64, usize)>, what: &str| {
        let error = result.expect_err(what).to_string();
        assert!(error.contains("legacy write refused"), "{what}: {error}");
    };
    for told in [false, true] {
        if told {
            m.tell();
        }
        let store = &mut m.0.legacy;
        for body in [new, held.as_str(), ""] {
            let put = crate::replace_rdf_graph(
                store,
                body.as_bytes(),
                NTriples,
                None,
                LATER,
                None,
                None,
                Some(MOVED),
            );
            refused(put, "PUT");
        }
        let g = store.graph_create(MOVED).unwrap();
        for body in [new, held.as_str()] {
            let post = crate::rdf::ingest_rdf_to_graph(
                store,
                body.as_bytes(),
                NTriples,
                None,
                LATER,
                None,
                None,
                g,
            );
            refused(post, "POST");
        }
        refused(
            crate::delete_rdf_graph(store, LATER, None, Some(MOVED)),
            "DELETE",
        );
        assert_eq!(store.latest_tx_id().unwrap(), tx);
    }
    m.0.legacy.set_moved_graphs(Vec::new());
    let after = crate::export_rdf_subset(m.store(), NTriples, Some(MOVED)).unwrap();
    assert_eq!(before, after);
}

#[test]
fn search_refuses_a_sparql_filter_that_reads_a_moved_graph() {
    let mut m = Moved::new();
    m.0.legacy.conn.execute("DELETE FROM vectors", []).unwrap();
    // The parallel path never reaches the fallback; it is checked at the end.
    m.0.legacy.search_config_mut().parallel = false;
    let filter =
        |pattern: String| json!({"query":"harbor","sparql":format!("SELECT ?s {pattern}")});
    let named = |g: &str| filter(format!("WHERE {{ GRAPH <{g}> {{ ?s ?p ?o }} }}"));
    // Without vectors the frozen copy decides which rows are returned.
    let before = tool_search(m.store(), &named(MOVED)).unwrap();
    assert_eq!(entities(&before), ["urn:item:a", "urn:item:shared"]);
    let root = filter("WHERE { ?s ?p ?o }".into());
    let kept = entities(&tool_search(m.store(), &root).unwrap());
    m.tell();
    for request in [
        named(MOVED),
        filter(format!("FROM <{MOVED}> WHERE {{ ?s ?p ?o }}")),
        filter("WHERE { GRAPH ?g { ?s ?p ?o } }".into()),
    ] {
        assert_refused(tool_search(m.store(), &request));
    }
    let after = tool_search(m.store(), &root).unwrap();
    assert_eq!(entities(&after), kept);
    assert!(tool_search(m.store(), &named(OTHER)).is_ok());
    m.0.legacy.search_config_mut().parallel = true;
    assert_refused(tool_search(m.store(), &named(MOVED)));
}

#[test]
fn a_node_search_whose_vector_half_failed_still_names_the_moved_graphs() {
    let mut m = Moved::new();
    let search = |m: &Moved, text: &str| {
        crate::mcp::graphiti::tool_search_nodes(m.store(), &json!({"query":text})).unwrap()
    };
    let broken: [&dyn Fn(&mut Store); 2] = [
        &|s| s.set_embedding_provider(Arc::new(Broken)),
        // The query embeds, and the vector search itself then fails.
        &|s| {
            s.set_embedding_provider(Arc::new(Flat));
            s.conn.execute("DROP TABLE vectors", []).unwrap();
        },
    ];
    for fail in broken {
        fail(&mut m.0.legacy);
        m.0.legacy.set_moved_graphs(Vec::new());
        let before = search(&m, "compass");
        assert_eq!(before["count"], 0);
        assert!(before.get("complete").is_none(), "{before}");
        let labels = search(&m, "harbor");
        assert_ne!(labels["count"], 0, "the ROOT fallback answers");
        m.tell();
        assert_left_out(&search(&m, "compass"));
        let after = search(&m, "harbor");
        assert_left_out(&after);
        assert_eq!(after["nodes"], labels["nodes"], "the fallback is kept");
    }
}

#[test]
fn a_local_query_refuses_a_moved_graph_unless_it_is_pinned() {
    let mut m = Moved::new();
    let text = format!("SELECT ?o WHERE {{ GRAPH <{MOVED}> {{ ?s ?p ?o }} }}");
    let plain = json!({"query":text});
    assert_eq!(
        crate::tool_query(m.store(), &plain).unwrap()["count"],
        2,
        "the frozen copy answers"
    );
    m.store().refuse_moved_query(&plain).unwrap();
    m.tell();
    moved(&m.store().refuse_moved_query(&plain));
    moved(
        &m.store()
            .refuse_moved_query(&json!({"query":"ASK { ?s ?p ?o }","graph":MOVED})),
    );
    for allowed in [
        json!({"query":text,"tx":m.store().latest_tx_id().unwrap()}),
        json!({"query":"SELECT ?s WHERE { ?s ?p ?o }"}),
        json!({"query":format!("ASK {{ GRAPH <{OTHER}> {{ ?s ?p ?o }} }}")}),
    ] {
        m.store().refuse_moved_query(&allowed).unwrap();
    }
}

#[test]
fn a_diff_against_the_present_refuses_a_moved_graph() {
    let mut m = Moved::new();
    let head = DiffSide::Tx(m.store().latest_tx_id().unwrap());
    let run = |m: &Moved, from: &DiffSide, to: &DiffSide, g: &str| {
        diff(m.store(), from, to, Some(g)).map(|cs| cs.inserts.len())
    };
    let start = DiffSide::Tx(0);
    assert_eq!(run(&m, &start, &DiffSide::Main, MOVED).unwrap(), 2);
    m.tell();
    moved(&run(&m, &start, &DiffSide::Main, MOVED));
    moved(&run(&m, &DiffSide::Main, &head, MOVED));
    // Two pinned sides ask for this file's history, which only it has.
    assert_eq!(run(&m, &start, &head, MOVED).unwrap(), 2);
    assert_eq!(run(&m, &start, &DiffSide::Main, OTHER).unwrap(), 1);
}

#[test]
fn a_patch_is_not_already_applied_because_the_frozen_copy_holds_it() {
    let mut m = Moved::new();
    let text =
        format!("INSERT DATA {{ GRAPH <{MOVED}> {{ <urn:item:a> <{LABEL}> \"Harbor a\" }} }}");
    let cs = ChangeSet::parse(&text, SPARQL_UPDATE).unwrap();
    assert_eq!(
        classify(m.store(), &cs).unwrap(),
        crate::changeset_store::PatchState::AlreadyApplied
    );
    m.tell();
    moved(&classify(m.store(), &cs));
}

#[test]
fn an_unpinned_cut_refuses_a_moved_graph() {
    let mut m = Moved::new();
    let spool = tempfile::tempdir().unwrap();
    let store_id = m.store().store_id().unwrap();
    let head = m.store().latest_tx_id().unwrap();
    let cut = |m: &Moved, scope: &str, context: Option<&str>, tx: Option<i64>| {
        let request = serde_json::from_value(match tx {
            None => json!({"graphs":[scope],"context_graphs":context.as_slice(),
                "expected_store_id":store_id}),
            Some(tx) => json!({"graphs":[scope],"context_graphs":context.as_slice(),
                "expected_store_id":store_id,"tx":tx}),
        })
        .unwrap();
        crate::asof_share::cut(m.store(), &request, spool.path(), &Limits::default())
            .map(|_| ())
            .map_err(|error| match error {
                CutError::Refused(error) => error,
                CutError::Aborted(reason) => panic!("{reason:?}"),
            })
    };
    cut(&m, MOVED, None, None).unwrap();
    m.tell();
    moved(&cut(&m, MOVED, None, None));
    moved(&cut(&m, OTHER, Some(MOVED), None));
    cut(&m, MOVED, None, Some(head)).unwrap();
    cut(&m, OTHER, None, None).unwrap();
}

#[test]
fn graph_registry_and_admission_answers_say_that_a_graph_moved() {
    let mut m = Moved::new();
    let list = |m: &Moved, input: Json| crate::tool_graph_list(m.store(), &input).unwrap();
    let one = json!({"graph":MOVED});
    let (all_before, one_before) = (list(&m, json!({})), list(&m, one.clone()));
    assert!(!all_before.to_string().contains("\"moved\""));
    let request = serde_json::from_value(json!({
        "source_store_id":m.store().store_id().unwrap(), "graphs":[MOVED, OTHER]
    }))
    .unwrap();
    let eligible = |m: &Moved| {
        let seen = crate::acquisition::eligibility::observe(m.store(), &request).unwrap();
        serde_json::to_value(seen).unwrap()["graphs"].clone()
    };
    assert_eq!(eligible(&m)[MOVED]["status"], "eligible");
    let pair = json!({"graph_a":MOVED,"graph_b":OTHER});
    crate::mcp::align::tool_align_propose(m.store(), &pair).unwrap();
    m.tell();

    let mut row = list(&m, one);
    assert_eq!(row["graphs"][0]["moved"], true);
    row["graphs"][0].as_object_mut().unwrap().remove("moved");
    assert_eq!(row, one_before);
    let mut all = list(&m, json!({}));
    for row in all["graphs"].as_array_mut().unwrap() {
        let is_moved = GRAPHS.contains(&row["iri"].as_str().unwrap());
        let marked = row.as_object_mut().unwrap().remove("moved");
        assert_eq!(marked, is_moved.then_some(json!(true)));
    }
    assert_eq!(all, all_before);
    let graphs = eligible(&m);
    assert_eq!(graphs[MOVED]["status"], "refused");
    assert_eq!(graphs[OTHER]["status"], "eligible");
    assert_refused(crate::mcp::align::tool_align_propose(m.store(), &pair));
}

#[test]
fn a_construct_export_refuses_a_moved_graph() {
    let mut m = Moved::new();
    let export = |m: &Moved, dataset: &str, pattern: &str| {
        let query = format!("CONSTRUCT {{ ?s ?p ?o }} {dataset} WHERE {{ {pattern} }}");
        crate::export_rdf_construct(m.store(), NTriples, &query).map(|(bytes, _)| bytes)
    };
    let from = format!("FROM <{MOVED}>");
    let inside = |g: &str| format!("GRAPH <{g}> {{ ?s ?p ?o }}");
    let everywhere = "GRAPH ?g { ?s ?p ?o }";
    frozen(&export(&m, "", &inside(MOVED)).unwrap());
    frozen(&export(&m, &from, "?s ?p ?o").unwrap());
    frozen(&export(&m, "", everywhere).unwrap());
    let kept = |m: &Moved| {
        [
            export(m, "", &inside(OTHER)).unwrap(),
            export(m, "", "?s ?p ?o").unwrap(),
        ]
    };
    let before = kept(&m);
    m.tell();
    moved(&export(&m, "", &inside(MOVED)));
    moved(&export(&m, &from, "?s ?p ?o"));
    moved(&export(&m, "", everywhere));
    assert_eq!(before, kept(&m));
}

#[test]
fn projection_rows_come_from_the_frozen_copy_and_are_refused() {
    let mut m = Moved::new();
    let def = crate::config::ProjectionConfig {
        name: "labels".into(),
        key: LABEL.into(),
        columns: Vec::new(),
        validity: true,
    };
    m.0.legacy
        .install_projections(std::slice::from_ref(&def))
        .unwrap();
    let rows = |m: &Moved, graph: &str| {
        let q = crate::ProjectionRows {
            graph,
            ..Default::default()
        };
        m.store().projection_rows(&def, &q)
    };
    let validity = |m: &Moved, graphs: &[&str]| m.store().projection_validity(&def, "", graphs);
    frozen(rows(&m, MOVED).unwrap().to_string().as_bytes());
    validity(&m, &[OTHER, MOVED]).unwrap();
    let kept = (rows(&m, OTHER).unwrap(), rows(&m, "").unwrap());
    m.tell();
    moved(&rows(&m, MOVED));
    moved(&validity(&m, &[OTHER, MOVED]));
    assert_eq!(kept, (rows(&m, OTHER).unwrap(), rows(&m, "").unwrap()));
}

#[test]
fn a_verdict_a_history_and_a_repair_plan_refuse_a_moved_graph() {
    let mut m = Moved::new();
    // Written by the owner after the move, so the copy says "unsatisfied".
    let claim = format!("ASK {{ GRAPH <{MOVED}> {{ $target ?p ?o }} }}");
    let check = json!({"claim":claim,"target":"urn:item:after"});
    let verdict = |m: &Moved, input: &Json| crate::tool_policy_check(m.store(), input);
    assert_eq!(verdict(&m, &check).unwrap()["outcome"], "unsatisfied");
    let history = json!({"iri":"urn:item:a","graph":MOVED,
        "source_store_id":m.store().store_id().unwrap()});
    let read = |m: &Moved| crate::tool_entity_history(m.store(), &history);
    frozen(read(&m).unwrap().to_string().as_bytes());
    let plan = json!({"source":"producer","repair":"test","graph":MOVED});
    let planned = crate::tool_retract_source(&mut m.0.legacy, &plan).unwrap();
    assert_ne!(planned["planned"], 0, "{planned}");
    m.tell();
    moved(&verdict(&m, &check));
    moved(&read(&m));
    moved(&crate::tool_retract_source(&mut m.0.legacy, &plan));
    let mut pinned = check;
    pinned["tx"] = json!(m.store().latest_tx_id().unwrap());
    assert_eq!(verdict(&m, &pinned).unwrap()["outcome"], "unsatisfied");
}

#[test]
fn a_proposal_plan_names_the_graphs_it_could_not_scan() {
    let mut m = Moved::new();
    let input = json!({"kind":"shape","target":"labels","proposer":"agent/test",
        "diff":"@prefix sh: <http://www.w3.org/ns/shacl#> . \
                <urn:shape> a sh:NodeShape ; sh:targetClass <urn:T> ."});
    crate::tool_propose_schema_change(m.store(), &input).unwrap();
    let plan = |m: &Moved| {
        crate::tool_list_proposals(m.store(), &json!({"plan":true})).unwrap()["proposals"][0]["plan"]
            .clone()
    };
    let before = plan(&m);
    assert!(before["named_graphs"].is_array(), "{before}");
    assert!(before.get("moved_graphs").is_none(), "{before}");
    m.tell();
    let mut after = plan(&m);
    let named = after.as_object_mut().unwrap().remove("moved_graphs");
    assert_eq!(named, Some(json!(GRAPHS)));
    assert_eq!(after, before);
}
