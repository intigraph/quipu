//! `GRAPH ?g` on a split store answers as one store holding the same data, or
//! refuses. It never answers 200 with rows missing.
//!
//! One store holds every graph. The split one keeps `urn:central` in the
//! legacy file and `urn:owned` in an owner file, both files interning both
//! graph names under different ids.
use super::*;

const CENTRAL: &str = "urn:central";
const OWNED: &str = "urn:owned";
const CENTRAL_EMPTY: &str = "urn:central-empty";
const OWNED_EMPTY: &str = "urn:owned-empty";
/// In the legacy file, but not a graph-set member.
const UNLISTED: &str = "urn:unlisted";
const ROOT: &str = quipu::schema::ROOT_GRAPH_IRI;

const CENTRAL_DATA: &str = "<urn:shared> <urn:p> \"central\" .
<urn:c> <urn:p> \"c\" .
<urn:c> <urn:link> <urn:shared> .
<urn:c> <urn:in> <urn:central> .";
const OWNED_DATA: &str = "<urn:shared> <urn:p> \"owned\" .
<urn:o> <urn:p> \"o\" .
<urn:o> <urn:link> <urn:shared> .
<urn:o> <urn:in> <urn:owned> .
<urn:o> <urn:other> <urn:central> .";
const ROOT_DATA: &str = "<urn:central> <urn:label> \"Central\" .
<urn:owned> <urn:label> \"Owned\" .
<urn:owned-empty> <urn:label> \"Owned, empty\" .";

struct Split {
    _router: GraphSetRouter,
    _dir: tempfile::TempDir,
    split: SharedStore,
    single: SharedStore,
}

fn fill(store: &mut Store, central: bool, owned: bool) {
    if central {
        // ROOT is graph 0; `write_data` would register a named graph.
        quipu::rdf::ingest_rdf_to_graph(
            store,
            ROOT_DATA.as_bytes(),
            oxrdfio::RdfFormat::NTriples,
            None,
            "2026-01-01T00:00:00Z",
            None,
            None,
            0,
        )
        .unwrap();
    }
    for (wanted, graph, data) in [
        (central, CENTRAL, CENTRAL_DATA),
        (central, UNLISTED, "<urn:u> <urn:p> \"u\" ."),
        (owned, OWNED, OWNED_DATA),
    ] {
        if wanted {
            write_data(store, graph, data);
        }
    }
    for (wanted, graph) in [(central, CENTRAL_EMPTY), (owned, OWNED_EMPTY)] {
        if wanted {
            store.graph_create(graph).unwrap();
        }
    }
}

