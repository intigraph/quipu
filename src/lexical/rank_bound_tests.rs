use super::*;
use crate::{Datum, Op, Store, Value};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const T1: &str = "2026-01-01T00:00:00Z";
const LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
const BROAD: usize = 2_000;
const TITLED: usize = 20;

/// `TITLED` entities carry the term in a label; `BROAD` more carry it only in
/// an ordinary attribute, as a broad one-word term does in production.
fn broad_store() -> Store {
    let mut s = Store::open_in_memory().unwrap();
    s.search_config_mut().keyword = true;
    // The request deadline installs its own progress handler; the step
    // counter below needs the connection's handler slot.
    s.search_config_mut().query_timeout_ms = 0;
    s.initialize_lexical_index().unwrap();
    let label = s.intern(LABEL).unwrap();
    let attribute = s.intern("urn:test:note").unwrap();
    let mut batch = Vec::new();
    for i in 0..TITLED + BROAD {
        let (a, text) = if i < TITLED {
            (label, format!("needle title {i}"))
        } else {
            (attribute, format!("filler words {i} then a needle mention"))
        };
        batch.push(Datum {
            entity: s.intern(&format!("urn:test:e{i}")).unwrap(),
            attribute: a,
            value: Value::Str(text),
            valid_from: T1.into(),
            valid_to: None,
            op: Op::Assert,
        });
    }
    s.transact(&batch, T1, None, None).unwrap();
    s
}

fn hits(s: &Store, limit: usize) -> (Vec<String>, Option<KeywordBound>) {
    let (hits, bound) = s
        .keyword_search_request(("needle", None), limit, None, None, &[0])
        .unwrap();
    let iris = hits
        .iter()
        .map(|h| s.resolve(h.matched.entity_id).unwrap())
        .collect();
    (iris, bound)
}

fn steps(s: &Store, work: impl FnOnce()) -> usize {
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = steps.clone();
    s.conn
        .progress_handler(
            100,
            Some(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                false
            }),
        )
        .unwrap();
    work();
    s.conn.progress_handler(0, None::<fn() -> bool>).unwrap();
    steps.load(Ordering::SeqCst)
}

#[test]
fn title_expression_nests_column_filters() {
    assert_eq!(
        title_expression("\"a\" AND \"b\""),
        "{label type_names} : (\"a\" AND \"b\")"
    );
}

#[test]
fn count_stops_one_past_the_ceiling() {
    let s = broad_store();
    assert_eq!(bounded_count(&s.conn, "\"needle\"", 10).unwrap(), 11);
    assert_eq!(
        bounded_count(&s.conn, "\"needle\"", 1_000_000).unwrap(),
        TITLED + BROAD
    );
}

#[test]
fn below_the_ceiling_results_are_identical_to_unbounded() {
    let mut s = broad_store();
    s.search_config_mut().keyword_rank_max_documents = 0;
    let unbounded = hits(&s, 50);
    s.search_config_mut().keyword_rank_max_documents = TITLED + BROAD;
    let bounded = hits(&s, 50);
    assert_eq!(unbounded.1, None);
    assert_eq!(bounded, unbounded);
}

#[test]
fn broad_terms_rank_the_title_tier_and_say_so() {
    let mut s = broad_store();
    s.search_config_mut().keyword_rank_max_documents = 100;
    let (iris, bound) = hits(&s, 50);
    assert_eq!(
        bound,
        Some(KeywordBound {
            max_ranked_documents: 100,
            ranked_fields: "title",
            ranked_documents: TITLED,
        })
    );
    assert_eq!(iris.len(), TITLED);
    for iri in iris {
        let n: usize = iri.trim_start_matches("urn:test:e").parse().unwrap();
        assert!(n < TITLED, "{iri} matched outside the title tier");
    }
}

#[test]
fn an_oversized_title_tier_ranks_nothing_and_says_so() {
    let mut s = broad_store();
    s.search_config_mut().keyword_rank_max_documents = TITLED - 1;
    let (iris, bound) = hits(&s, 50);
    assert!(iris.is_empty());
    assert_eq!(
        bound,
        Some(KeywordBound {
            max_ranked_documents: TITLED - 1,
            ranked_fields: "none",
            ranked_documents: 0,
        })
    );
}

#[test]
fn search_response_reports_the_bound_as_truncation() {
    let mut s = broad_store();
    s.search_config_mut().keyword_rank_max_documents = 100;
    let request = json!({"mode":"keyword","query":"needle","limit":50});
    let response = crate::tool_search(&s, &request).unwrap();
    assert_eq!(response["truncated"], true);
    assert_eq!(response["complete"], false);
    assert_eq!(response["keyword_bound"]["ranked_fields"], "title");
    assert_eq!(response["keyword_bound"]["max_ranked_documents"], 100);
    let mut strict = request.clone();
    strict["require_complete"] = json!(true);
    assert!(crate::tool_search(&s, &strict).is_err());
    // Below the ceiling the field is absent and the answer is complete.
    s.search_config_mut().keyword_rank_max_documents = 0;
    let response = crate::tool_search(&s, &request).unwrap();
    assert!(response.get("keyword_bound").is_none());
}

#[test]
fn bounded_ranking_does_not_score_every_broad_match() {
    let mut s = broad_store();
    s.search_config_mut().keyword_rank_max_documents = 0;
    let unbounded = steps(&s, || drop(hits(&s, 10)));
    s.search_config_mut().keyword_rank_max_documents = 100;
    let bounded = steps(&s, || drop(hits(&s, 10)));
    println!("100-step callbacks: bounded={bounded}, unbounded={unbounded}");
    assert!(unbounded > 200, "positive control must rank every match");
    assert!(
        bounded * 5 < unbounded,
        "bounded={bounded} unbounded={unbounded}"
    );
}
