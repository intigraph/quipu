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