fn split() -> Split {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut single = Store::open_in_memory().unwrap();
    fill(&mut single, true, true);
    let mut source = adopted(&root, "legacy");
    // The fenced names stay registered in the legacy file, without facts.
    source.graph_create(OWNED).unwrap();
    source.graph_create(OWNED_EMPTY).unwrap();
    fill(&mut source, true, false);
    let mut routed = adopted(&root, "unspaced");
    fill(&mut routed, false, true);
    drop(routed);
    let path = root.join("application.db");
    quipu::store::respace::respace_file(&root.join("unspaced.db"), &path, 3).unwrap();
    let routed = Store::open(path.to_str().unwrap()).unwrap();
    assert_ne!(
        source.lookup(OWNED).unwrap(),
        routed.lookup(OWNED).unwrap(),
        "the regression needs one graph name under two ids"
    );
    let pin = |store: &Store, file: &str, graph: &str| Route {
        graph: graph.into(),
        file_id: file.into(),
        store_id: store.store_id().unwrap(),
        log_epoch: store.log_epoch().unwrap(),
        generation: 1,
        policy: "policy-v1".into(),
    };
    let catalog = Arc::new(
        GraphSetCatalog::new(
            1,
            &source.store_id().unwrap(),
            vec![GraphSet {
                owner: pin(&routed, "application", OWNED),
                graphs: vec![OWNED.into(), OWNED_EMPTY.into()],
            }],
            Budget {
                max_owners: 1,
                queued_per_owner: 1,
                readers_per_owner: 1,
                max_queued: 1,
                max_connections: 6,
            },
            8,
        )
        .unwrap()
        .with_legacy_graphs(
            pin(&source, "legacy", ROOT),
            vec![ROOT.into(), CENTRAL.into(), CENTRAL_EMPTY.into()],
        )
        .unwrap(),
    );
    for graph in [OWNED, OWNED_EMPTY] {
        source.fence_routed_graph(graph, 1, 1).unwrap();
    }
    let admission = ComposedReadAdmission::for_graph_sets(
        catalog.clone(),
        1024,
        3,
        1,
        ComposedReadReservation {
            runtime_bytes: 16 << 20,
            view_bytes: 16 << 20,
            query_bytes: 32 << 20,
            max_response_bytes: 1 << 20,
        },
    )
    .unwrap();
    let owner = GraphSetOwner::prepare(
        catalog.clone(),
        &root,
        OWNED,
        routed,
        "policy-v1",
        admission.allocation(),
    )
    .unwrap();
    let router = GraphSetRouter::admit(catalog, &source, vec![owner]).unwrap();
    let state = Arc::new(StoreHandle::writer_only(source));
    let dataset = GraphSetDataset::from_router(
        &router,
        &root,
        state.writer.clone(),
        "policy-v1",
        admission.allocation(),
    )
    .unwrap();
    let registry_path = root.join("registry.json");
    std::fs::write(&registry_path, registry()).unwrap();
    let serving = Serving {
        dataset,
        admission,
        timeout: Duration::from_secs(10),
        auth: quipu::config::ServerConfig {
            crew_credentials_file: Some(registry_path.to_string_lossy().into()),
            ..Default::default()
        },
        before_recheck: None,
    };
    state.central_reads.set(Arc::new(serving)).ok().unwrap();
    Split {
        _router: router,
        _dir: dir,
        split: state,
        single: Arc::new(StoreHandle::writer_only(single)),
    }
}

/// Status and order-free rows (SELECT) or the raw answer (ASK and errors).
async fn answer(state: &SharedStore, query: &str, accept: &str) -> (StatusCode, Vec<String>) {
    let input = json!({"query": query, "verbose": true});
    let (status, body) = request(state.clone(), input, accept, Some("named_bearer")).await;
    let body: JsonValue = serde_json::from_slice(&body).unwrap();
    let rows = body
        .get("rows")
        .or_else(|| body.pointer("/results/bindings"))
        .and_then(JsonValue::as_array);
    let mut rows = rows.map_or_else(
        || vec![body.to_string()],
        |rows| rows.iter().map(ToString::to_string).collect::<Vec<_>>(),
    );
    rows.sort();
    (status, rows)
}

/// What is wrong with the pair of answers, or `None` when both hold `count`
/// equal rows.
async fn mismatch(f: &Split, query: &str, count: usize) -> Option<String> {
    for accept in ["", "application/sparql-results+json"] {
        let single = answer(&f.single, query, accept).await;
        if single.0 != StatusCode::OK || single.1.len() != count {
            return Some(format!("fixture wants {count}: {query}: {single:?}"));
        }
        let split = answer(&f.split, query, accept).await;
        if split != single {
            return Some(format!(
                "{query} ({accept}):\n split {split:?}\n single {single:?}"
            ));
        }
    }
    None
}

async fn assert_equal(f: &Split, query: &str, count: usize) {
    assert_eq!(mismatch(f, query, count).await, None);
}

async fn assert_refused(f: &Split, query: &str, reason: &str) {
    let (status, body) = answer(&f.split, query, "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body:?}");
    assert!(body[0].contains(reason), "{query}: {body:?}");
}

fn values(graphs: &[&str]) -> String {
    let graphs: String = graphs.iter().map(|g| format!("<{g}> ")).collect();
    format!("VALUES ?g {{ {graphs}}}")
}

