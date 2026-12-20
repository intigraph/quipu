use super::*;
use crate::graph_catalog::{Budget, GraphSet, Route};

const ROOT: &str = crate::schema::ROOT_GRAPH_IRI;

fn route(name: &str, graph: &str, store: &str) -> Route {
    Route {
        graph: graph.into(),
        file_id: name.into(),
        store_id: store.into(),
        log_epoch: format!("epoch-{name}"),
        generation: 3,
        policy: "policy-v1".into(),
    }
}

fn catalog(routed: bool) -> GraphSetCatalog {
    let sets = if routed {
        vec![GraphSet {
            owner: route("seeds", "urn:seeds:project", "store-seeds"),
            graphs: vec!["urn:seeds:project".into(), "urn:seeds:ephemeral".into()],
        }]
    } else {
        vec![]
    };
    GraphSetCatalog::new(
        7,
        "legacy",
        sets,
        Budget {
            max_owners: 2,
            queued_per_owner: 1,
            readers_per_owner: 1,
            max_queued: 2,
            max_connections: 6,
        },
        8,
    )
    .unwrap()
    .with_legacy_graphs(
        route("legacy", ROOT, "legacy"),
        vec![ROOT.into(), "urn:reference".into()],
    )
    .unwrap()
}

fn plan_of(text: &str, c: &GraphSetCatalog) -> std::result::Result<DatasetPlan, PlanRefusal> {
    let query = spargebra::SparqlParser::new().parse_query(text).unwrap();
    plan(&query, c, 4)
}

#[test]
fn owner_history_resolves_legacy_scopes_without_weakening_current_plans() {
    let c = catalog(true);
    let parse = |q: &str| spargebra::SparqlParser::new().parse_query(q).unwrap();
    let q = parse("ASK FROM <urn:reference> { ?s ?p ?o }");
    assert_eq!(plan(&q, &c, 4), Ok(DatasetPlan::Legacy));
    assert_eq!(plan_owner_history(&q, &c, 4), composed(&["urn:reference"]));
    assert_eq!(
        plan_owner_history(&parse("ASK {?s ?p ?o}"), &c, 4),
        composed(&[ROOT])
    );
    assert!(plan_owner_history(&parse("ASK FROM <urn:unknown> {?s ?p ?o}"), &c, 4).is_err());
    assert!(plan_owner_history(&parse("ASK {GRAPH ?g {?s ?p ?o}}"), &c, 4).is_err());
    assert!(plan_owner_history(&parse("ASK {SERVICE <urn:remote> {?s ?p ?o}}"), &c, 4).is_err());
}

fn composed(graphs: &[&str]) -> std::result::Result<DatasetPlan, PlanRefusal> {
    Ok(DatasetPlan::Composed {
        graphs: graphs.iter().map(|g| (*g).to_owned()).collect(),
    })
}

#[test]
fn without_routed_graphs_every_query_is_legacy() {
    let c = catalog(false);
    for q in [
        "SELECT * WHERE { ?s ?p ?o }",
        "SELECT * WHERE { GRAPH ?g { ?s ?p ?o } }",
        "SELECT * FROM <urn:anything> WHERE { ?s ?p ?o }",
    ] {
        assert_eq!(plan_of(q, &c), Ok(DatasetPlan::Legacy), "{q}");
    }
}

#[test]
fn queries_that_name_no_routed_graph_stay_legacy() {
    let c = catalog(true);
    for q in [
        "SELECT * WHERE { ?s ?p ?o }",
        "SELECT * WHERE { GRAPH <urn:reference> { ?s ?p ?o } }",
        "SELECT * WHERE { GRAPH <urn:unlisted> { ?s ?p ?o } }",
        "SELECT * FROM <urn:unlisted> WHERE { ?s ?p ?o }",
        "SELECT * FROM NAMED <urn:reference> WHERE { GRAPH ?g { ?s ?p ?o } }",
        "SELECT * WHERE { SERVICE <http://elsewhere/sparql> { ?s ?p ?o } }",
    ] {
        assert_eq!(plan_of(q, &c), Ok(DatasetPlan::Legacy), "{q}");
    }
}

#[test]
fn an_explicit_routed_graph_composes_exactly_the_graphs_read() {
    let c = catalog(true);
    // Implicit default graph is ROOT, so ROOT joins the composition.
    assert_eq!(
        plan_of(
            "SELECT * WHERE { GRAPH <urn:seeds:project> { ?s ?p ?o } }",
            &c
        ),
        composed(&[ROOT, "urn:seeds:project"])
    );
    // An explicit default replaces ROOT.
    assert_eq!(
        plan_of("SELECT * FROM <urn:seeds:project> WHERE { ?s ?p ?o }", &c),
        composed(&["urn:seeds:project"])
    );
    // FROM NAMED fixes what GRAPH ?g ranges; legacy members may join.
    assert_eq!(
        plan_of(
            "SELECT * FROM <urn:reference> FROM NAMED <urn:seeds:project> \
             FROM NAMED <urn:seeds:ephemeral> WHERE { GRAPH ?g { ?s ?p ?o } }",
            &c
        ),
        composed(&["urn:reference", "urn:seeds:ephemeral", "urn:seeds:project"])
    );
    assert_eq!(
        plan_of(
            "ASK { GRAPH <urn:seeds:project> { ?s ?p ?o } GRAPH <urn:reference> { ?s ?p ?o } }",
            &c
        ),
        composed(&[ROOT, "urn:reference", "urn:seeds:project"])
    );
}

