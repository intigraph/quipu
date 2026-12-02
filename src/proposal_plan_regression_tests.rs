//! Proposal 80: unrelated debt and broad vocabulary must not become risk.
use super::tests::*;
use super::*;

#[test]
fn additive_broad_vocabulary_does_not_charge_existing_debt() {
    let mut store = store_with(PEOPLE, 0);
    store.load_shapes("debt", &email_shape(1, 2), T0).unwrap();
    let g = store.graph_create("http://example.org/g/broad").unwrap();
    ingest(&mut store, PEOPLE, g);
    store
        .query_load(
            &StoredQuery {
                name: "people".into(),
                description: "".into(),
                template: "SELECT ?s WHERE { ?s a <http://example.org/Person> }".into(),
                dataset: None,
                params: vec![],
            },
            T0,
        )
        .unwrap();
    // A different prefix binding in another loaded set must not be rewritten
    // when the proposal and the existing sets are composed for validation.
    let unrelated = email_shape(1, 2).replace("http://example.org/", "http://unrelated.example/");
    store.load_shapes("other", &unrelated, T0).unwrap();
    let diff = format!(
        "{PREFIXES}\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
        ex:AgentShape a sh:NodeShape ; sh:targetClass ex:Person ;\n\
        sh:property [ sh:path ex:newProperty ; sh:maxCount 1 ] .\n\
        ex:newProperty rdfs:domain ex:Person ."
    );
    let id = propose(&store, &ProposalKind::Shape, &diff);
    let p = plan(&store, id, 40).unwrap();
    assert_eq!(p.instances_in_scope, 5);
    assert_eq!(p.newly_failing.instances, 0, "{p:#?}");
    assert!(p.stored_queries.is_empty(), "{p:#?}");
    assert!(p.named_graphs.is_empty(), "{p:#?}");
    assert_eq!(p.risk.score, 0, "{p:#?}");
    assert!(gate(&p, None, None).is_ok());
}

#[test]
fn different_shape_same_path_and_component_is_a_new_violation() {
    let mut store = store_with(PEOPLE, 0);
    store.load_shapes("debt", &email_shape(1, 2), T0).unwrap();
    let diff = email_shape(1, 2).replace("PersonShape", "AdditionalShape");
    let id = propose(&store, &ProposalKind::Shape, &diff);
    let p = plan(&store, id, 40).unwrap();
    assert_eq!(p.newly_failing.instances, 1, "{p:#?}");
    assert_eq!(p.newly_failing.violations, 1);
}

#[test]
fn named_graphs_follow_all_newly_failing_instances_not_the_sample() {
    let mut store = store_with(PEOPLE, 0);
    store.load_shapes("people", &email_shape(0, 2), T0).unwrap();
    let g = store.graph_create("http://example.org/g/failing").unwrap();
    ingest(
        &mut store,
        "<http://example.org/erin> a <http://example.org/Person> .",
        g,
    );
    let other = store.graph_create("http://example.org/g/valid").unwrap();
    ingest(
        &mut store,
        "<http://example.org/dave> a <http://example.org/Person> .",
        other,
    );
    let id = propose(&store, &ProposalKind::Shape, &email_shape(1, 2));
    let p = plan(&store, id, 40).unwrap();
    assert_eq!(p.newly_failing.instances, 1);
    assert_eq!(p.named_graphs, ["http://example.org/g/failing"]);
}