fn from_named(graphs: &[&str]) -> String {
    graphs
        .iter()
        .map(|g| format!("FROM NAMED <{g}> "))
        .collect()
}

const ALL: [&str; 4] = [CENTRAL, OWNED, CENTRAL_EMPTY, OWNED_EMPTY];

#[tokio::test]
async fn values_bound_graph_variables_answer_as_one_store() {
    let f = split();
    for (graphs, facts) in [
        (&[CENTRAL][..], 4),
        (&[OWNED][..], 5),
        (&[CENTRAL, OWNED][..], 9),
        (&[OWNED, CENTRAL][..], 9),
        (&[OWNED, OWNED][..], 10),
        (&[OWNED_EMPTY][..], 0),
        (&[CENTRAL_EMPTY][..], 0),
        (&ALL[..], 9),
    ] {
        let bound = values(graphs);
        for named in [String::new(), from_named(graphs), from_named(&ALL)] {
            let ask =
                |select: &str, body: &str| format!("SELECT {select} {named} WHERE {{ {body} }}");
            // Either operand order, and a VALUES in the solution modifier.
            for query in [
                ask("?g ?s ?p ?o", &format!("{bound} GRAPH ?g {{ ?s ?p ?o }}")),
                ask("?g ?s ?p ?o", &format!("GRAPH ?g {{ ?s ?p ?o }} {bound}")),
                format!("{} {bound}", ask("?g ?s ?p ?o", "GRAPH ?g { ?s ?p ?o }")),
            ] {
                assert_equal(&f, &query, facts).await;
            }
            // COUNT answers one row even over nothing; the row's value is compared.
            let counted = ask(
                "(COUNT(*) AS ?n)",
                &format!("{bound} GRAPH ?g {{ ?s ?p ?o }}"),
            );
            assert_equal(&f, &counted, 1).await;
        }
    }
}

