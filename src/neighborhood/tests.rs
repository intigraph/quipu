use super::*;
use serde_json::json;

fn input() -> Value {
    json!({"graph":"urn:quipu:graph:root","mode":"hybrid","query":"costs",
        "neighborhood":{"scope":"strict","seed_query":"engine","via":["urn:affects"]},
        "ontology":{"names":["architecture"]},"embedding":[1,0]})
}

#[test]
fn paired_controls_and_defaults() {
    let r = parse(&input()).unwrap();
    assert_eq!(
        (r.limit, r.alpha, r.rrf_k, r.fusion.as_str()),
        (10, 0.5, 60., "rrf")
    );
    assert!(!r.explain);
    assert!(r.ontology.include_subclasses && r.ontology.include_subproperties);
    assert!(!r.ontology.include_inverse_properties);
    assert_eq!((r.neighborhood.seed_limit, r.neighborhood.max_hops), (3, 2));
    for key in ["ontology", "neighborhood"] {
        let mut i = input();
        i.as_object_mut().unwrap().remove(key);
        assert!(requested(&i) && parse(&i).is_err());
    }
}

#[test]
fn rejects_positional_arrays_for_strict_objects() {
    for (key, array) in [
        (
            "neighborhood",
            json!([
                "strict",
                "engine",
                "keyword",
                3,
                2,
                "both",
                ["urn:affects"],
                false
            ]),
        ),
        ("ontology", json!([["architecture"], [], true, true, false])),
    ] {
        let mut request = input();
        request[key] = array;
        assert!(parse(&request).is_err(), "{key}");
    }
}

#[test]
fn invalid_controls() {
    for key in [
        "anchor",
        "anchor_mode",
        "entity_type",
        "infer_types",
        "fields",
        "require_complete",
        "filters",
        "structured_query",
        "group_ids",
        "ranking",
        "tx",
        "graphs",
        "all_graphs",
        "via",
    ] {
        let mut i = input();
        i[key] = json!(false);
        assert!(parse(&i).is_err(), "{key}");
    }
    for (key, value) in [
        ("graph", json!("urn:g")),
        ("mode", json!("auto")),
        ("query", json!(" ")),
        ("embedding", Value::Null),
        ("valid_at", json!("yesterday")),
        ("alpha", json!(0)),
        ("alpha", json!(1)),
        ("rrf_k", json!(0.9)),
        ("fusion", json!("other")),
        ("limit", json!(-1)),
    ] {
        let mut i = input();
        i[key] = value;
        assert!(parse(&i).is_err(), "{key}");
    }
    for (key, value) in [
        ("seed_query", json!(" ")),
        ("seed_mode", json!("semantic")),
        ("seed_limit", json!(11)),
        ("max_hops", json!(0)),
        ("max_hops", json!(5)),
        ("via", json!(["relative"])),
        ("via", json!(vec!["urn:p"; 17])),
        ("scope", json!("decay")),
        ("direction", json!("back")),
        ("unknown", json!(true)),
    ] {
        let mut i = input();
        i["neighborhood"][key] = value;
        assert!(parse(&i).is_err(), "{key}");
    }
    for (key, value) in [
        ("names", json!([])),
        ("names", json!(vec!["a"; 9])),
        ("types", json!(vec!["urn:t"; 17])),
        ("include_subclasses", json!("yes")),
        ("unknown", json!(false)),
    ] {
        let mut i = input();
        i["ontology"][key] = value;
        assert!(parse(&i).is_err(), "{key}");
    }
}

#[test]
fn disabled_and_legacy_parity() {
    let mut store = Store::open_in_memory().unwrap();
    assert!(!store.search_config().neighborhood);
    store.initialize_lexical_index().unwrap();
    store.backfill_lexical_batch(10).unwrap();
    let legacy = json!({"query":"engine","mode":"keyword"});
    let before = crate::tool_search(&store, &legacy).unwrap();
    assert!(crate::tool_search(&store, &input()).is_err());
    let config: SearchConfig = toml::from_str("neighborhood=true\nanchored=true").unwrap();
    assert!(config.neighborhood);
    *store.search_config_mut() = config;
    assert_eq!(before, crate::tool_search(&store, &legacy).unwrap());
    #[cfg(not(feature = "owl"))]
    assert!(
        crate::tool_search(&store, &input())
            .unwrap_err()
            .to_string()
            .contains("owl")
    );
}

