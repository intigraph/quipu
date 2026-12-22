use super::*;

#[test]
fn adr42_below_global_pool_ranks_first_locally() {
    let mut store = ready();
    write(
        &mut store,
        &[
            ("urn:seed", RDFS_LABEL, "engine"),
            ("urn:seed", "urn:affects", "urn:ADR42"),
            ("urn:ADR42", RDFS_LABEL, "local inference costs"),
        ],
    );
    let id = store.lookup("urn:ADR42").unwrap().unwrap();
    store
        .embed_entity(id, "local inference costs", &[0.6, 0.8], START)
        .unwrap();
    for n in 0..12 {
        let iri = format!("urn:outside{n}");
        write(&mut store, &[(&iri, RDFS_LABEL, "costs")]);
        store
            .embed_entity(store.intern(&iri).unwrap(), "costs", &[1., 0.], START)
            .unwrap();
    }
    assert!(
        store
            .vector_search(&[1., 0.], 4, None)
            .unwrap()
            .iter()
            .all(|m| m.entity_id != id)
    );
    assert!(
        store
            .keyword_search("costs", 4, None, None)
            .unwrap()
            .iter()
            .all(|m| m.entity_id != id)
    );
    let mut i = input();
    i["limit"] = json!(1);
    i["explain"] = json!(true);
    let out = crate::tool_search(&store, &i).unwrap();
    assert_eq!(out["count"], 1, "{out}");
    let row = &out["results"][0];
    assert_eq!(row["entity"], "urn:ADR42");
    assert_eq!(row["explain"]["semantic_rank"], 1);
    assert_eq!(row["explain"]["keyword_rank"], 1);
    assert!((row["score"].as_f64().unwrap() - 1. / 61.).abs() < 1e-12);
}
fn search(store: &Store, at: Option<&str>, fusion: &str) -> Value {
    let mut i = input();
    if let Some(at) = at {
        i["valid_at"] = json!(at);
    }
    i["explain"] = json!(true);
    i["fusion"] = json!(fusion);
    i["limit"] = json!(2);
    crate::tool_search(store, &i).unwrap()
}

#[test]
fn repeated_versions_cannot_consume_cutoff_or_double_vote() {
    let mut store = ready();
    store.search_config_mut().max_limit = 2;
    write(&mut store, &[("urn:seed", RDFS_LABEL, "engine")]);
    for name in ["urn:z", "urn:b", "urn:a1"] {
        write(
            &mut store,
            &[
                ("urn:seed", "urn:affects", name),
                (name, RDFS_LABEL, "costs"),
            ],
        );
        let id = store.intern(name).unwrap();
        store.embed_entity(id, "costs", &[1., 0.], CHANGE).unwrap();
        store.embed_entity(id, "costs", &[1., 0.], START).unwrap();
        store
            .embed_entity(id, "costs", &[0., 1.], "2026-01-02T00:00:00Z")
            .unwrap();
    }
    for fusion in ["weighted", "rrf"] {
        let out = search(&store, None, fusion);
        assert_eq!(out["count"], 2, "{out}");
        for (index, name) in ["urn:a1", "urn:b"].iter().enumerate() {
            let row = &out["results"][index];
            assert_eq!(row["entity"], *name, "{out}");
            let ex = &row["explain"];
            assert_eq!(ex["semantic_source"]["valid_from"], START);
            assert_eq!(ex["keyword_source"]["predicate"], RDFS_LABEL);
            assert_eq!(ex["keyword_source"]["object"]["value"], "costs");
            assert!(ex["keyword_source"]["tx"].is_number());
            assert_eq!(ex["keyword_rank"], index + 1);
            assert_eq!(ex["semantic_rank"], index + 1);
            let expected = if fusion == "weighted" {
                1.
            } else {
                1. / (61. + index as f64)
            };
            assert!((row["score"].as_f64().unwrap() - expected).abs() < 1e-12);
        }
    }
}

#[test]
fn named_and_unverified_vectors_do_not_supply_root_scores() {
    let mut store = ready();
    write(
        &mut store,
        &[
            ("urn:s", RDFS_LABEL, "engine"),
            ("urn:s", "urn:affects", "urn:mixed"),
            ("urn:s", "urn:affects", "urn:unknown"),
            ("urn:mixed", RDFS_LABEL, "costs"),
            ("urn:unknown", RDFS_LABEL, "ordinary"),
        ],
    );
    let graph = store.graph_create("urn:private").unwrap();
    let named = fact(&store, "urn:mixed", RDFS_LABEL, "private costs");
    store
        .transact_to_graph(&[named], START, None, None, graph)
        .unwrap();
    for name in ["urn:mixed", "urn:unknown"] {
        store
            .embed_entity(
                store.intern(name).unwrap(),
                "private costs",
                &[1., 0.],
                START,
            )
            .unwrap();
    }
    let out = search(&store, None, "rrf");
    assert_eq!(out["count"], 1, "{out}");
    assert_eq!(out["results"][0]["text"], "costs");
    assert!(out["results"][0]["explain"]["semantic_rank"].is_null());
    assert!(!out.to_string().contains("private"));
    let mut i = input();
    i["neighborhood"]["seed_query"] = json!("absent");
    assert_eq!(
        crate::tool_search(&store, &i).unwrap()["results"],
        json!([])
    );
}

#[test]
fn historical_versions_keep_both_sources_and_refuse_missing_history() {
    let mut store = ready();
    write(
        &mut store,
        &[
            ("urn:s", RDFS_LABEL, "engine"),
            ("urn:s", "urn:affects", "urn:target"),
        ],
    );
    let mut past = fact(&store, "urn:target", RDFS_LABEL, "old costs");
    past.valid_to = Some(CHANGE.into());
    let id = past.entity;
    store.transact(&[past], START, None, None).unwrap();
    let mut new = fact(&store, "urn:target", RDFS_LABEL, "new costs");
    new.valid_from = CHANGE.into();
    store.transact(&[new], CHANGE, None, None).unwrap();
    store
        .embed_entity(id, "old costs", &[1., 0.], START)
        .unwrap();
    store.close_embedding(id, CHANGE).unwrap();
    store
        .embed_entity(id, "new costs", &[0., 1.], CHANGE)
        .unwrap();
    for (at, text, cos) in [
        (Some(START), "old costs", 1.),
        (Some(CHANGE), "new costs", 0.),
        (None, "new costs", 0.),
    ] {
        let out = search(&store, at, "rrf");
        let ex = &out["results"][0]["explain"];
        assert_eq!(ex["keyword_source"]["text"], text, "{out}");
        assert_eq!(ex["semantic_source"]["text"], text);
        assert_eq!(ex["cosine"], cos);
        let refs = out["context_results"][0]["support"].as_array().unwrap();
        assert_eq!(refs.len(), 1);
        let fact = &out["evidence"][refs[0].as_str().unwrap()];
        assert_eq!(fact["object"]["value"], text);
        assert_eq!(fact["tx"], ex["keyword_source"]["tx"]);
    }
    store
        .conn
        .execute(
            "INSERT INTO vector_retention_state VALUES (1,julianday(?1))",
            [CHANGE],
        )
        .unwrap();
    let mut i = input();
    i["valid_at"] = json!(START);
    assert!(
        crate::tool_search(&store, &i)
            .unwrap_err()
            .to_string()
            .contains("embedding history UNKNOWN")
    );
}