#[test]
fn a_variable_graph_over_the_implicit_named_set_refuses() {
    let c = catalog(true);
    assert_eq!(
        plan_of("SELECT ?g WHERE { GRAPH ?g { ?s ?p ?o } }", &c),
        Err(PlanRefusal::VariableGraphNeedsFromNamed)
    );
    // Even next to an explicit routed graph, ?g would still range everything.
    assert_eq!(
        plan_of(
            "SELECT * WHERE { GRAPH <urn:seeds:project> { ?s ?p ?o } GRAPH ?g { ?o ?q ?r } }",
            &c
        ),
        Err(PlanRefusal::VariableGraphNeedsFromNamed)
    );
}

#[test]
fn composed_reads_refuse_unlisted_graphs_service_and_over_limit() {
    let c = catalog(true);
    assert_eq!(
        plan_of(
            "SELECT * WHERE { GRAPH <urn:seeds:project> { ?s ?p ?o } GRAPH <urn:unlisted> { ?s ?p ?o } }",
            &c
        ),
        Err(PlanRefusal::UncomposableGraph("urn:unlisted".into()))
    );
    assert_eq!(
        plan_of(
            "SELECT * WHERE { GRAPH <urn:seeds:project> { ?s ?p ?o } \
             SERVICE <http://elsewhere/sparql> { ?s ?p ?o } }",
            &c
        ),
        Err(PlanRefusal::ServiceInComposedRead)
    );
    let query = spargebra::SparqlParser::new()
        .parse_query(
            "SELECT * FROM NAMED <urn:seeds:project> FROM NAMED <urn:seeds:ephemeral> \
             WHERE { GRAPH ?g { ?s ?p ?o } }",
        )
        .unwrap();
    assert_eq!(
        plan(&query, &c, 1),
        Err(PlanRefusal::TooManyOwners {
            selected: 2,
            limit: 1
        })
    );
}

#[test]
fn membership_lookup_distinguishes_routed_legacy_and_unknown() {
    let c = catalog(true);
    assert_eq!(c.member_is_routed("urn:seeds:ephemeral"), Some(true));
    assert_eq!(c.member_is_routed("urn:reference"), Some(false));
    assert_eq!(c.member_is_routed(ROOT), Some(false));
    assert_eq!(c.member_is_routed("urn:unlisted"), None);
    assert!(c.has_routed_members());
    assert!(!catalog(false).has_routed_members());
}

fn two_owner_catalog() -> GraphSetCatalog {
    GraphSetCatalog::new(
        7,
        "legacy",
        vec![
            GraphSet {
                owner: route("seeds", "urn:seeds:project", "store-seeds"),
                graphs: vec!["urn:seeds:project".into(), "urn:seeds:ephemeral".into()],
            },
            GraphSet {
                owner: route("code", "urn:code:example", "store-code"),
                graphs: vec!["urn:code:example".into()],
            },
        ],
        Budget {
            max_owners: 2,
            queued_per_owner: 1,
            readers_per_owner: 1,
            max_queued: 2,
            max_connections: 6,
        },
        8,
    )
    .unwrap()
    .with_legacy_graphs(route("legacy", ROOT, "legacy"), vec![ROOT.into()])
    .unwrap()
}

// aegis-5yfe D1: the attach limit counts PHYSICAL owners (routed files plus
// legacy), never logical graphs. A Seeds read selects implicit ROOT plus two
// graphs that share ONE owner file: two owners, inside a limit of two.
#[test]
fn graphs_sharing_one_owner_file_count_once_against_the_attach_limit() {
    let c = catalog(true);
    let query = spargebra::SparqlParser::new()
        .parse_query(
            "SELECT * FROM NAMED <urn:seeds:project> FROM NAMED <urn:seeds:ephemeral> \
             WHERE { GRAPH ?g { ?s ?p ?o } }",
        )
        .unwrap();
    assert_eq!(
        plan(&query, &c, 2),
        composed(&[ROOT, "urn:seeds:ephemeral", "urn:seeds:project"])
    );
}

#[test]
fn more_owner_files_than_the_attach_limit_refuse() {
    let c = two_owner_catalog();
    let query = spargebra::SparqlParser::new()
        .parse_query(
            "SELECT * FROM NAMED <urn:seeds:project> FROM NAMED <urn:code:example> \
             WHERE { GRAPH ?g { ?s ?p ?o } }",
        )
        .unwrap();
    assert_eq!(
        plan(&query, &c, 2),
        Err(PlanRefusal::TooManyOwners {
            selected: 3,
            limit: 2
        })
    );
    assert!(matches!(
        plan(&query, &c, 3),
        Ok(DatasetPlan::Composed { .. })
    ));
}