#[cfg(feature = "owl")]
#[test]
fn snapshot_and_no_activation() {
    use crate::vector::KnowledgeVectorStore as _;
    let mut store = Store::open_in_memory().unwrap();
    store.search_config_mut().neighborhood = true;
    store.search_config_mut().anchored = true;
    let mut i = input();
    i["valid_at"] = json!("2026-01-02T01:00:00+01:00");
    assert!(store.lexical_progress().unwrap().is_none());
    assert!(
        crate::tool_search(&store, &i)
            .unwrap_err()
            .to_string()
            .contains("keyword index")
    );
    assert!(store.lexical_progress().unwrap().is_none());
    store.initialize_lexical_index().unwrap();
    store.backfill_lexical_batch(10).unwrap();
    assert!(
        crate::tool_search(&store, &i)
            .unwrap_err()
            .to_string()
            .contains("compatible embedding")
    );
    let at = "2026-01-01T00:00:00Z";
    let id = store.intern("urn:a").unwrap();
    store.embed_entity(id, "engine", &[1., 0.], at).unwrap();
    store
        .load_ontology("architecture", "<urn:a> <urn:p> <urn:b> .", at)
        .unwrap();
    let plan = prepare(store.search_config(), &i, None).unwrap();
    plan.with_snapshot(&store, |reader, snapshot| {
        assert!(!reader.conn.is_autocommit());
        assert_eq!(snapshot.snapshot_tx, reader.latest_tx_id()?);
        assert_eq!(snapshot.valid_at, Some("2026-01-02T00:00:00Z"));
        assert_eq!(snapshot.versions.len(), 1);
        assert_eq!(snapshot.plan.vector, [1., 0.]);
        Ok(())
    })
    .unwrap();
    assert!(store.conn.is_autocommit());
    assert_eq!(
        plan.execute(&store).unwrap()["neighborhood"]["status"],
        "no_seeds"
    );
    assert!(store.conn.is_autocommit());
}

#[test]
fn search_route_remains_owner_only() {
    use crate::read_authorization::routes::{RouteClass, classify};
    assert_eq!(classify("/search", "POST"), RouteClass::OwnerOnly);
}

#[cfg(feature = "owl")]
#[test]
fn guards_run_before_embedding() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Counter(AtomicUsize);
    impl EmbeddingProvider for Counter {
        fn dimension(&self) -> usize {
            2
        }
        fn embed_text(&self, text: &str) -> Result<Vec<f32>> {
            assert_eq!(text, "costs");
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(vec![1., 0.])
        }
    }
    let provider = Counter(AtomicUsize::new(0));
    let mut cfg: SearchConfig = toml::from_str("anchored=true\nneighborhood=true").unwrap();
    let mut i = input();
    i.as_object_mut().unwrap().remove("embedding");
    cfg.exclude_graphs
        .push(crate::schema::ROOT_GRAPH_IRI.into());
    assert!(prepare(&cfg, &i, Some(&provider)).is_err());
    cfg.exclude_graphs.clear();
    for prefix in ["", "urn:quipu:graph:"] {
        cfg.exclude_graph_prefixes = vec![prefix.into()];
        assert!(prepare(&cfg, &i, Some(&provider)).is_err());
    }
    cfg.exclude_graph_prefixes = vec!["urn:example:staging:".into()];
    cfg.max_limit = 9;
    assert!(prepare(&cfg, &i, Some(&provider)).is_err());
    cfg.max_limit = 1000;
    cfg.hybrid = false;
    assert!(prepare(&cfg, &i, Some(&provider)).is_err());
    cfg.hybrid = true;
    assert!(prepare(&cfg, &input(), Some(&provider)).is_ok());
    assert_eq!(provider.0.load(Ordering::SeqCst), 0);
    assert!(prepare(&cfg, &i, Some(&provider)).is_ok());
    assert_eq!(provider.0.load(Ordering::SeqCst), 1);
}

