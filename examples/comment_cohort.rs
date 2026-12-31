//! In-memory comment-cohort search, with a retained measured base response.
use quipu::{Store, embedding::EmbeddingProvider, tool_search};
use serde_json::{Value, json};
use std::sync::Arc;

/// Same meaning as the fixture's comments, with no word in common.
const PARAPHRASE: &str = "orchestrating workloads automatically";

/// Fixed unit vectors, so cosine against the fixture entity is the first number.
/// Only the fixture text and its paraphrase are aligned; any other input is far.
struct Fixture;
impl EmbeddingProvider for Fixture {
    fn embed_text(&self, text: &str) -> quipu::Result<Vec<f32>> {
        Ok(match text {
            PARAPHRASE => vec![0.8, 0.6],
            _ if text.starts_with("frobnix") => vec![1.0, 0.0],
            _ => vec![0.28, 0.96],
        })
    }
    fn dimension(&self) -> usize {
        2
    }
}
fn show(case: &str, result: &Value) {
    println!(
        "{}",
        json!({"case":case,"outcome":result["context"]["outcome"],
        "reason":result["context"]["reason"],
        "coverage":result["context"]["top_term_coverage"],
        "similarity":result["results"][0]["similarity"],
        "text":result["results"][0]["text"]})
    );
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let baseline: Value = serde_json::from_str(include_str!(
        "../docs/demos/comment-cohort/base-result.json"
    ))?;
    show("retained base21547f5a response (not rerun)", &baseline);
    let mut store = Store::open_in_memory()?;
    store.set_embedding_provider(Arc::new(Fixture));
    store.embedding_config_mut().auto_embed = true;
    let ttl = b"@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
        <https://example.invalid/subject/one> rdfs:label \"frobnix\" ;
        rdfs:comment \"automation service\", \"container management\", \"inventory fixture\" .";
    quipu::rdf::ingest_rdf(
        &mut store,
        &ttl[..],
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
    )?;
    let query = "frobnix automation service container management inventory fixture";
    let result = tool_search(&store, &json!({"query":query,"verbose":true}))?;
    show("candidate same input", &result);
    assert_eq!(result["context"]["top_term_coverage"], 1.0);
    assert_eq!(result["insufficient_context"], false);
    let paraphrase = tool_search(&store, &json!({"query":PARAPHRASE,"verbose":true}))?;
    show("paraphrase, no shared words", &paraphrase);
    assert_eq!(paraphrase["context"]["top_term_coverage"], 0.0);
    assert_eq!(paraphrase["insufficient_context"], false);
    assert_eq!(
        paraphrase["context_results"][0]["entity"],
        "https://example.invalid/subject/one"
    );
    let unrelated = tool_search(
        &store,
        &json!({"query":"unrelated subject service","verbose":true}),
    )?;
    show("unrelated subject control", &unrelated);
    // The entity is still ranked, and shares words, but is too far to admit.
    assert_eq!(unrelated["count"], 1);
    assert_eq!(unrelated["insufficient_context"], true);
    assert_eq!(unrelated["context"]["reason"], "no_result_above_floor");
    Ok(())
}
