//! Private corpus replay accepts an external snapshot; no corpus is published.
use crate::{Store, shacl::Validator};

#[test]
#[ignore = "requires QUIPU_SHAPE_CORPUS pointing to a JSON object of registry entries"]
fn feature_matrix_external_corpus_preserves_exact_bytes() {
    let path = std::env::var("QUIPU_SHAPE_CORPUS").expect("explicit corpus required");
    let entries: serde_json::Map<String, serde_json::Value> =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert!(!entries.is_empty());
    let mut store = Store::open_in_memory().unwrap();
    for (name, entry) in &entries {
        let turtle = entry["turtle"].as_str().unwrap();
        crate::shacl_unsupported::refuse_unsupported_shapes(turtle).unwrap();
        Validator::from_turtle(turtle).unwrap();
        store
            .load_shapes(name, turtle, "2026-12-01T00:00:00Z")
            .unwrap();
    }
    let loaded = store.list_shapes().unwrap();
    assert_eq!(loaded.len(), entries.len());
    for (name, turtle, _) in loaded {
        assert_eq!(
            turtle.as_bytes(),
            entries[&name]["turtle"].as_str().unwrap().as_bytes()
        );
    }
    println!("{} sets loaded with exact original bytes", entries.len());
}
