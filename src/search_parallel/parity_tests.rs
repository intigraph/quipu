use super::*;

fn parity_fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("parity.db").to_str().unwrap()).unwrap();
    store.initialize_lexical_index().unwrap();
    store.search_config_mut().oversample_factor = 2;
    // At depth 20, the semantic winner ties the best keyword-only candidate.
    // At depth 40, twenty extra entities occur in BOTH legs and displace it.
    for index in 0..40 {
        let entity = if index == 0 {
            "https://example.org/0-winner".to_owned()
        } else {
            format!("https://example.org/root-{index:02}")
        };
        let text = if index < 20 {
            "reptile policy"
        } else {
            "dinosaur names"
        };
        add(&mut store, None, &entity, text);
        let id = store.lookup(&entity).unwrap().unwrap();
        store
            .vector_store()
            .embed_entity(id, text, &[1.0, index as f32 * 0.02], AT)
            .unwrap();
    }
    for index in 1..4 {
        add(
            &mut store,
            Some(&format!("https://example.org/graph/{index}")),
            &format!("https://example.org/other-{index}"),
            "other policy",
        );
    }
    while !store.backfill_lexical_batch(100).unwrap().complete {}
    (dir, store)
}

#[test]
fn four_graph_hybrid_preserves_single_graph_winner_and_candidate_depth() {
    struct Provider;
    impl crate::EmbeddingProvider for Provider {
        fn embed_text(&self, _: &str) -> Result<Vec<f32>> {
            Ok(vec![1.0, 0.0])
        }
        fn dimension(&self) -> usize {
            2
        }
    }
    let (_dir, mut store) = parity_fixture();
    store.set_embedding_provider(Arc::new(Provider));
    for fusion in ["rrf", "weighted"] {
        for mode in ["explicit", "automatic", "server-derived"] {
            // Word order matters: "dinosaur names" is the exact label of many
            // nodes here, and an exact name is not ranked by candidate depth.
            let mut input = json!({"query":"names dinosaur",
                "fusion":fusion, "limit":10, "verbose":true});
            if mode == "explicit" {
                input["mode"] = json!("hybrid");
                input["embedding"] = json!([1.0, 0.0]);
            } else if mode == "server-derived" {
                input["embedding"] = json!([1.0, 0.0]);
                input[crate::SERVER_DERIVED_EMBEDDING] = json!(true);
            }
            assert_parity(&store, &input);
        }
    }
}

fn assert_parity(store: &Store, input: &Value) {
    let mut single = input.clone();
    single["graph"] = json!(ROOT);
    let one = crate::tool_search(store, &single).unwrap();
    assert_eq!(
        one["results"][0]["entity"], "https://example.org/0-winner",
        "{one}"
    );
    let four = crate::tool_search(store, input).unwrap();
    assert_eq!(four["search_scope"]["partial"], false, "{four}");
    assert_eq!(four["search_scope"]["shards"].as_array().unwrap().len(), 4);
    let winner = four["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["entity"] == one["results"][0]["entity"])
        .expect("single-graph rank 1 must survive four-graph top 10");
    assert_eq!(winner["provenance"][0]["rank"], 1);
    assert_eq!(
        winner["provenance"][0]["score"],
        one["results"][0]["evidence_score"]
    );
    for row in four["results"].as_array().unwrap() {
        for provenance in row["provenance"].as_array().unwrap() {
            if provenance["graph"] == ROOT {
                let rank = provenance["rank"].as_u64().unwrap() as usize;
                let original = &one["results"][rank - 1];
                assert_eq!(row["entity"], original["entity"]);
                assert_eq!(provenance["score"], original["evidence_score"]);
            }
        }
    }
}

#[test]
fn pooled_search_keeps_the_five_strongest_matches_in_one_graph() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("pool.db").to_str().unwrap()).unwrap();
    store.initialize_lexical_index().unwrap();
    for i in 0..9 {
        let graph = (i >= 5).then(|| format!("urn:graph:{i}"));
        let entity = format!("urn:entity:{}", 9 - i);
        let text = format!("whale {}", "ocean ".repeat(i));
        add(&mut store, graph.as_deref(), &entity, &text);
        let id = store.lookup(&entity).unwrap().unwrap();
        store
            .vector_store()
            .embed_entity(id, &text, &[1.0, i as f32 * 0.2], AT)
            .unwrap();
    }
    while !store.backfill_lexical_batch(100).unwrap().complete {}
    for mode in ["semantic", "keyword", "hybrid"] {
        let mut input = json!({"mode":mode,"query":"whale","limit":5,"verbose":true});
        if mode != "keyword" {
            input["embedding"] = json!([1.0, 0.0]);
        }
        let out = crate::tool_search(&store, &input).unwrap();
        assert_eq!(out["search_scope"]["searched"], 5, "{out}");
        assert_eq!(out["count"], 5);
        for (i, row) in out["results"].as_array().unwrap().iter().enumerate() {
            assert_eq!(
                row["entity"],
                format!("urn:entity:{}", 9 - i),
                "{mode}: {out}"
            );
            assert_eq!(row["graph"], ROOT);
        }
    }
}