#[tokio::test]
async fn graph_variable_forms_answer_as_one_store() {
    let f = split();
    let mut wrong = Vec::new();
    // FROM NAMED alone would leave the default graph empty.
    let clauses = format!("FROM <{ROOT}> {}", from_named(&ALL));
    let both = values(&[CENTRAL, OWNED]);
    // (clauses after SELECT, body, rows on the single store). Every VALUES
    // form runs with and without FROM NAMED.
    for (select, body, rows) in [
        // Empty graphs are still graphs: one solution each, never two.
        ("?g", format!("{} GRAPH ?g {{ }}", values(&ALL)), 4),
        (
            "?g ?s",
            format!("{both} OPTIONAL {{ GRAPH ?g {{ ?s <urn:link> <urn:shared> }} }}"),
            2,
        ),
        (
            "?g ?s",
            format!(
                "{} OPTIONAL {{ GRAPH ?g {{ ?s <urn:link> ?o }} }}",
                values(&ALL)
            ),
            4,
        ),
        (
            "?g ?s ?l",
            format!(
                "{both} GRAPH ?g {{ ?s <urn:p> ?v }} OPTIONAL {{ GRAPH ?g {{ ?s <urn:link> ?l }} }}"
            ),
            4,
        ),
        (
            "?g ?v",
            format!(
                "{both} {{ GRAPH ?g {{ <urn:c> <urn:p> ?v }} }} UNION {{ GRAPH ?g {{ <urn:o> <urn:p> ?v }} }}"
            ),
            2,
        ),
        (
            "?g",
            format!(
                "{} FILTER EXISTS {{ GRAPH ?g {{ ?s <urn:p> ?v }} }}",
                values(&ALL)
            ),
            2,
        ),
        (
            "?g",
            format!(
                "{} FILTER NOT EXISTS {{ GRAPH ?g {{ ?s <urn:p> ?v }} }}",
                values(&ALL)
            ),
            2,
        ),
        (
            "?g ?s",
            format!(
                "{both} GRAPH ?g {{ ?s <urn:p> ?v }} \
                 FILTER NOT EXISTS {{ GRAPH ?g {{ ?s <urn:link> ?l }} }}"
            ),
            2,
        ),
        (
            "?g ?s",
            format!(
                "{both} GRAPH ?g {{ ?s <urn:p> ?v }} MINUS {{ GRAPH ?g {{ ?s <urn:link> ?l }} }}"
            ),
            2,
        ),
        (
            "?g ?v",
            format!("{{ SELECT ?g ?v WHERE {{ {both} GRAPH ?g {{ <urn:shared> <urn:p> ?v }} }} }}"),
            2,
        ),
        (
            "?g ?v",
            format!("{both} {{ SELECT ?g ?v WHERE {{ GRAPH ?g {{ ?s <urn:p> ?v }} }} }}"),
            4,
        ),
        (
            "?g ?n",
            format!(
                "{} {{ SELECT ?g (COUNT(?s) AS ?n) WHERE {{ GRAPH ?g {{ ?s ?p ?o }} }} GROUP BY ?g }}",
                values(&ALL)
            ),
            2,
        ),
        // The graph name joins ordinary data: ROOT facts and its own facts.
        (
            "?g ?l ?s",
            format!("{both} ?g <urn:label> ?l . GRAPH ?g {{ ?s <urn:p> ?v }}"),
            4,
        ),
        ("?g ?s", format!("{both} GRAPH ?g {{ ?s <urn:in> ?g }}"), 2),
        (
            "?g ?h",
            format!(
                "{both} GRAPH ?g {{ ?s <urn:other> ?h }} GRAPH <urn:central> {{ ?c <urn:in> ?h }}"
            ),
            1,
        ),
        (
            "?g ?o",
            format!("{both} GRAPH ?g {{ ?s <urn:link>/<urn:p> ?o }}"),
            2,
        ),
        ("DISTINCT ?g", format!("{both} GRAPH ?g {{ ?s ?p ?o }}"), 2),
        (
            "?g ?s",
            format!("{both} GRAPH ?g {{ ?s <urn:p> ?v }} FILTER(?g = <urn:owned>)"),
            2,
        ),
        (
            "?g ?s",
            format!("{both} GRAPH ?g {{ ?s <urn:p> ?v }} FILTER(CONTAINS(STR(?g), \"own\"))"),
            2,
        ),
        (
            "(COUNT(DISTINCT ?s) AS ?n)",
            format!("{both} GRAPH ?g {{ ?s <urn:p> ?v }}"),
            1,
        ),
        (
            "(COUNT(?g) AS ?n)",
            format!("{} OPTIONAL {{ GRAPH ?g {{ ?s ?p ?o }} }}", values(&ALL)),
            1,
        ),
    ] {
        for named in ["", clauses.as_str()] {
            let query = format!("SELECT {select} {named} WHERE {{ {body} }}");
            wrong.extend(mismatch(&f, &query, rows).await);
        }
    }
    for (select, body, rows) in [
        ("?g ?s ?p ?o", "GRAPH ?g { ?s ?p ?o }", 9),
        ("?g", "GRAPH ?g { }", 4),
        (
            "?g ?l ?v",
            "GRAPH ?g { <urn:shared> <urn:p> ?v } OPTIONAL { ?g <urn:label> ?l }",
            2,
        ),
        (
            "?g ?h ?s",
            "GRAPH ?g { ?s <urn:p> ?v } GRAPH ?h { ?s <urn:p> ?w }",
            6,
        ),
        (
            "?s",
            "?x <urn:label> ?l FILTER EXISTS { GRAPH ?x { ?s <urn:p> ?v } }",
            2,
        ),
        (
            "?x",
            "?x <urn:label> ?l FILTER NOT EXISTS { GRAPH ?x { ?s <urn:p> ?v } }",
            1,
        ),
        (
            "?n",
            "{ SELECT (COUNT(*) AS ?n) WHERE { GRAPH ?g { ?s ?p ?o } } }",
            1,
        ),
        ("?g (COUNT(*) AS ?n)", "GRAPH ?g { ?s ?p ?o }", 2),
        (
            "?g ?s",
            "GRAPH ?g { ?s <urn:p> ?v } FILTER(STRSTARTS(STR(?g), \"urn:owned\"))",
            2,
        ),
        (
            "?g ?s",
            "BIND(<urn:owned> AS ?g) GRAPH ?g { ?s <urn:p> ?v }",
            2,
        ),
    ] {
        let group = if select.contains("(COUNT") {
            "GROUP BY ?g"
        } else {
            ""
        };
        let query = format!("SELECT {select} {clauses} WHERE {{ {body} }} {group}");
        wrong.extend(mismatch(&f, &query, rows).await);
    }
    for graphs in [&[OWNED][..], &[OWNED_EMPTY][..]] {
        let bound = values(graphs);
        assert_equal(&f, &format!("ASK {{ {bound} GRAPH ?g {{ ?s ?p ?o }} }}"), 1).await;
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The dataset clauses keep deciding: VALUES never widens them.
#[tokio::test]
async fn values_outside_the_dataset_clauses_stay_outside() {
    let f = split();
    for (clauses, rows) in [
        ("FROM NAMED <urn:owned>", 5),
        ("FROM NAMED <urn:central>", 4),
        // FROM without FROM NAMED activates no named graph.
        ("FROM <urn:owned>", 0),
        ("FROM <urn:central>", 0),
    ] {
        let query = format!(
            "SELECT * {clauses} WHERE {{ {} GRAPH ?g {{ ?s ?p ?o }} }}",
            values(&[CENTRAL, OWNED])
        );
        assert_equal(&f, &query, rows).await;
    }
    // Only legacy graphs, members or not, need no composition.
    for (graph, rows) in [(UNLISTED, 1), ("urn:never-created", 0), (ROOT, 0)] {
        let query = format!(
            "SELECT * WHERE {{ {} GRAPH ?g {{ ?s ?p ?o }} }}",
            values(&[graph])
        );
        assert_equal(&f, &query, rows).await;
    }
}

/// A graph variable whose range is not known must not lose a routed graph.
#[tokio::test]
async fn unbounded_graph_variables_refuse_with_the_reason() {
    let f = split();
    let bound = values(&[OWNED]);
    for body in [
        "GRAPH ?g { ?s ?p ?o }".to_owned(),
        "OPTIONAL { GRAPH ?g { ?s ?p ?o } }".to_owned(),
        "?g <urn:label> ?l GRAPH ?g { ?s ?p ?o }".to_owned(),
        "?g <urn:label> ?l FILTER EXISTS { GRAPH ?g { ?s ?p ?o } }".to_owned(),
        "?g <urn:label> ?l FILTER NOT EXISTS { GRAPH ?g { ?s ?p ?o } }".to_owned(),
        "VALUES ?g { UNDEF <urn:owned> } GRAPH ?g { ?s ?p ?o }".to_owned(),
        // Another variable is bound, or only one branch is.
        format!("{bound} GRAPH ?h {{ ?s ?p ?o }}"),
        format!("{{ {bound} GRAPH ?g {{ ?s ?p ?o }} }} UNION {{ GRAPH ?g {{ ?s ?p ?o }} }}"),
        // A subselect hides its own ?g, and its LIMIT counts every graph.
        format!("{bound} {{ SELECT ?s WHERE {{ GRAPH ?g {{ ?s ?p ?o }} }} }}"),
        format!("{bound} {{ SELECT ?g ?s WHERE {{ GRAPH ?g {{ ?s ?p ?o }} }} LIMIT 1 }}"),
        // A match in any graph decides whether the optional row survives.
        format!("{bound} {{ ?x <urn:label> ?l OPTIONAL {{ GRAPH ?g {{ ?s ?p ?o }} }} }}"),
    ] {
        let query = format!("SELECT * WHERE {{ {body} }}");
        assert_refused(&f, &query, "FROM NAMED").await;
    }
    // A graph the composed read cannot include is named, never dropped.
    for clauses in ["", "FROM NAMED <urn:owned> FROM NAMED <urn:unlisted>"] {
        let query = format!(
            "SELECT * {clauses} WHERE {{ {} GRAPH ?g {{ ?s ?p ?o }} }}",
            values(&[OWNED, UNLISTED])
        );
        assert_refused(&f, &query, UNLISTED).await;
    }
}

#[tokio::test]
async fn a_caller_without_read_authority_is_refused_not_answered_empty() {
    let f = split();
    let query = format!(
        "SELECT * WHERE {{ {} GRAPH ?g {{ ?s ?p ?o }} }}",
        values(&[CENTRAL, OWNED])
    );
    for class in [None, Some("scoped_named_bearer")] {
        let (status, body) = request(f.split.clone(), json!({"query": query}), "", class).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(String::from_utf8_lossy(&body).contains("composed read denied"));
    }
}

/// A dataset name hides its members from the planner, and `/ask` hides the
/// whole query behind a name. Both used to answer 200 without the routed rows.
#[tokio::test]
async fn split_ask_plans_each_named_query_independently() {
    use quipu::store::{datasets::DatasetMember, queries::StoredQuery};
    const WITH_ROUTED: &str = "urn:dataset:with-routed";
    const LOCAL: &str = "urn:dataset:local";
    let f = split();
    let everything = "SELECT ?g ?s WHERE { GRAPH ?g { ?s <urn:p> ?v } }";
    let bound = "SELECT ?s WHERE { VALUES ?g { <urn:owned> } GRAPH ?g { ?s <urn:p> ?v } }";
    let local = "SELECT ?s WHERE { VALUES ?g { <urn:central> } GRAPH ?g { ?s <urn:p> ?v } }";
    for state in [&f.single, &f.split] {
        let mut store = state.writer.lock();
        for (name, members) in [
            (WITH_ROUTED, &[CENTRAL, OWNED][..]),
            (LOCAL, &[CENTRAL][..]),
        ] {
            let members: Vec<_> = members.iter().map(|g| DatasetMember::new(*g)).collect();
            store
                .dataset_create(name, &members, "2026-01-01T00:00:01Z", None)
                .unwrap();
        }
        for (name, template, dataset) in [
            ("root_labels", "SELECT ?s WHERE { ?s <urn:label> ?v }", None),
            (
                "mixed",
                "SELECT ?g ?s WHERE { VALUES ?g { <urn:central> <urn:owned> } GRAPH ?g { ?s <urn:p> ?v } }",
                None,
            ),
            (
                "expanded",
                "SELECT ?s FROM <urn:dataset:with-routed> WHERE { ?s <urn:p> ?v }",
                None,
            ),
            ("everything", everything, None),
            ("bound", bound, None),
            ("local", local, None),
            (
                "scoped",
                "SELECT ?s WHERE { ?s <urn:p> ?v }",
                Some(WITH_ROUTED),
            ),
            (
                "scoped_local",
                "SELECT ?s WHERE { ?s <urn:p> ?v }",
                Some(LOCAL),
            ),
        ] {
            let query = StoredQuery {
                name: name.into(),
                description: name.into(),
                template: template.into(),
                dataset: dataset.map(Into::into),
                params: Vec::new(),
            };
            store.query_load(&query, "2026-01-01T00:00:02Z").unwrap();
        }
    }
    let over = |clause: &str, name: &str| {
        format!(
            "SELECT * {clause} <{name}> WHERE {{ {{ GRAPH ?g {{ ?s <urn:p> ?v }} }} UNION {{ ?s <urn:p> ?v }} }}"
        )
    };
    assert_equal(&f, &over("FROM NAMED", LOCAL), 2).await;
    assert_refused(&f, &over("FROM NAMED", WITH_ROUTED), OWNED).await;
    assert_refused(
        &f,
        "SELECT * FROM <urn:dataset:with-routed> WHERE { ?s ?p ?o }",
        OWNED,
    )
    .await;
    let input = json!({"query": "SELECT * WHERE { ?s ?p ?o }", "graph": WITH_ROUTED});
    let (status, _) = request(f.split.clone(), input, "", Some("named_bearer")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    for (name, graph, rows) in [
        ("everything", None, 5),
        ("root_labels", None, 3),
        ("local", None, 2),
        ("scoped_local", None, 2),
        ("bound", None, 2),
        ("mixed", None, 4),
        ("scoped", None, 4),
        ("expanded", None, 4),
        ("scoped_local", Some(OWNED), 2),
    ] {
        let mut input = json!({"name": name});
        if let Some(graph) = graph {
            input["graph"] = json!(graph);
        }
        let (status, single) = ask(&f.single, &input, false).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(single["count"], rows, "fixture: {name}: {single}");
        let (status, split) = ask(&f.split, &input, true).await;
        if name == "everything" {
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert!(
                split.to_string().contains(name) && split.to_string().contains("FROM NAMED"),
                "{split}"
            );
        } else {
            assert_eq!(status, StatusCode::OK, "{split}");
            assert_eq!(split, single, "{name}");
        }
    }
    assert_eq!(ask(&f.split, &json!({}), false).await.0, StatusCode::OK);
    let mixed = json!({"name":"mixed"});
    assert_eq!(ask(&f.split, &mixed, false).await.0, StatusCode::FORBIDDEN);
    let dir = f._dir.path();
    std::fs::rename(dir.join("application.db"), dir.join("unavailable.db")).unwrap();
    let (status, body) = ask(&f.split, &mixed, true).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["outcome"], "incomplete-read");
    assert!(body.get("rows").is_none());
    assert_eq!(
        ask(&f.split, &json!({"name":"root_labels"}), false).await.1["count"],
        3
    );
}

/// Store `template` as "both" on both sides. It may read `<urn:dataset:both>`,
/// whose members are in different files when the store is split.
fn load_over_both(f: &Split, template: &str, params: &[(&str, &str)]) {
    use quipu::store::{
        datasets::DatasetMember,
        queries::{StoredParam, StoredQuery},
    };
    for state in [&f.single, &f.split] {
        let mut store = state.writer.lock();
        let members = [CENTRAL, OWNED].map(DatasetMember::new);
        store
            .dataset_create("urn:dataset:both", &members, "2026-01-01T00:00:01Z", None)
            .unwrap();
        let params = params.iter().map(|(name, kind)| StoredParam {
            name: (*name).into(),
            kind: (*kind).into(),
            required: true,
            default: None,
            description: String::new(),
        });
        let query = StoredQuery {
            name: "both".into(),
            description: String::new(),
            template: template.into(),
            dataset: None,
            params: params.collect(),
        };
        store.query_load(&query, "2026-01-01T00:00:02Z").unwrap();
    }
}

/// The routed path writes a query over a dataset anew from its parsed form. A
/// parameter value is still only a value there, or the ask is refused.
#[tokio::test]
async fn split_ask_checks_the_values_of_a_query_it_writes_anew() {
    let f = split();
    let template = "PREFIX p: <urn:p:> SELECT ?s (COUNT(*) AS ?n) FROM <urn:dataset:both> \
                    WHERE { ?s <urn:p> ?v FILTER(?v<5&&?v='{a}'||true) \
                    VALUES ?x { '''a'\n p:x.y.z ''' '{b}' } } GROUP BY ?s";
    load_over_both(&f, template, &[("a", "text"), ("b", "text")]);
    let attack = "} GRAPH ?g { ?other ?p ?leak } } GROUP BY ?s #";
    for b in ["", "it's \"a\\\n", attack] {
        let input = json!({"name": "both", "params": {"a": "x", "b": b}});
        let (status, single) = ask(&f.single, &input, false).await;
        assert_eq!(status, StatusCode::OK, "{single}");
        // One subject is in both graphs.
        assert_eq!(single["count"], 3, "{single}");
        let (status, split) = ask(&f.split, &input, true).await;
        assert_eq!(status, StatusCode::OK, "{split}");
        assert_eq!(split, single);
    }
    let input = json!({"name": "both", "params": {"a": ">", "b": attack}});
    for (state, authenticated) in [(&f.single, false), (&f.split, true)] {
        let (status, body) = ask(state, &input, authenticated).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let body = body.to_string();
        assert!(body.contains("named query 'both' is refused"), "{body}");
        assert!(!body.contains("leak"), "{body}");
    }
}

/// The routed path writes the names anew that the parser made up, and the
/// columns of a `*` in their order. Neither makes a number a change of the query.
#[tokio::test]
async fn split_ask_takes_every_number_in_a_query_it_writes_anew() {
    for template in [
        "SELECT * FROM <urn:dataset:both> WHERE { ?s <urn:p> ?v5 . ?s ?p ?v{n} }",
        "SELECT ?v{n} (COUNT(*) AS ?c) (SUM({n}) AS ?sum) FROM <urn:dataset:both> \
         WHERE { ?s <urn:p> ?v{n} } GROUP BY ?v{n} (STR(?s)) ORDER BY ?v{n} LIMIT {n}",
    ] {
        let f = split();
        load_over_both(&f, template, &[("n", "int")]);
        for n in ["0", "9", "70000", "100000", "9223372036854775807"] {
            let input = json!({"name": "both", "params": {"n": n}});
            let (status, single) = ask(&f.single, &input, false).await;
            assert_eq!(status, StatusCode::OK, "{single}");
            let limited = template.contains("LIMIT") && n == "0";
            assert_eq!(single["count"] == 0, limited, "{single}");
            let (status, split) = ask(&f.split, &input, true).await;
            assert_eq!(status, StatusCode::OK, "{split}");
            assert_eq!(split["count"], single["count"], "{split}");
        }
    }
}

async fn ask(
    state: &SharedStore,
    input: &JsonValue,
    authenticated: bool,
) -> (StatusCode, JsonValue) {
    let app = super::local_reader_tests::app(state, state.central_reads.get().is_some());
    let mut request = Request::post("/ask").header("content-type", "application/json");
    if authenticated {
        request = request.header("authorization", "Bearer test-reader");
    }
    let response = app
        .oneshot(request.body(Body::from(input.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let mut value: JsonValue = serde_json::from_slice(&body).unwrap();
    if let Some(rows) = value.get_mut("rows").and_then(JsonValue::as_array_mut) {
        rows.sort_by_key(JsonValue::to_string);
    }
    (status, value)
}

#[tokio::test]
async fn split_ask_two_routed_owners_require_complete_coverage_and_current_identity() {
    let query = quipu::store::queries::StoredQuery {
        name: "two_owners".into(),
        description: "Read both owners".into(),
        template: "SELECT ?g ?o FROM NAMED <urn:app> FROM NAMED <urn:other> WHERE { GRAPH ?g { <urn:s> <urn:p> ?o } }".into(),
        dataset: None,
        params: Vec::new(),
    };
    let input = json!({"name":query.name});
    for revoke in [false, true] {
        let f = fx(revoke);
        let weak = Arc::downgrade(&f.state);
        write(&mut f.legacy.writer.lock(), "urn:other");
        for state in [&f.legacy, &f.state] {
            state
                .writer
                .lock()
                .query_load(&query, "2026-01-01T00:00:02Z")
                .unwrap();
        }
        let expected = ask(&f.legacy, &input, false).await;
        assert_eq!(expected.1["count"], 2);
        let actual = ask(&f.state, &input, true).await;
        if revoke {
            assert_eq!(actual.0, StatusCode::FORBIDDEN, "{actual:?}");
            assert!(actual.1.get("rows").is_none());
            continue;
        }
        assert_eq!(actual, expected);
        let dir = f._dir.path();
        std::fs::rename(dir.join("other.db"), dir.join("missing.db")).unwrap();
        let (status, body) = ask(&f.state, &input, true).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(body["outcome"], "incomplete-read");
        assert!(body.get("rows").is_none());
        drop(f);
        assert!(weak.upgrade().is_none());
    }
}