#[cfg(feature = "owl")]
#[test]
fn concurrent_commit_cannot_shift_the_read_snapshot() {
    use crate::vector::KnowledgeVectorStore as _;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("snapshot.db");
    let path = file.to_str().unwrap();
    let mut writer = Store::open(path).unwrap();
    writer.initialize_lexical_index().unwrap();
    writer.backfill_lexical_batch(10).unwrap();
    let at = "2026-01-01T00:00:00Z";
    let id = writer.intern("urn:a").unwrap();
    writer.embed_entity(id, "engine", &[1., 0.], at).unwrap();
    writer
        .load_ontology("architecture", "<urn:a> <urn:p> <urn:b> .", at)
        .unwrap();
    let mut reader = Store::open_read_only(path).unwrap();
    reader.search_config_mut().anchored = true;
    reader.search_config_mut().neighborhood = true;
    let plan = prepare(reader.search_config(), &input(), None).unwrap();
    let before = reader.latest_tx_id().unwrap();
    plan.with_snapshot(&reader, |store, snapshot| {
        writer.load_ontology(
            "architecture",
            "<urn:new> <http://www.w3.org/2000/01/rdf-schema#subPropertyOf> <urn:affects> .",
            "2026-01-02T00:00:00Z",
        )?;
        assert_eq!(snapshot.versions[0].source().version, at);
        assert_eq!(plan.request.versions(store)?[0].source().version, at);
        crate::ingest_rdf(
            &mut writer,
            br#"<urn:x> <urn:new> <urn:y> ;
                <http://www.w3.org/2000/01/rdf-schema#label> "engine" ."#
                .as_slice(),
            oxrdfio::RdfFormat::Turtle,
            None,
            at,
            None,
            None,
        )?;
        assert!(writer.latest_tx_id()? > before);
        assert_eq!(snapshot.snapshot_tx, before);
        assert_eq!(store.latest_tx_id()?, before);
        assert!(store.lookup("urn:x")?.is_none());
        assert_eq!(
            walk::diagnostics(store, snapshot)?["neighborhood"]["status"],
            "no_seeds"
        );
        Ok(())
    })
    .unwrap();
    assert!(reader.latest_tx_id().unwrap() > before);
    plan.with_snapshot(&reader, |store, snapshot| {
        assert_eq!(
            walk::diagnostics(store, snapshot)?["neighborhood"]["eligible"],
            1
        );
        use crate::owl::schema_closure::{Direction::Out, State::Predicate};
        let (_, proof) = snapshot.closure.proof(Predicate("urn:new", Out)).unwrap();
        assert_eq!(proof[0].source.version, "2026-01-02T00:00:00Z");
        Ok(())
    })
    .unwrap();
}

#[cfg(feature = "owl")]
mod registry {
    use super::*;
    use crate::owl::schema_closure::{Direction::*, State::*};
    use crate::vector::KnowledgeVectorStore as _;
    use sha2::{Digest, Sha256};

    const START: &str = "2026-01-01T00:00:00Z";
    const CHANGE: &str = "2026-01-03T00:00:00Z";
    const OLD: &str = r#"@prefix r: <http://www.w3.org/2000/01/rdf-schema#> .
        <urn:child> r:subClassOf <urn:parent> .
        <urn:part> r:subPropertyOf <urn:affects> .
        <urn:affects> r:subPropertyOf <urn:part> ."#;
    const OTHER: &str = "<urn:part> <http://www.w3.org/2002/07/owl#inverseOf> <urn:reverse> .";

    mod walk_tests;

