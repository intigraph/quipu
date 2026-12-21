//! Exact per-row graph provenance across the relay and a lead's draft.
use super::*;

const EX: &str = "urn:example:";

fn query(e: &LocalEndpoint, text: &str) -> Value {
    let answer = e.query(Some("lead-a"), &json!({"query": text}), &[]);
    assert_eq!(answer.status, 200, "{:?}", answer.body);
    answer.body
}

/// Each row's bindings paired with its graphs, ordered for comparison.
fn by_row(body: &Value, var: &str) -> Vec<(String, Value)> {
    let rows = body["rows"].as_array().unwrap();
    let graphs = body["row_graphs"].as_array().unwrap();
    assert_eq!(rows.len(), graphs.len(), "{body}");
    let mut out: Vec<(String, Value)> = rows
        .iter()
        .zip(graphs)
        .map(|(r, g)| (r[var].to_string(), g.clone()))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// A relay fact joined to a draft fact names both graphs, while a row whose
/// every pattern matched inside the draft names only the draft.
fn populated() -> (Fixture, LocalEndpoint) {
    let f = fixture();
    let e = endpoint(&f.manifest);
    let draft = "ex:item1 ex:draftNote \"local annotation\" . ex:item1 a ex:Note . \
                 ex:item2 ex:title \"draft title\" ; ex:draftNote \"draft only\" . ex:item2 a ex:Note .";
    let written = e.knot(Some("lead-a"), &knot(A_DRAFT, draft));
    assert_eq!(written.status, 200, "{:?}", written.body);
    (f, e)
}

#[test]
fn a_join_across_relay_and_draft_names_each_rows_exact_graphs() {
    let (_f, e) = populated();
    let body = query(
        &e,
        &format!(
            "SELECT ?t ?n FROM <{RELAY_GRAPH}> FROM <{A_DRAFT}> \
             WHERE {{ ?s <{EX}title> ?t ; <{EX}draftNote> ?n }} ORDER BY ?t LIMIT 10"
        ),
    );
    assert_eq!(body["graph_provenance"], "exact", "{body}");
    assert_eq!(body["graphs"], json!([A_DRAFT, RELAY_GRAPH]));
    assert_eq!(
        by_row(&body, "t"),
        vec![
            ("\"draft title\"".into(), json!([A_DRAFT])),
            (
                "\"relay sentinel entry\"".into(),
                json!([A_DRAFT, RELAY_GRAPH])
            ),
        ],
        "{body}"
    );
}

#[test]
fn union_optional_and_named_graph_rows_name_only_their_sources() {
    let (_f, e) = populated();
    let titles = query(
        &e,
        &format!(
            "SELECT DISTINCT ?t FROM <{RELAY_GRAPH}> FROM <{A_DRAFT}> WHERE {{ ?s <{EX}title> ?t }}"
        ),
    );
    assert_eq!(titles["graph_provenance"], "exact", "{titles}");
    assert_eq!(
        by_row(&titles, "t"),
        vec![
            ("\"draft title\"".into(), json!([A_DRAFT])),
            ("\"relay sentinel entry\"".into(), json!([RELAY_GRAPH])),
        ]
    );

    // OPTIONAL: an unmatched right side contributes no graph.
    let owners = query(
        &e,
        &format!(
            "SELECT ?t ?o FROM <{RELAY_GRAPH}> FROM <{A_DRAFT}> \
             WHERE {{ ?s <{EX}title> ?t OPTIONAL {{ ?s <{EX}owner> ?o }} }}"
        ),
    );
    assert_eq!(
        by_row(&owners, "t"),
        vec![
            ("\"draft title\"".into(), json!([A_DRAFT])),
            ("\"relay sentinel entry\"".into(), json!([RELAY_GRAPH])),
        ],
        "{owners}"
    );

    // An explicit GRAPH ?g bounded by FROM NAMED attributes each row to ?g.
    let named = query(
        &e,
        &format!(
            "SELECT ?t FROM NAMED <{RELAY_GRAPH}> FROM NAMED <{A_DRAFT}> \
             WHERE {{ GRAPH ?g {{ ?s <{EX}title> ?t }} }}"
        ),
    );
    assert_eq!(named["graph_provenance"], "exact", "{named}");
    assert_eq!(
        by_row(&named, "t"),
        vec![
            ("\"draft title\"".into(), json!([A_DRAFT])),
            ("\"relay sentinel entry\"".into(), json!([RELAY_GRAPH])),
        ]
    );
}

#[test]
fn unattributable_plans_keep_the_dataset_superset() {
    let (_f, e) = populated();
    let counted = query(
        &e,
        &format!(
            "SELECT (COUNT(?s) AS ?n) FROM <{RELAY_GRAPH}> FROM <{A_DRAFT}> WHERE {{ ?s <{EX}title> ?t }}"
        ),
    );
    assert_eq!(counted["graph_provenance"], "dataset", "{counted}");
    assert_eq!(counted["row_graphs"], json!([[A_DRAFT, RELAY_GRAPH]]));

    let path = query(
        &e,
        &format!(
            "SELECT ?t FROM <{RELAY_GRAPH}> FROM <{A_DRAFT}> WHERE {{ ?s <{EX}title>/<{EX}none>? ?t }}"
        ),
    );
    assert_eq!(path["graph_provenance"], "dataset", "{path}");
}

#[test]
fn minus_cannot_see_default_graph_blockers_in_the_named_dataset() {
    let f = fixture();
    let e = endpoint(&f.manifest);
    for (graph, data) in [
        (
            A_DRAFT,
            "ex:a a ex:Note ; ex:value ex:same ; ex:block ex:yes .",
        ),
        (A_WORK, "ex:b a ex:Note ; ex:value ex:same ."),
    ] {
        assert_eq!(e.knot(Some("lead-a"), &knot(graph, data)).status, 200);
    }
    for repeats in [1, 3] {
        let named = format!(" FROM NAMED <{RELAY_GRAPH}>").repeat(repeats);
        let body = query(
            &e,
            &format!(
                "SELECT DISTINCT ?v FROM <{A_DRAFT}> FROM <{A_WORK}>{named}
         WHERE {{ ?s <{EX}value> ?v MINUS {{ GRAPH ?g {{ ?s <{EX}block> ?x }} }} }}"
            ),
        );
        assert_eq!(body["rows"].as_array().unwrap().len(), 1);
        assert_eq!(body["graph_provenance"], "dataset", "{body}");
        assert_eq!(body["row_graphs"], json!([[A_DRAFT, A_WORK, RELAY_GRAPH]]));
    }
}

#[test]
fn volatile_branches_never_claim_exact_provenance() {
    let (_f, e) = populated();
    for (clause, expected) in [
        ("FILTER(RAND() < 0.5)", "dataset"),
        ("FILTER(BOUND(?n))", "exact"),
    ] {
        let body = query(
            &e,
            &format!(
                "SELECT DISTINCT ?key FROM <{RELAY_GRAPH}> FROM <{A_DRAFT}> WHERE {{ \
             {{ ?s <{EX}title> ?title }} UNION {{ ?s <{EX}draftNote> ?n . {clause} }} \
             BIND('constant' AS ?key) }}"
            ),
        );
        assert_eq!(body["rows"].as_array().unwrap().len(), 1);
        assert_eq!(body["graph_provenance"], expected, "{clause}: {body}");
    }
}

#[test]
fn compact_graph_names_cannot_shadow_another_absolute_iri() {
    const FULL: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
    let mut store = Store::open_in_memory().unwrap();
    let time = "2026-12-19T00:00:00Z";
    for (graph, title) in [(FULL, "first"), ("rdf:type", "second"), (A_WORK, "third")] {
        crate::tool_graph_create(&store, &json!({"graph":graph})).unwrap();
        crate::tool_knot(
            &mut store,
            &json!({"graph":graph, "timestamp":time,
            "turtle":format!("{PREFIX}ex:item ex:title \"{title}\" .")}),
        )
        .unwrap();
    }
    // Only queries need the prefix. Loading shapes before writes requires SHACL.
    store
        .load_shapes(
            "prefix",
            "@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .",
            time,
        )
        .unwrap();
    for verbose in [false, true] {
        for other in ["rdf:type", A_WORK] {
            let input = json!({"verbose": verbose, "query": format!("SELECT ?t FROM <{FULL}> FROM <{other}> WHERE {{ ?s <{EX}title> ?t }}")});
            let mut body = crate::tool_query(&store, &input).unwrap();
            let selected = [FULL.to_owned(), other.to_owned()].into_iter().collect();
            let exact = super::super::row_graphs::exact(&store, &input, &body, &selected);
            super::super::provenance::annotate_query(&mut body, &selected, exact);
            if other == A_WORK {
                assert_eq!(body["graph_provenance"], "exact", "{body}");
                assert_eq!(
                    by_row(&body, "t"),
                    vec![
                        ("\"first\"".into(), json!([FULL])),
                        ("\"third\"".into(), json!([A_WORK]))
                    ]
                );
            } else {
                assert_eq!(body["graph_provenance"], "dataset", "{body}");
                assert_eq!(
                    by_row(&body, "t"),
                    vec![
                        ("\"first\"".into(), json!([FULL, other])),
                        ("\"second\"".into(), json!([FULL, other]))
                    ]
                );
            }
        }
    }
}

/// The draft and its inferred companion share a file. Both can join the
/// relay's item by IRI, even though each owner assigns its own term IDs.
#[test]
fn alias_join_respects_partial_grants_and_missing_relay_coverage() {
    const TS: &str = "2026-12-19T01:00:00Z";
    let mut f = fixture();
    let companion = format!("{A_DRAFT}#inferred");
    {
        let mut store = Store::open(f.root.join("a.db").to_str().unwrap()).unwrap();
        let graph = store.graph_create(&companion).unwrap();
        let note = crate::Datum {
            entity: store.intern("urn:example:item1").unwrap(),
            attribute: store.intern("urn:example:draftNote").unwrap(),
            value: crate::Value::Str("derived annotation".into()),
            valid_from: TS.into(),
            valid_to: None,
            op: crate::Op::Assert,
        };
        store
            .transact_to_graph(
                &[note],
                TS,
                None,
                Some(crate::store::inferred::PLANE_SOURCE),
                graph,
            )
            .unwrap();
    }
    f.manifest["sets"][1]["members"] = json!([A_WORK, A_DRAFT, companion]);
    f.manifest["grants"]
        .as_array_mut()
        .unwrap()
        .push(json!({"principal":"lead-a", "graph":companion, "mode":"read"}));
    let e = endpoint(&f.manifest);
    let draft = knot(
        A_DRAFT,
        "ex:item1 a ex:Note ; ex:draftNote \"asserted annotation\" .",
    );
    assert_eq!(e.knot(Some("lead-a"), &draft).status, 200);

    let join = |graph: &str| {
        json!({"query":format!(
            "SELECT ?t ?n FROM <{RELAY_GRAPH}> FROM <{graph}> WHERE {{ ?s <{EX}title> ?t ; <{EX}draftNote> ?n }}"
        )})
    };
    let principal = Some("lead-a");
    let asserted = join(A_DRAFT);
    let inferred = join(&companion);
    let check = |input: &Value, note: &str, minimum: &[&str]| {
        let answer = e.query(principal, input, minimum);
        assert_eq!(answer.status, 200, "{}", answer.body);
        assert_eq!(
            answer.body["rows"],
            json!([{"t":"relay sentinel entry", "n":note}])
        );
        answer
    };
    check(&asserted, "asserted annotation", &["41"]);
    check(&inferred, "derived annotation", &["41"]);

    // Keep the owner attached through the draft grant.
    assert!(e.revoke_grant("lead-a", &companion));
    let denied = e.query(principal, &inferred, &[]);
    assert_eq!(
        (denied.status, denied.reason()),
        (403, Some("scope_not_contained"))
    );
    assert_eq!(denied, e.query(principal, &join(UNKNOWN), &[]));
    check(&asserted, "asserted annotation", &["41"]);
    for (field, value) in [("alias_read", json!(true)), ("entailment", json!("rdfs"))] {
        let mut request = asserted.clone();
        request[field] = value;
        let refusal = e.query(principal, &request, &[]);
        assert_eq!(
            (refusal.status, refusal.reason()),
            (400, Some("unsupported_field"))
        );
        assert!(refusal.body.get("rows").is_none());
    }

    rusqlite::Connection::open(f.root.join("relay.db"))
        .unwrap()
        .execute("DELETE FROM replica_coverage", [])
        .unwrap();
    let partial = check(&asserted, "asserted annotation", &[]);
    for header in ["x-quipu-replica-source-tx", "x-quipu-replica-source-time"] {
        assert_eq!(partial.header(header), Some("unknown"));
    }
    assert_eq!(denied, e.query(principal, &inferred, &["41"]));
    let uncovered = e.query(principal, &asserted, &["41"]);
    assert_eq!(
        (uncovered.status, uncovered.reason()),
        (409, Some("min_source_tx_not_covered"))
    );
    assert_eq!(uncovered.body["source_tx"], "unknown");
    assert!(uncovered.body.get("rows").is_none());

    let search = json!({"query":"relay sentinel", "graph":RELAY_GRAPH, "mode":"keyword"});
    let unavailable = e.search(principal, &search, &[]);
    assert_eq!(
        (unavailable.status, unavailable.reason()),
        (503, Some("index_unknown"))
    );
    assert!(unavailable.body.get("results").is_none());
}
