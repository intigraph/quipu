use super::*;

#[test]
fn keyword_identity_survives_reopen_and_exclusions_in_serial_and_parallel() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("identity.db");
    let graphs = [ROOT, "urn:graph:alpha", "urn:graph:beta"];
    {
        let mut store = Store::open(path.to_str().unwrap()).unwrap();
        store.initialize_lexical_index().unwrap();
        for (index, graph) in graphs.iter().enumerate() {
            add(
                &mut store,
                (*graph != ROOT).then_some(*graph),
                "urn:shared:identity",
                &format!("tortoise policy graph{index}"),
            );
        }
        while !store.backfill_lexical_batch(100).unwrap().complete {}
    }
    let mut store = Store::open(path.to_str().unwrap()).unwrap();
    let query = json!({"query":"tortoise policy","mode":"keyword","verbose":true});
    store.search_config_mut().max_search_shards = 1;
    for parallel in [false, true] {
        store.search_config_mut().parallel = parallel;
        store.search_config_mut().exclude_graphs.clear();
        let out = crate::tool_search(&store, &query).unwrap();
        assert_eq!(out["count"], 3, "{out}");
        for (index, graph) in graphs.iter().enumerate() {
            let rows: Vec<_> = out["results"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["graph"] == *graph)
                .collect();
            assert_eq!(rows.len(), 1, "{out}");
            let row = rows[0];
            assert_eq!(row["entity"], "urn:shared:identity");
            assert_eq!(row["graphs"], json!([graph]));
            let text = row["text"].as_str().unwrap();
            assert!(text.contains(&format!("graph{index}")), "{row}");
            for other in 0..graphs.len() {
                if other != index {
                    assert!(!text.contains(&format!("graph{other}")), "{row}");
                }
            }
        }
        store.search_config_mut().exclude_graphs = vec![graphs[2].into()];
        let out = crate::tool_search(&store, &query).unwrap();
        assert_eq!(out["count"], 2, "{out}");
        assert!(out["results"].as_array().unwrap().iter().all(|r| {
            r["graph"] != graphs[2] && !r["text"].as_str().unwrap().contains("graph2")
        }));
        let mut excluded = query.clone();
        excluded["graph"] = json!(graphs[2]);
        assert!(crate::tool_search(&store, &excluded).is_err());
        let mut root = query.clone();
        root["graph"] = json!(ROOT);
        let out = crate::tool_search(&store, &root).unwrap();
        assert_eq!(out["count"], 1);
        assert_eq!(out["results"][0]["graph"], ROOT);
    }
}