    fn ready() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.search_config_mut().neighborhood = true;
        store.search_config_mut().anchored = true;
        store.initialize_lexical_index().unwrap();
        store.backfill_lexical_batch(10).unwrap();
        let id = store.intern("urn:a").unwrap();
        store.embed_entity(id, "engine", &[1., 0.], START).unwrap();
        store.load_ontology("architecture", OLD, START).unwrap();
        store.load_ontology("other", OTHER, START).unwrap();
        store
    }

    #[test]
    fn historical_proofs_replay_only_selected_assertions() {
        let mut store = ready();
        store
            .load_ontology("architecture", "<urn:a> <urn:p> <urn:b> .", CHANGE)
            .unwrap();
        let mut i = input();
        i["valid_at"] = json!("2026-01-02T23:59:59Z");
        i["neighborhood"]["direction"] = json!("out");
        i["ontology"] = json!({"names":["other","architecture"],"types":["urn:parent"],
            "include_inverse_properties":true});
        prepare(store.search_config(), &i, None)
            .unwrap()
            .with_snapshot(&store, |_, s| {
                let (root, path) = s.closure.proof(Predicate("urn:reverse", In)).unwrap();
                assert_eq!(root, Predicate("urn:affects", Out));
                assert_eq!(path.len(), 2);
                for (step, (name, raw)) in
                    path.iter().zip([("architecture", OLD), ("other", OTHER)])
                {
                    assert_eq!(step.source.name, name);
                    assert_eq!(step.source.version, START);
                    assert_eq!(
                        step.source.turtle_digest,
                        format!("{:x}", Sha256::digest(raw))
                    );
                }
                assert_eq!(
                    (path[1].subject, path[1].object),
                    ("urn:part", "urn:reverse")
                );
                assert!(s.closure.proof(Predicate("urn:reverse", Out)).is_none());
                assert_eq!(
                    s.closure.proof(Class("urn:child")).unwrap().0,
                    Class("urn:parent")
                );
                Ok(())
            })
            .unwrap();
        i["valid_at"] = json!(CHANGE);
        prepare(store.search_config(), &i, None)
            .unwrap()
            .with_snapshot(&store, |_, s| {
                assert_eq!(s.versions[0].source().version, CHANGE);
                assert!(s.closure.proof(Class("urn:child")).is_none());
                assert!(s.closure.proof(Predicate("urn:reverse", In)).is_none());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn selected_sources_parse_independently_even_with_rules_disabled() {
        let store = ready();
        // Simulate a corrupt row whose prefix would resolve in a concatenated document.
        store.conn.execute("UPDATE ontologies SET turtle='<urn:x> r:subPropertyOf <urn:affects> .' WHERE name='other'", []).unwrap();
        let mut i = input();
        i["ontology"] = json!({"names":["architecture"],"types":["urn:parent"],
            "include_subclasses":false,"include_subproperties":false});
        prepare(store.search_config(), &i, None)
            .unwrap()
            .with_snapshot(&store, |_, s| {
                assert!(s.closure.proof(Class("urn:child")).is_none());
                assert!(s.closure.proof(Class("urn:parent")).unwrap().1.is_empty());
                for d in [In, Out] {
                    assert!(s.closure.proof(Predicate("urn:affects", d)).is_some());
                    assert!(s.closure.proof(Predicate("urn:part", d)).is_none());
                }
                Ok(())
            })
            .unwrap();
        for (name, reason) in [
            ("missing", "version unavailable"),
            ("other", "invalid ontology Turtle"),
        ] {
            i["ontology"]["names"] = json!(["architecture", name]);
            let err = prepare(store.search_config(), &i, None)
                .unwrap()
                .execute(&store)
                .unwrap_err();
            assert!(err.to_string().contains(reason), "{err}");
            assert!(store.conn.is_autocommit());
        }
    }

    #[test]
    fn both_directions_share_the_class_budget() {
        use std::fmt::Write;
        let store = ready();
        let mut turtle = String::from("@prefix r: <http://www.w3.org/2000/01/rdf-schema#> .\n");
        for n in 0..2047 {
            writeln!(turtle, "<urn:p{n}> r:subPropertyOf <urn:affects> .").unwrap();
        }
        store
            .conn
            .execute(
                "UPDATE ontologies SET turtle=? WHERE name='architecture'",
                [&turtle],
            )
            .unwrap();
        let mut i = input();
        assert_eq!(
            prepare(store.search_config(), &i, None)
                .unwrap()
                .execute(&store)
                .unwrap()["neighborhood"]["status"],
            "no_seeds"
        );
        i["ontology"]["types"] = json!(["urn:type"]);
        let err = prepare(store.search_config(), &i, None)
            .unwrap()
            .execute(&store)
            .unwrap_err();
        assert!(err.to_string().contains("schema state limit"), "{err}");
    }
}