#[test]
fn broad_additive_proposal_with_debt_passes_without_override() {
    let data = (0..20)
        .map(|i| format!("<http://example.org/d{i}> a <http://example.org/Person> .\n"))
        .collect::<String>();
    let mut store = store_with(&data, 0);
    store.load_shapes("debt", &email_shape(1, 2), T0).unwrap();
    for i in 0..6 {
        let g = store
            .graph_create(&format!("http://example.org/g/{i}"))
            .unwrap();
        ingest(&mut store, &data, g);
        store
            .query_load(
                &StoredQuery {
                    name: format!("people{i}"),
                    description: "".into(),
                    template: "SELECT ?s WHERE { ?s a <http://example.org/Person> }".into(),
                    dataset: None,
                    params: vec![],
                },
                T0,
            )
            .unwrap();
    }
    let diff = format!(
        "{PREFIXES}\n@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
        ex:AgentShape a sh:NodeShape ; sh:targetClass ex:Person ; sh:property [ sh:path ex:newProperty ; sh:maxCount 1 ] .\n\
        ex:StepShape a sh:NodeShape ; sh:targetSubjectsOf ex:stepPerformer .\n\
        ex:ReactionShape a sh:NodeShape ; sh:targetClass ex:Reaction .\n\
        ex:FiringShape a sh:NodeShape ; sh:targetClass ex:ReactionFiring .\n\
        ex:newProperty rdfs:domain ex:Person ."
    );
    let id = propose(&store, &ProposalKind::Shape, &diff);
    let p = plan(&store, id, 40).unwrap();
    assert_eq!(p.instances_in_scope, 20);
    assert_eq!(p.newly_failing.violations, 0);
    assert_eq!(p.risk.score, 0, "{p:#?}");
    assert_eq!(p.risk.verdict, Verdict::Pass);
    assert!(gate(&p, None, None).is_ok());
}

#[test]
fn graph_scan_is_not_limited_to_twenty_sampled_issues() {
    let data = (0..25)
        .map(|i| format!("<http://example.org/d{i}> a <http://example.org/Person> .\n"))
        .collect::<String>();
    let mut store = store_with(&data, 0);
    store.load_shapes("people", &email_shape(0, 2), T0).unwrap();
    let g = store.graph_create("http://example.org/g/all").unwrap();
    ingest(&mut store, &data, g);
    let id = propose(&store, &ProposalKind::Shape, &email_shape(1, 2));
    let p = plan(&store, id, 40).unwrap();
    assert_eq!(p.newly_failing.instances, 25);
    assert_eq!(p.newly_failing.sample.len(), 20);
    assert_eq!(p.named_graphs, ["http://example.org/g/all"]);
}

#[test]
fn unchanged_anonymous_shapes_keep_identity_when_reordered() {
    let one = format!(
        "{PREFIXES}\nex:S a sh:NodeShape ; sh:targetClass ex:Person ;\n\
        sh:property [ sh:path ex:email ; sh:minCount 1 ], [ sh:path ex:phone ; sh:minCount 1 ] ."
    );
    let two = one
        .replace("sh:path ex:email", "sh:path ex:swap")
        .replace("sh:path ex:phone", "sh:path ex:email")
        .replace("sh:path ex:swap", "sh:path ex:phone");
    let lines = |text: &str| {
        shapes::normalized("people", text)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(lines(&one), lines(&two));
    assert!(shapes::changed_terms(&one, &two).unwrap().is_empty());
}

#[test]
fn adding_a_property_to_an_existing_shape_does_not_charge_queries_for_the_new_term() {
    let old = email_shape(0, 2);
    let new = old.replace("sh:path ex:email", "sh:path ex:newProperty");
    let changed = shapes::changed_terms(&old, &new).unwrap();
    assert!(changed.contains("http://example.org/email"));
    assert!(!changed.contains("http://example.org/newProperty"));
}

#[test]
fn adding_an_anonymous_sibling_preserves_existing_debt_and_distinct_sources() {
    let mut store = store_with(PEOPLE, 0);
    store.load_shapes("people", &email_shape(1, 2), T0).unwrap();
    let diff = email_shape(1, 2).replace(
        "sh:maxCount 2 ]",
        "sh:maxCount 2 ], [ sh:path ex:email ; sh:minCount 2 ]",
    );
    let id = propose(&store, &ProposalKind::Shape, &diff);
    let p = plan(&store, id, 40).unwrap();
    // Dave and Erin fail the new shape; Erin's existing minCount debt remains
    // attributed to the original source, never counted a second time.
    assert_eq!(p.newly_failing.instances, 2, "{p:#?}");
    assert_eq!(p.newly_failing.violations, 2);
}
