use super::*;
use crate::embedding::{EmbeddingProvider, build_entity_text};
use crate::vector::KnowledgeVectorStore;
use std::sync::Arc;

const AT: &str = "2026-01-01T00:00:00Z";

#[test]
fn entity_matches_probe_representative_facts_instead_of_restarting_fts() {
    let (s, _) = fixture();
    let sql = super::search::ENTITY_MATCHES;
    let old = "SELECT m.entity_id,m.graph_id FROM lexical_fts JOIN entity_lexical_documents m ON lexical_fts.rowid=-m.fact_id WHERE lexical_fts MATCH ?1 AND m.graph_id IN (SELECT value FROM json_each(?3))";
    let read = |sql: &str| {
        let mut statement = s.conn.prepare(sql).unwrap();
        let mut rows = statement
            .query_map(params!["automation", None::<String>, "[0]"], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        rows.sort_unstable();
        (
            rows,
            statement.get_status(rusqlite::StatementStatus::FullscanStep),
        )
    };
    let (before, scans_before) = read(old);
    let (after, scans_after) = read(sql);
    assert!(
        before.len() >= 65,
        "positive control must cover many documents"
    );
    assert_eq!(before, after);
    assert!(scans_before >= 64, "control must scan the mapping");
    assert_eq!(scans_after, 0, "MATCH must drive indexed fact rowid probes");
}

// A deterministic position-sensitive encoder tests the text/search pipeline
// without downloading a model. This is not a model-quality benchmark.
struct PrefixEncoder;
impl EmbeddingProvider for PrefixEncoder {
    fn dimension(&self) -> usize {
        5
    }
    fn embed_text(&self, text: &str) -> Result<Vec<f32>> {
        let mut v = vec![0.; 5];
        for (position, word) in text
            .split(|c: char| !c.is_alphanumeric() && c != '-')
            .filter(|w| !w.is_empty())
            .enumerate()
        {
            let index = match word.to_lowercase().as_str() {
                "automation" => 0,
                "container" => 1,
                "host" => 2,
                "site-a" => 3,
                _ => 4,
            };
            v[index] += 1. / (position + 1) as f32;
        }
        Ok(v)
    }
}

fn fixture() -> (Store, i64) {
    fixture_with("container", "controls workflows")
}

fn fixture_with(kind: &str, description: &str) -> (Store, i64) {
    let mut s = Store::open_in_memory_test_ns().unwrap();
    s.set_base_ns("https://example.org/");
    s.search_config_mut().keyword = true;
    s.search_config_mut().hybrid = true;
    s.embedding_config_mut().auto_embed = false;
    s.initialize_lexical_index().unwrap();
    s.backfill_lexical_batch(1).unwrap();
    let mut ttl = format!(
        r#"@prefix ex: <https://example.org/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:entity a ex:Container, ex:Host ; rdfs:label "automation" ; ex:runs_on ex:site ;
    rdfs:comment "{description}" .
ex:Container rdfs:label "{kind}" . ex:Host rdfs:label "host" .
ex:site rdfs:label "site-a" .
"#,
    );
    for i in 0..64 {
        ttl.push_str(&format!(
            "ex:doc{i} rdfs:label \"reference document {i}\" ; rdfs:comment \"{}\" .\n",
            "site-a automation container documentation details ".repeat(200)
        ));
    }
    crate::rdf::ingest_rdf(
        &mut s,
        ttl.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        AT,
        None,
        None,
    )
    .unwrap();
    s.set_embedding_provider(Arc::new(PrefixEncoder));
    for name in std::iter::once("entity".to_owned()).chain((0..64).map(|i| format!("doc{i}"))) {
        let id = s
            .lookup(&format!("https://example.org/{name}"))
            .unwrap()
            .unwrap();
        let text = build_entity_text(&s, id).unwrap();
        s.embed_entity(id, &text, &PrefixEncoder.embed_text(&text).unwrap(), AT)
            .unwrap();
    }
    let id = s.lookup("https://example.org/entity").unwrap().unwrap();
    (s, id)
}

#[test]
fn shared_entity_document_matches_vector_text_and_ranks_among_long_documents() {
    let (s, id) = fixture();
    let text = build_entity_text(&s, id).unwrap();
    assert_eq!(
        text,
        "automation | type: container, host | located in: site-a. controls workflows"
    );
    check_search(&s, id, &text);
}

#[test]
fn compound_type_retains_exact_match_and_exposes_words_alongside_long_prose() {
    let (s, id) = fixture_with("LXCContainer", &"operates workflows ".repeat(50));
    let text = build_entity_text(&s, id).unwrap();
    assert!(
        s.keyword_search("site-a automation LXCContainer", 20, None, None)
            .unwrap()
            .iter()
            .any(|h| h.entity_id == id)
    );
    check_search(&s, id, &text);
    assert_eq!(text.matches("automation").count(), 2);
}

fn check_search(s: &Store, id: i64, text: &str) {
    let indexed: String = s.conn.query_row("SELECT description FROM lexical_fts JOIN facts f ON f.rowid=-lexical_fts.rowid WHERE f.e=?1", [id], |r| r.get(0)).unwrap();
    assert_eq!(indexed, text);
    assert_eq!(
        s.vector_store().current_embedding_text(id).unwrap(),
        Some(indexed)
    );
    let hits = s
        .keyword_search("site-a automation container", 100, None, None)
        .unwrap();
    let rank = hits.iter().position(|h| h.entity_id == id);
    assert!(
        rank.is_some_and(|r| r < 20),
        "rank={rank:?}; scores={:?}",
        hits.iter()
            .map(|h| (h.entity_id, h.score))
            .collect::<Vec<_>>()
    );
    let semantic = s
        .vector_search(&PrefixEncoder.embed_text("automation").unwrap(), 20, None)
        .unwrap();
    assert!(semantic.iter().any(|h| h.entity_id == id));
    #[cfg(feature = "mcp")]
    {
        let out = crate::mcp::tools::tool_search(s, &serde_json::json!({"query":"site-a automation container", "mode":"hybrid", "limit":20})).unwrap();
        assert!(
            out["results"]
                .as_array()
                .unwrap()
                .iter()
                .any(|h| h["entity"] == "https://example.org/entity" || h["entity"] == "ex:entity"),
            "{out}"
        );
    }
}

#[test]
fn refresh_dry_run_and_negative_control_for_assertion_only_index() {
    let (s, id) = fixture();
    s.conn.execute("DELETE FROM lexical_fts WHERE rowid IN (SELECT -fact_id FROM entity_lexical_documents WHERE entity_id=?1)", [id]).unwrap();
    assert!(
        !s.keyword_search("site-a automation container", 100, None, None)
            .unwrap()
            .iter()
            .any(|h| h.entity_id == id)
    );
    let before = s.conn.total_changes();
    assert_eq!(s.refresh_entity_lexical(id, true).unwrap(), 1);
    assert_eq!(s.conn.total_changes(), before);
    assert_eq!(s.refresh_entity_lexical(id, false).unwrap(), 1);
    assert_eq!(s.refresh_entity_lexical(id, true).unwrap(), 0);
    assert_eq!(
        s.keyword_search("documentation details site-a", 100, None, None)
            .unwrap()
            .len(),
        64
    );
    let hits = s
        .keyword_search("site-a automation container", 100, None, None)
        .unwrap();
    let rank = hits.iter().position(|h| h.entity_id == id);
    assert!(
        rank.is_some_and(|r| r < 20),
        "rank={rank:?}; scores={:?}",
        hits.iter()
            .map(|h| (h.entity_id, h.score))
            .collect::<Vec<_>>()
    );
    assert!(
        !s.keyword_search("site-a automation container", 100, Some(AT), None)
            .unwrap()
            .iter()
            .any(|h| h.entity_id == id),
        "historical search uses immutable assertions"
    );
}

#[test]
fn text_prefix_precedes_bounded_unicode_comments() {
    let (mut s, id) = fixture();
    let comment = s
        .intern("http://www.w3.org/2000/01/rdf-schema#comment")
        .unwrap();
    s.transact(
        &[crate::Datum {
            entity: id,
            attribute: comment,
            value: Value::Str("é".repeat(2000)),
            valid_from: "2026-02-01".into(),
            valid_to: None,
            op: crate::Op::Assert,
        }],
        "2026-02-01",
        None,
        None,
    )
    .unwrap();
    let text = build_entity_text(&s, id).unwrap();
    let (prefix, details) = text.split_once(". ").unwrap();
    assert_eq!(
        prefix,
        "automation | type: container, host | located in: site-a"
    );
    assert_eq!(details.chars().count(), 512);
    assert_eq!(s.refresh_entity_lexical(id, true).unwrap(), 0);
}

#[test]
fn entity_documents_keep_graph_scope_and_rebuild_without_a_provider() {
    let mut s = Store::open_in_memory_test_ns().unwrap();
    s.set_base_ns("https://example.org/");
    s.embedding_config_mut().auto_embed = false;
    let entity = s.intern("https://example.org/thing").unwrap();
    let root = r#"@prefix ex: <https://example.org/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:thing rdfs:label "automation" ; ex:runs_on ex:site .
ex:site rdfs:label "root-site" ."#;
    crate::rdf::ingest_rdf(
        &mut s,
        root.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        AT,
        None,
        None,
    )
    .unwrap();
    let g = s.graph_create("https://example.org/private").unwrap();
    crate::rdf::ingest_rdf_to_graph(
        &mut s,
        root.replace("root-site", "named-site").as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        AT,
        None,
        None,
        g,
    )
    .unwrap();
    s.initialize_lexical_index().unwrap();
    while !s.backfill_lexical_batch(2).unwrap().complete {}
    assert!(!s.has_embedding_provider());
    for (graph, expected, forbidden) in [
        (0, "root-site automation", "named-site automation"),
        (g, "named-site automation", "root-site automation"),
    ] {
        let hits = s
            .keyword_search_hits_in_graphs(expected, 20, None, None, &[graph])
            .unwrap();
        assert!(hits.iter().any(|h| h.matched.entity_id == entity));
        assert!(
            s.keyword_search_hits_in_graphs(forbidden, 20, None, None, &[graph])
                .unwrap()
                .is_empty()
        );
        let indexed: String = s.conn.query_row("SELECT description FROM lexical_fts JOIN entity_lexical_documents d ON -d.fact_id=lexical_fts.rowid WHERE d.entity_id=?1 AND d.graph_id=?2",params![entity,graph], |r|r.get(0)).unwrap();
        assert_eq!(
            indexed,
            crate::embedding::build_entity_text_in_graph(&s, entity, graph).unwrap()
        );
    }
    assert!(crate::share_completeness::disposition("entity_lexical_documents").is_some());
}
