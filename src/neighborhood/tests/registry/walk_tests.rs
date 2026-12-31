use super::*;
use crate::namespace::{OWL_SAME_AS, RDF_TYPE, RDFS_LABEL};
use crate::{Datum, Op, Value as Term};

mod admission;
mod fairness;

fn fact(store: &Store, s: &str, p: &str, o: &str) -> Datum {
    Datum {
        entity: store.intern(s).unwrap(),
        attribute: store.intern(p).unwrap(),
        value: if p == RDFS_LABEL || p == "http://schema.org/name" {
            Term::Str(o.into())
        } else {
            Term::Ref(store.intern(o).unwrap())
        },
        valid_from: START.into(),
        valid_to: None,
        op: Op::Assert,
    }
}

fn write(store: &mut Store, triples: &[(&str, &str, &str)]) {
    let data: Vec<_> = triples
        .iter()
        .map(|&(s, p, o)| fact(store, s, p, o))
        .collect();
    store.transact(&data, START, None, None).unwrap();
}

fn summary(store: &Store, i: &Value) -> Value {
    let out = crate::tool_search(store, i).unwrap();
    assert_eq!(out["results"], json!([]));
    assert_eq!(out["context_results"], json!([]));
    assert_eq!(out["context"]["outcome"], "NO CONTEXT");
    out["neighborhood"].clone()
}

#[test]
fn distinct_titles_converge_through_untyped_bridges_and_outer_aliases() {
    let mut store = ready();
    write(
        &mut store,
        &[
            ("urn:z", RDFS_LABEL, "engine"),
            ("urn:b", RDFS_LABEL, "engine"),
            ("urn:b", "http://schema.org/name", "engine"),
            ("urn:c", RDFS_LABEL, "engine"),
            ("urn:alias", OWL_SAME_AS, "urn:b"),
            ("urn:alias", RDF_TYPE, "urn:child"),
            ("urn:alias", "urn:part", "urn:bridge"),
            ("urn:c", "urn:part", "urn:bridge"),
            ("urn:outer", "urn:reverse", "urn:bridge"),
            ("urn:winner", OWL_SAME_AS, "urn:outer"),
            ("urn:winner", RDF_TYPE, "urn:child"),
            ("urn:outer", "urn:part", "urn:far"),
            ("urn:bridge", "urn:wrong", "urn:wrong-target"),
            ("urn:wrong-target", RDF_TYPE, "urn:child"),
        ],
    );
    let mut i = input();
    i["neighborhood"]["seed_limit"] = json!(2);
    i["neighborhood"]["direction"] = json!("out");
    i["ontology"] = json!({"names":["architecture","other"],"types":["urn:parent"],"include_inverse_properties":true});
    let s = summary(&store, &i);
    assert_eq!(s["status"], "ok", "{s}");
    assert_eq!(s["seed_count"], 2);
    assert_eq!(s["reached"], 6);
    assert_eq!(s["eligible"], 1);
    i["ontology"]["types"] = json!(["urn:missing"]);
    assert_eq!(summary(&store, &i)["status"], "no_eligible_entities");
}

#[test]
fn expired_titles_and_named_graphs_do_not_seed() {
    let mut store = ready();
    let mut label = fact(&store, "urn:past", RDFS_LABEL, "engine");
    label.valid_to = Some(CHANGE.into());
    store.transact(&[label], START, None, None).unwrap();
    let graph = store.graph_create("urn:other").unwrap();
    let named = fact(&store, "urn:named", RDFS_LABEL, "engine");
    store
        .transact_to_graph(&[named], START, None, None, graph)
        .unwrap();
    let mut i = input();
    assert_eq!(summary(&store, &i)["status"], "no_seeds");
    i["valid_at"] = json!(START);
    assert_eq!(summary(&store, &i)["seed_count"], 1);
    i["valid_at"] = json!(CHANGE);
    assert_eq!(summary(&store, &i)["status"], "no_seeds");
}

#[test]
fn expanded_schema_predicate_refused_without_matches() {
    let mut store = ready();
    store.load_ontology("architecture","<http://www.w3.org/2000/01/rdf-schema#subClassOf> <http://www.w3.org/2000/01/rdf-schema#subPropertyOf> <urn:affects> .",CHANGE).unwrap();
    assert!(
        crate::tool_search(&store, &input())
            .unwrap_err()
            .to_string()
            .contains("schema predicates")
    );
}

fn fanout(store: &mut Store, subject: &str, predicate: &str, count: usize) {
    let edges: Vec<_> = (0..count)
        .map(|n| fact(store, subject, predicate, &format!("urn:target:{n}")))
        .collect();
    store.transact(&edges, START, None, None).unwrap();
}

#[test]
fn hub_boundary_preserves_identity() {
    let mut store = ready();
    write(
        &mut store,
        &[
            ("urn:a", RDFS_LABEL, "engine"),
            ("urn:a", "urn:part", "urn:hub"),
            ("urn:hub", OWL_SAME_AS, "urn:alias"),
        ],
    );
    fanout(&mut store, "urn:hub", "urn:part", 148);
    assert_eq!(summary(&store, &input())["eligible"], 150);
    write(&mut store, &[("urn:hub", "urn:ignore", "urn:last")]);
    let s = summary(&store, &input());
    assert_eq!(s["reasons"], json!(["hub"]));
    assert_eq!(s["eligible"], 2);
    assert_eq!(s["first_incomplete_hop"], 2);
}

