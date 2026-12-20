//! The rule-builder's counterfactual example runs against the current API.
//! CLI examples are checked in `src/cli_input/book_examples_tests.rs`.

#[cfg(feature = "reactive-reasoner")]
const LAB: &str = r#"
@prefix hw: <http://example.org/homelab/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
hw:korimako a hw:Host ; rdfs:label "korimako" .
hw:webproxy a hw:Container ; rdfs:label "webproxy" ; hw:runsOn hw:korimako .
hw:traefik a hw:WebApp ; rdfs:label "traefik" ; hw:runsOn hw:webproxy .
hw:grafana a hw:WebApp ; rdfs:label "grafana" ; hw:runsOn hw:webproxy .
hw:pihole a hw:Service ; rdfs:label "pihole" ; hw:runsOn hw:korimako .
"#;

#[cfg(feature = "reactive-reasoner")]
const RULES: &str = r#"
@prefix rule: <http://quipu.local/rule#> .
@prefix ex:   <http://example.org/rules/> .
ex:homelab a rule:RuleSet ; rule:defaultPrefix "http://example.org/homelab/" .
ex:runs_on_transitive a rule:Rule ;
    rule:id "runs_on_transitive" ;
    rule:head "runsOn(?svc, ?host)" ;
    rule:body "runsOn(?svc, ?mid), runsOn(?mid, ?host)" .
"#;

/// The body of the rule-builder's Step 7 example, kept in lockstep with the
/// page. Returns (services on korimako now, services on korimako in the
/// hypothetical, services on korimako after speculate returns).
#[cfg(feature = "reactive-reasoner")]
fn rule_builder_speculate(store: &mut quipu::Store) -> quipu::error::Result<(usize, usize, usize)> {
    use quipu::reasoner::{evaluate, parse_rules};
    use quipu::{Datum, Op, Value};
    use std::sync::Arc;

    let ruleset = parse_rules(RULES, None).expect("rules parse");
    let now = "2026-04-04T00:00:00Z";

    // Materialise the closure once, then keep it current in THIS process:
    // speculate() commits its hypothetical write through transact(), which
    // runs registered observers inside the savepoint.
    evaluate(store, &ruleset, now).expect("evaluate");
    store.add_observer(Arc::new(quipu::ReactiveReasoner::new(ruleset)));

    // Hypothetical: retract every asserted runsOn edge into korimako.
    let korimako = store
        .lookup("http://example.org/homelab/korimako")?
        .expect("korimako");
    let runs_on = store
        .lookup("http://example.org/homelab/runsOn")?
        .expect("runsOn");
    let retractions: Vec<Datum> = store
        .current_facts()?
        .iter()
        .filter(|f| f.attribute == runs_on && f.value == Value::Ref(korimako))
        .map(|f| Datum {
            entity: f.entity,
            attribute: f.attribute,
            value: f.value.clone(),
            valid_from: now.into(),
            valid_to: None,
            op: Op::Retract,
        })
        .collect();

    // Base facts plus the companion inferred graph that holds derivations.
    let on_korimako = "PREFIX hw: <http://example.org/homelab/>
        SELECT DISTINCT ?svc
        FROM <urn:quipu:graph:root> FROM <urn:quipu:graph:root#inferred>
        WHERE { ?svc hw:runsOn hw:korimako }";

    let before = quipu::sparql_query(store, on_korimako)?.rows().len();
    // The callback receives &Store: read the hypothetical state, don't write.
    let during = store.speculate(&retractions, now, |s| {
        Ok(quipu::sparql_query(s, on_korimako)?.rows().len())
    })?;
    let after = quipu::sparql_query(store, on_korimako)?.rows().len();
    Ok((before, during, after))
}

#[cfg(feature = "reactive-reasoner")]
#[test]
fn rule_builder_speculate_example_runs_and_leaves_the_store_unchanged() {
    let mut store = quipu::Store::open_in_memory().unwrap();
    quipu::ingest_rdf(
        &mut store,
        LAB.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-04-01T00:00:00Z",
        None,
        None,
    )
    .expect("load lab data");
    let (before, during, after) = rule_builder_speculate(&mut store).unwrap();
    // webproxy and pihole directly, traefik and grafana derived via webproxy.
    assert_eq!(before, 4);
    // With the direct edges gone the derived ones are withdrawn too.
    assert_eq!(during, 0);
    assert_eq!(after, before, "speculate must roll back");
}
