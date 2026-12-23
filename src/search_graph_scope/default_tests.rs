use super::{tests::fixture, *};
use serde_json::json;

#[test]
fn default_all_search_does_not_enumerate_every_unembedded_subject() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let mut s = fixture();
    let label = s
        .lookup("http://www.w3.org/2000/01/rdf-schema#label")
        .unwrap()
        .unwrap();
    let mut data = Vec::new();
    for n in 0..2000 {
        data.push(crate::Datum {
            entity: s.intern(&format!("urn:unembedded:{n}")).unwrap(),
            attribute: label,
            value: crate::Value::Str("unembedded".into()),
            valid_from: tests::AT.into(),
            valid_to: None,
            op: crate::Op::Assert,
        });
    }
    s.transact(&data, tests::AT, None, None).unwrap();
    s.vector_store()
        .embed_entity(
            s.lookup("urn:alpha").unwrap().unwrap(),
            "positive",
            &[1.0, 0.0],
            tests::AT,
        )
        .unwrap();
    let steps = Arc::new(AtomicUsize::new(0));
    let observed = steps.clone();
    s.conn
        .progress_handler(
            100,
            Some(move || {
                observed.fetch_add(1, Ordering::SeqCst);
                false
            }),
        )
        .unwrap();
    let out =
        crate::tool_search(&s, &json!({"embedding":[1.0,0.0],"limit":1,"verbose":true})).unwrap();
    assert_eq!(out["results"][0]["entity"], "urn:alpha");
    let calls = steps.load(Ordering::SeqCst);
    let _: i64 = s
        .conn
        .query_row("SELECT sum(e) FROM facts", [], |r| r.get(0))
        .unwrap();
    let control = steps.load(Ordering::SeqCst) - calls;
    s.conn.progress_handler(0, None::<fn() -> bool>).unwrap();
    assert!(control > 0, "the instrument must see an actual facts scan");
    println!(
        "SQLite progress callbacks (100-step intervals): search={calls}, full-scan positive control={control}"
    );
    assert!(
        calls < 40,
        "ordinary all-graph search enumerated unrelated subjects: {calls}"
    );
}