#[test]
fn shared_node_cap_gives_second_seed_a_turn() {
    let mut store = ready();
    write(
        &mut store,
        &[
            ("urn:a", RDFS_LABEL, "engine"),
            ("urn:b", RDFS_LABEL, "engine"),
            ("urn:b", "urn:part", "urn:unique"),
            ("urn:unique", RDF_TYPE, "urn:child"),
        ],
    );
    fanout(&mut store, "urn:a", "urn:part", 5000);
    let mut i = input();
    i["neighborhood"]["max_hops"] = json!(1);
    i["ontology"]["types"] = json!(["urn:child"]);
    let s = summary(&store, &i);
    assert_eq!(s["reached"], 5000);
    assert_eq!(s["eligible"], 1);
    assert_eq!(s["reasons"], json!(["node_limit"]));
}

#[test]
fn shared_node_cap_gives_last_bridge_a_turn() {
    let mut store = ready();
    let mut data = vec![fact(&store, "urn:a", RDFS_LABEL, "engine")];
    let mut bridges: Vec<_> = (1..=35).map(|n| format!("urn:bridge:{n}")).collect();
    for bridge in &bridges {
        data.push(fact(&store, "urn:a", "urn:part", bridge));
    }
    // Match the outgoing index order, including across byte boundaries.
    bridges.sort_by_key(|iri| Term::Ref(store.intern(iri).unwrap()).to_bytes());
    for (n, bridge) in bridges.iter().enumerate() {
        for t in 0..149 {
            let target = format!("{bridge}:target:{t}");
            data.push(fact(&store, bridge, "urn:part", &target));
            if n == bridges.len() - 1 {
                data.push(fact(&store, &target, RDF_TYPE, "urn:child"));
            }
        }
    }
    store.transact(&data, START, None, None).unwrap();
    let mut i = input();
    i["neighborhood"]["max_hops"] = json!(2);
    i["ontology"]["types"] = json!(["urn:child"]);
    let s = summary(&store, &i);
    assert_eq!(s["reached"], 5000);
    assert_eq!(s["reasons"], json!(["node_limit"]));
    assert_eq!(s["first_incomplete_hop"], 2);
    // After the seed and bridges, every bridge gets at least 141 turns.
    assert_eq!(s["eligible"], (5000 - 36) / 35);
}

#[test]
fn ignored_predicates_exhaust_scan_budget() {
    let mut store = ready();
    write(&mut store, &[("urn:a", RDFS_LABEL, "engine")]);
    fanout(&mut store, "urn:a", "urn:ignore", 50001);
    let s = summary(&store, &input());
    assert_eq!(s["scanned_edges"], 50000);
    assert_eq!(s["reasons"], json!(["edge_limit"]));
    assert_eq!(s["status"], "partial");
}

#[test]
fn lexical_guard_never_reports_no_seeds() {
    let mut store = ready();
    write(
        &mut store,
        &[
            ("urn:a", RDFS_LABEL, "engine"),
            ("urn:b", RDFS_LABEL, "engine"),
        ],
    );
    store.search_config_mut().keyword_rank_max_documents = 1;
    let s = summary(&store, &input());
    assert_eq!(s["status"], "partial");
    assert_eq!(s["reasons"], json!(["lexical_guard"]));
}

#[test]
fn zero_hops_includes_only_live_seed_identity() {
    let mut store = ready();
    write(
        &mut store,
        &[
            ("urn:a", RDFS_LABEL, "engine"),
            ("urn:a", OWL_SAME_AS, "urn:b"),
            ("urn:b", "urn:part", "urn:c"),
        ],
    );
    let graph = store.graph_create("urn:named").unwrap();
    let other = fact(&store, "urn:b", OWL_SAME_AS, "urn:hidden");
    store
        .transact_to_graph(&[other], START, None, None, graph)
        .unwrap();
    let mut i = input();
    i["neighborhood"]["max_hops"] = json!(0);
    i["neighborhood"]["include_seeds"] = json!(true);
    let out = crate::tool_search(&store, &i).unwrap();
    assert_eq!(out["count"], 1);
    assert_eq!(out["results"][0]["entity"], "urn:a");
    // The seed matches the query vector exactly despite having no shared terms.
    assert_eq!(out["results"][0]["similarity"], 1.0);
    assert_eq!(out["context_results"], out["results"]);
    let s = &out["neighborhood"];
    assert_eq!(s["eligible"], 2);
    assert_eq!(s["reached"], 2);
}

#[test]
fn reached_aliases_do_not_consume_the_second_seeds_turn() {
    let mut store = ready();
    let mut data = vec![
        fact(&store, "urn:a", RDFS_LABEL, "engine"),
        fact(&store, "urn:b", RDFS_LABEL, "engine"),
        fact(&store, "urn:b", "urn:p", "urn:a"),
        fact(&store, "urn:b", "urn:p", "urn:b"),
        fact(&store, "urn:b", "urn:q", "urn:match"),
        fact(&store, "urn:match", RDF_TYPE, "urn:child"),
    ];
    for n in 0..2498 {
        let leaf = format!("urn:leaf:{n}");
        data.push(fact(&store, "urn:a", OWL_SAME_AS, &leaf));
        data.push(fact(&store, "urn:b", "urn:p", &leaf));
    }
    store.transact(&data, START, None, None).unwrap();
    fanout(&mut store, "urn:a", "urn:p", 2500);
    let mut i = input();
    i["neighborhood"]["direction"] = json!("out");
    i["neighborhood"]["via"] = json!(["urn:p", "urn:q"]);
    i["ontology"]["types"] = json!(["urn:child"]);
    let s = summary(&store, &i);
    assert_eq!(s["reached"], 5000);
    assert_eq!(s["reasons"], json!(["node_limit"]));
    assert_eq!(s["eligible"], 1);
}
mod ranking;
