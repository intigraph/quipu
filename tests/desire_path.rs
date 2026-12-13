//! Grouped Desire Path feedback: the shape admits the connector's real output,
//! refuses raw call content and a rejected call without a reason, and the
//! stored query ranks groups summed across hosts.
#![cfg(feature = "shacl")]

use std::collections::BTreeMap;

use quipu::types::Value;

const SHAPES: &str = include_str!("../shapes/desire-path.ttl");
const QUERY: &str = include_str!("../queries/desire-proposals.ttl");
const ALPHA: &str = include_str!("fixtures/desire-path/groups-alpha.ttl");
const BETA: &str = include_str!("fixtures/desire-path/groups-beta.ttl");
const PREFIXES: &str = "@prefix a: <http://aegis.gastown.local/ontology/> .\n\
                        @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n";

fn group(category: &str, extra: &str) -> String {
    format!(
        "{PREFIXES}a:g a a:DesireGroup ; a:desireCategory \"{category}\" ;\n\
         a:desireTool \"Bash\" ; a:desireSubject \"st work item comments\" ;\n\
         a:desireHost \"alpha\" ; a:occurrenceCount \"2\"^^xsd:integer ;\n\
         a:sessionCount \"1\"^^xsd:integer ;\n\
         a:firstSeen \"2026-12-01T00:00:00Z\"^^xsd:dateTime ;\n\
         a:lastSeen \"2026-12-02T00:00:00Z\"^^xsd:dateTime {extra}.\n"
    )
}

fn conforms(data: &str) -> bool {
    quipu::validate_shapes(SHAPES, data).unwrap().conforms
}

#[test]
fn the_connector_fixtures_conform() {
    assert!(
        conforms(ALPHA),
        "{:#?}",
        quipu::validate_shapes(SHAPES, ALPHA).unwrap().results
    );
    assert!(conforms(BETA));
}

#[test]
fn each_new_category_is_admitted() {
    assert!(conforms(&group("missing-command", "")));
    assert!(conforms(&group("access-request", "")));
    assert!(conforms(&group(
        "rejected-call",
        "; a:rejectionReason \"refused: not available to jobs\" "
    )));
}

#[test]
fn a_rejected_call_needs_its_reason_and_only_it_may_carry_one() {
    assert!(
        !conforms(&group("rejected-call", "")),
        "reasonless rejection"
    );
    assert!(
        !conforms(&group("missing-command", "; a:rejectionReason \"no\" ")),
        "reason on a non-rejection"
    );
}

#[test]
fn malformed_groups_are_refused() {
    for (category, extra) in [
        ("future-category", ""),
        // Raw call content cannot ride on a closed group.
        (
            "env-need",
            "; a:toolInput \"API_TOKEN=hunter2 cargo build\" ",
        ),
        ("env-need", "; a:sessionId \"s1\" "),
        ("env-need", "; a:desireHost \"beta\" "),
    ] {
        assert!(
            !conforms(&group(category, extra)),
            "{category} {extra} accepted"
        );
    }
    let backwards = group("env-need", "").replace("2026-12-01", "2026-12-09");
    assert!(!conforms(&backwards), "firstSeen after lastSeen accepted");
    let zero = group("env-need", "").replace("\"2\"^^", "\"0\"^^");
    assert!(!conforms(&zero), "empty group accepted");
}

fn proposals(store: &quipu::Store, args: &[(&str, &str)]) -> Vec<(String, String, i64, i64)> {
    let query = store
        .query_get("desire_proposals")
        .unwrap()
        .expect("loaded");
    let args: BTreeMap<String, String> = args
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    let result = quipu::sparql::query(store, &query.render(&args).unwrap()).unwrap();
    let text = |v: Option<&Value>| match v {
        Some(Value::Str(s)) => s.clone(),
        other => format!("{other:?}"),
    };
    let int = |v: Option<&Value>| match v {
        Some(Value::Int(n)) => *n,
        other => panic!("expected an integer, got {other:?}"),
    };
    result
        .rows()
        .iter()
        .map(|row| {
            (
                text(row.get("category")),
                text(row.get("subject")),
                int(row.get("hosts")),
                int(row.get("sessionTotal")),
            )
        })
        .collect()
}

#[test]
fn the_stored_query_ranks_groups_across_hosts() {
    let mut store = quipu::Store::open_in_memory().unwrap();
    for data in [ALPHA, BETA] {
        quipu::ingest_rdf(
            &mut store,
            data.as_bytes(),
            oxrdfio::RdfFormat::Turtle,
            None,
            "2026-12-13T00:00:00Z",
            None,
            None,
        )
        .unwrap();
    }
    let shared = quipu::share_queries::from_turtle(QUERY).unwrap();
    assert_eq!(shared.len(), 1);
    store
        .query_load(&shared[0].query, "2026-12-13T00:00:00Z")
        .unwrap();

    let all = proposals(&store, &[]);
    assert_eq!(all.len(), 6, "{all:?}");
    // Sessions are summed over both hosts. The turn pattern carries dp's own
    // count of three per host; the three two-session groups follow.
    assert_eq!(
        all[0],
        ("turn-pattern".into(), "Read -> Grep -> Read".into(), 2, 6)
    );
    assert!(
        all[1..4]
            .iter()
            .all(|(_, _, hosts, sessions)| *hosts == 2 && *sessions == 4)
    );
    assert!(all[4..].iter().all(|(_, _, _, sessions)| *sessions == 2));

    let rejected = proposals(&store, &[("category", "rejected-call")]);
    assert_eq!(rejected, [("rejected-call".into(), "gh:api".into(), 2, 4)]);

    let frequent = proposals(&store, &[("min_sessions", "4")]);
    assert_eq!(frequent.len(), 4, "{frequent:?}");
}

#[test]
fn the_stored_query_file_is_in_canonical_form() {
    let shared = quipu::share_queries::from_turtle(QUERY).unwrap();
    assert_eq!(quipu::share_queries::to_turtle(&shared), QUERY);
}
