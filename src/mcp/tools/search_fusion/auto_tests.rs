use super::*;
use crate::{EmbeddingProvider, vector::KnowledgeVectorStore};
use std::sync::Arc;

struct FixedEmbed;

impl EmbeddingProvider for FixedEmbed {
    fn embed_text(&self, _: &str) -> Result<Vec<f32>> {
        Ok(vec![1., 0.])
    }

    fn dimension(&self) -> usize {
        2
    }
}

fn corpus() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store.initialize_lexical_index().unwrap();
    crate::rdf::ingest_rdf(
        &mut store,
        br#"<https://example.org/lexical> <http://www.w3.org/2000/01/rdf-schema#label> "Clockwork orchid" .
            <https://example.org/vector> <http://www.w3.org/2000/01/rdf-schema#label> "Distant topic" ."#.as_slice(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
    ).unwrap();
    let entity = store.lookup("https://example.org/vector").unwrap().unwrap();
    store
        .embed_entity(entity, "Distant topic", &[1., 0.], "2026-01-01T00:00:00Z")
        .unwrap();
    store.set_embedding_provider(Arc::new(FixedEmbed));
    store
}

#[test]
fn auto_search_admits_lexical_only_match_without_ranking_override() {
    let store = corpus();
    for extra in [json!({}), json!({"embedding":[1.,0.]})] {
        let mut input = json!({"query":"Clockwork orchid","verbose":true});
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let mut explicit = input.clone();
        explicit["mode"] = json!("semantic");
        let semantic = crate::tool_search(&store, &explicit).unwrap();
        assert_eq!(semantic["ranking"], "semantic");
        assert_eq!(semantic["count"], 1);
        assert_eq!(
            semantic["results"][0]["entity"],
            "https://example.org/vector"
        );

        let automatic = crate::tool_search(&store, &input).unwrap();
        assert_eq!(automatic["ranking"], "hybrid");
        assert_eq!(automatic["context"]["outcome"], "CONTEXT");
        assert!(
            automatic["context_results"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["entity"] == "https://example.org/lexical"
                    && row["similarity"].is_null())
        );
        explicit["mode"] = json!("hybrid");
        assert_eq!(automatic, crate::tool_search(&store, &explicit).unwrap());
    }
}

#[test]
fn auto_search_preserves_semantic_when_lexical_input_or_backend_is_unavailable() {
    let mut store = corpus();
    let vector_only = json!({"embedding":[1.,0.],"verbose":true});
    let mut explicit = vector_only.clone();
    explicit["mode"] = json!("semantic");
    assert_eq!(
        dispatch_search_fusion(&store, &vector_only).unwrap(),
        dispatch_search_fusion(&store, &explicit).unwrap()
    );
    for disabled in ["hybrid", "keyword"] {
        store.search_config_mut().hybrid = disabled != "hybrid";
        store.search_config_mut().keyword = disabled != "keyword";
        let input = json!({"query":"Clockwork orchid"});
        let mut explicit = input.clone();
        explicit["mode"] = json!("semantic");
        assert_eq!(
            dispatch_search_fusion(&store, &input).unwrap(),
            dispatch_search_fusion(&store, &explicit).unwrap()
        );
    }
    let store = Store::open_in_memory().unwrap();
    assert!(store.lexical_progress().unwrap().is_none());
    let input = json!({"query":"Clockwork orchid","embedding":[1.,0.]});
    let mut explicit = input.clone();
    explicit["mode"] = json!("semantic");
    assert_eq!(
        dispatch_search_fusion(&store, &input).unwrap(),
        dispatch_search_fusion(&store, &explicit).unwrap()
    );
}
