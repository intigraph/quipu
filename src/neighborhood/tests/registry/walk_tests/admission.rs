use super::*;

fn fixture() -> (Store, Value) {
    let mut store = ready();
    write(
        &mut store,
        &[
            ("urn:seed", RDFS_LABEL, "engine"),
            ("urn:decision", "urn:part", "urn:seed"),
            ("urn:decision", RDF_TYPE, "urn:child"),
            ("urn:decision", RDFS_LABEL, "local costs"),
            ("urn:rejected", "urn:part", "urn:seed"),
            ("urn:rejected", RDF_TYPE, "urn:child"),
            ("urn:rejected", RDFS_LABEL, "unrelated diagnostic"),
        ],
    );
    for (name, vector) in [("urn:decision", [1., 0.]), ("urn:rejected", [0., 1.])] {
        let id = store.intern(name).unwrap();
        let text = crate::embedding::root_text_at(&store, id, None).unwrap();
        store.embed_entity(id, &text, &vector, START).unwrap();
    }
    let mut i = input();
    i["ontology"]["types"] = json!(["urn:parent"]);
    i["explain"] = json!(true);
    (store, i)
}

#[test]
fn neighborhood_proof_replays_after_retraction() {
    let (mut store, mut i) = fixture();
    let before = crate::tool_search(&store, &i).unwrap();
    assert_eq!(before["count"], 2);
    assert_eq!(before["context"]["admitted_count"], 1, "{before}");
    let admitted = &before["context_results"][0];
    let ex = &admitted["explain"];
    assert_eq!(ex["seed_rank"], 1);
    assert_eq!(ex["path"][0]["direction"], "in");
    assert_ne!(ex["semantic_source"]["text"], ex["keyword_source"]["text"]);
    assert_eq!(
        ex["semantic_source"]["support"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        ex["semantic_contribution"].as_f64().unwrap()
            + ex["keyword_contribution"].as_f64().unwrap(),
        admitted["score"]
    );
    let key = ex["path"][0]["fact"].as_str().unwrap();
    let edge = &before["evidence"][key];
    assert_eq!(edge["subject"], "urn:decision");
    assert_eq!(edge["object"]["value"], "urn:seed");
    for step in [&ex["path"][0], &ex["type_proof"]] {
        let a = &before["evidence"][step["axioms"][0].as_str().unwrap()];
        assert_eq!(a["ontology"], "architecture");
        assert_eq!(a["version"], START);
        assert_eq!(a["turtle_digest"], format!("{:x}", Sha256::digest(OLD)));
    }
    assert_eq!(
        before["replay"]["query_vector_sha256"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    assert!(before["replay"]["request"].get("embedding").is_none());
    let mut retract = fact(&store, "urn:decision", "urn:part", "urn:seed");
    retract.op = Op::Retract;
    store.transact(&[retract], CHANGE, None, None).unwrap();
    assert_eq!(
        crate::tool_search(&store, &i).unwrap()["context_results"],
        json!([])
    );
    i["valid_at"] = json!(START);
    let replay = crate::tool_search(&store, &i).unwrap();
    assert_eq!(replay["evidence"][key]["tx"], edge["tx"]);
    assert_eq!(replay["evidence"][key]["valid_to"], CHANGE);
    assert_eq!(replay["context_results"][0]["support"], admitted["support"]);
    i["explain"] = json!(false);
    let compact = crate::tool_search(&store, &i).unwrap();
    assert_eq!(
        compact["context_results"][0]["support"],
        admitted["support"]
    );
    assert!(compact.get("evidence").is_none() && compact["results"][0].get("explain").is_none());
}

#[test]
fn neighborhood_partial_timeout_and_no_hits_differ() {
    let (mut store, mut i) = fixture();
    i["query"] = json!("engine-42 costs");
    let out = crate::tool_search(&store, &i).unwrap();
    assert_eq!(out["context"]["reason"], "identifier_not_covered");
    i["query"] = json!("costs");
    fanout(&mut store, "urn:decision", "urn:other", 151);
    let partial = crate::tool_search(&store, &i).unwrap();
    assert_eq!(partial["context"]["reason"], "partial");
    assert_eq!(partial["count"], 2);
    assert_eq!(partial["context_results"], json!([]));
    i["neighborhood"]["seed_query"] = json!("absent");
    assert_eq!(
        crate::tool_search(&store, &i).unwrap()["context"]["reason"],
        "no_seeds"
    );
    let _deadline = crate::time::set_request_deadline(Some(crate::time::Deadline::after_millis(0)));
    assert!(matches!(
        crate::tool_search(&store, &i),
        Err(crate::Error::RequestTimeout { .. })
    ));
}

#[cfg(feature = "mcp")]
#[test]
fn neighborhood_mcp_closes_over_admitted_proofs_only() {
    use crate::mcp_transport::search_context::render_for;
    let (store, mut i) = fixture();
    let mut out = crate::tool_search(&store, &i).unwrap();
    assert!(out.to_string().contains("urn:rejected"));
    let projected = render_for(&out.to_string(), true).unwrap();
    assert!(!projected.contains("urn:rejected") && !projected.contains("unrelated diagnostic"));
    let view: Value = serde_json::from_str(&projected).unwrap();
    assert_eq!(view["count"], 1);
    assert_eq!(view["results"], view["context_results"]);
    let key = view["results"][0]["explain"]["seed_fact"].as_str().unwrap();
    assert_eq!(view["evidence"][key]["subject"], "urn:seed");
    out["evidence"].as_object_mut().unwrap().remove(key);
    assert!(render_for(&out.to_string(), true).is_err());
    i["explain"] = json!(false);
    let mut compact = crate::tool_search(&store, &i).unwrap();
    assert!(
        !render_for(&compact.to_string(), true)
            .unwrap()
            .contains("evidence\"")
    );
    compact["context"]["contract"] = Value::Null;
    assert!(render_for(&compact.to_string(), true).is_err());
}

#[test]
fn neighborhood_missing_transaction_withholds_deciding_row() {
    let (store, i) = fixture();
    let before = crate::tool_search(&store, &i).unwrap();
    let tx = before["results"][0]["explain"]["keyword_source"]["tx"]
        .as_i64()
        .unwrap();
    // Simulate an incomplete restore with an unreadable provenance record.
    store
        .conn
        .pragma_update(None, "foreign_keys", false)
        .unwrap();
    store
        .conn
        .execute("DELETE FROM transactions WHERE id=?1", [tx])
        .unwrap();
    let out = crate::tool_search(&store, &i).unwrap();
    assert_eq!(out["count"], 2);
    assert_eq!(out["context"]["reason"], "lineage_unavailable");
    assert_eq!(out["context_results"], json!([]));
    assert_eq!(out["insufficient_context"], true);
}