#[test]
fn omitted_keyword_scope_covers_root_and_named_graphs_with_visible_coverage() {
    let s = fixture();
    let out = crate::tool_search(&s, &json!({"mode":"keyword","query":"shared"})).unwrap();
    assert_eq!(out["count"], 3);
    assert_eq!(out["search_scope"]["selection"], "default");
    assert_eq!(out["search_scope"]["default"], "all");
    assert_eq!(out["search_scope"]["graphs"].as_array().unwrap().len(), 3);
    assert_eq!(out["search_scope"]["index_completeness"], "not_certified");
    assert!(
        out["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["graph"].is_string())
    );
}

#[test]
fn omitted_semantic_scope_finds_named_only_entity_and_exclusion_precedes_limit() {
    let mut s = fixture();
    for (iri, v) in [
        ("urn:root", vec![0.0, 1.0]),
        ("urn:alpha", vec![1.0, 0.0]),
        ("urn:beta", vec![0.8, 0.2]),
    ] {
        s.vector_store()
            .embed_entity(s.lookup(iri).unwrap().unwrap(), iri, &v, tests::AT)
            .unwrap();
    }
    let input = json!({"embedding":[1.0,0.0],"verbose":true,"limit":1});
    assert_eq!(
        crate::tool_search(&s, &input).unwrap()["results"][0]["entity"],
        "urn:alpha"
    );
    s.search_config_mut().exclude_graphs = vec!["urn:graph:a".into()];
    let out = crate::tool_search(&s, &input).unwrap();
    assert_eq!(out["results"][0]["entity"], "urn:beta");
    assert_eq!(
        out["search_scope"]["excluded_graphs"],
        json!(["urn:graph:a"])
    );
    assert!(crate::tool_search(&s, &json!({"embedding":[1.0,0.0],"graph":"urn:graph:a"})).is_err());
}

#[test]
fn legacy_root_default_is_configurable_and_bad_configuration_refuses() {
    let mut s = fixture();
    s.search_config_mut().default_graph_scope = Some("root".into());
    let input = json!({"mode":"keyword","query":"shared"});
    let legacy = crate::tool_search(&s, &input).unwrap();
    assert_eq!(legacy["count"], 1);
    println!("same input: {input}");
    println!(
        "ROOT compatibility: count={}, scope={}",
        legacy["count"], legacy["search_scope"]
    );
    s.search_config_mut().default_graph_scope = Some("all".into());
    let broad = crate::tool_search(&s, &input).unwrap();
    assert_eq!(broad["count"], 3);
    println!(
        "all-graph default: count={}, scope={}",
        broad["count"], broad["search_scope"]
    );
    assert_eq!(
        crate::tool_search(
            &s,
            &json!({"mode":"keyword","query":"shared","all_graphs":true})
        )
        .unwrap()["count"],
        3
    );
    s.search_config_mut().default_graph_scope = Some("typo".into());
    assert!(crate::tool_search(&s, &input).is_err());
    s.search_config_mut().default_graph_scope = Some("all".into());
    s.search_config_mut().exclude_graphs = vec!["not an iri".into()];
    assert!(crate::tool_search(&s, &input).is_err());
}

#[test]
fn exclusions_cover_keyword_and_root_and_deserialize_from_configuration() {
    let mut s = fixture();
    let config: crate::config::SearchConfig = toml::from_str(
        "default_graph_scope = 'all'\nexclude_graphs = ['urn:graph:a', 'urn:quipu:graph:root']\nkeyword = true",
    ).unwrap();
    *s.search_config_mut() = config;
    let out = crate::tool_search(
        &s,
        &json!({"mode":"keyword","query":"shared","verbose":true}),
    )
    .unwrap();
    assert_eq!(out["count"], 1);
    assert_eq!(out["results"][0]["entity"], "urn:beta");
    assert_eq!(out["search_scope"]["graphs"], json!(["urn:graph:b"]));
    assert!(
        crate::tool_search(
            &s,
            &json!({"mode":"keyword","query":"shared","graph":crate::schema::ROOT_GRAPH_IRI})
        )
        .is_err()
    );
}

#[test]
fn unprepared_default_named_semantic_search_refuses_instead_of_returning_root() {
    let mut s = fixture();
    s.search_config_mut().named_graphs = false;
    let err = crate::tool_search(&s, &json!({"embedding":[1.0,0.0]}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("named_graphs = false"));
    assert!(err.contains("bounded backfill"));
    assert!(
        crate::tool_search(
            &s,
            &json!({"embedding":[1.0,0.0],"graph":crate::schema::ROOT_GRAPH_IRI})
        )
        .is_ok()
    );
    assert_eq!(
        crate::tool_search(&s, &json!({"mode":"keyword","query":"shared"})).unwrap()["count"],
        3
    );
}

#[test]
fn configured_default_graphs_replace_the_omitted_scope_and_report_gaps() {
    let mut s = fixture();
    let all = crate::tool_search(&s, &json!({"mode":"keyword","query":"shared"})).unwrap();
    let graphs: Vec<String> = all["search_scope"]["graphs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g.as_str().unwrap().to_owned())
        .collect();
    let named = graphs
        .iter()
        .find(|g| *g != crate::schema::ROOT_GRAPH_IRI)
        .unwrap()
        .clone();
    s.search_config_mut().default_graphs = vec![named.clone(), "urn:test:not-yet-written".into()];
    let out = crate::tool_search(&s, &json!({"mode":"keyword","query":"shared"})).unwrap();
    assert_eq!(out["search_scope"]["selection"], "default");
    assert_eq!(out["search_scope"]["default"], "list");
    assert_eq!(out["search_scope"]["default_source"], "configuration");
    assert_eq!(out["search_scope"]["graphs"], json!([named]));
    assert_eq!(
        out["search_scope"]["default_graphs_unregistered"],
        json!(["urn:test:not-yet-written"])
    );
    assert_eq!(out["count"], 1);
    // An explicit selector still overrides the configured list.
    let root = crate::tool_search(
        &s,
        &json!({"mode":"keyword","query":"shared","graph":crate::schema::ROOT_GRAPH_IRI}),
    )
    .unwrap();
    assert_eq!(
        root["search_scope"]["graphs"],
        json!([crate::schema::ROOT_GRAPH_IRI])
    );
    // The two default settings cannot both be set.
    s.search_config_mut().default_graph_scope = Some("all".into());
    let err = crate::tool_search(&s, &json!({"mode":"keyword","query":"shared"}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("mutually exclusive"), "{err}");
    // A list naming only unregistered graphs refuses rather than searching ROOT.
    s.search_config_mut().default_graph_scope = None;
    s.search_config_mut().default_graphs = vec!["urn:test:not-yet-written".into()];
    let err = crate::tool_search(&s, &json!({"mode":"keyword","query":"shared"}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("registered graph"), "{err}");
}

#[test]
fn prefix_exclusions_follow_registration_and_combine_with_exact_rules() {
    let mut s = fixture();
    let input = json!({"mode":"keyword","query":"shared"});
    let scope = |s: &Store| crate::tool_search(s, &input).unwrap()["search_scope"].clone();
    let original = scope(&s);
    assert_eq!(original["excluded_graph_prefixes"], json!([]));
    assert_eq!(original["prefix_excluded"], 0);
    assert_eq!(
        original["graphs"],
        json!([crate::schema::ROOT_GRAPH_IRI, "urn:graph:a", "urn:graph:b"])
    );
    *s.search_config_mut() = toml::from_str(
        "exclude_graph_prefixes = ['urn:graph:', 'urn:graph:a']\nexclude_graphs = ['urn:example:exact']"
    ).unwrap();
    assert_eq!(scope(&s)["prefix_excluded"], 2);
    for graph in [
        "urn:graph:new",
        "urn:example:exact",
        "urn:example:urn:graph:new",
    ] {
        s.graph_create(graph).unwrap();
    }
    let filtered = scope(&s);
    assert_eq!(filtered["prefix_excluded"], 3);
    assert_eq!(
        filtered["excluded_graph_prefixes"],
        json!(["urn:graph:", "urn:graph:a"])
    );
    assert_eq!(
        filtered["graphs"],
        json!([crate::schema::ROOT_GRAPH_IRI, "urn:example:urn:graph:new"])
    );
    assert!(!filtered.to_string().contains("urn:graph:b"));
    for selection in [
        json!({"graph":"urn:graph:new"}),
        json!({"graphs":["urn:graph:b","urn:example:exact"]}),
    ] {
        let err = GraphScope::parse_keyword(&s, &selection).err().unwrap();
        assert!(
            err.to_string()
                .contains("empty after configured exclusions")
        );
    }
}

#[test]
fn prefix_exclusions_reject_empty_and_root_prefixes() {
    for (prefix, reason) in [
        ("", "nonempty"),
        ("urn:", "ROOT"),
        (crate::schema::ROOT_GRAPH_IRI, "ROOT"),
    ] {
        let message = toml::from_str::<crate::config::SearchConfig>(&format!(
            "exclude_graph_prefixes = ['{prefix}']"
        ))
        .unwrap_err()
        .to_string();
        assert!(
            message.contains("exclude_graph_prefixes") && message.contains(reason),
            "{message}"
        );
    }
}
