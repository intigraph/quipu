use super::*;

#[test]
fn parallel_rrf_scores_never_substitute_for_cosine_or_lexical_evidence() {
    for (similarity, floor, accepted) in [(0.1, 0.52, false), (0.8, 0.52, true), (0.8, 0.9, false)]
    {
        let mut row = candidate("dinosaur names directive", similarity);
        row["score"] = json!(0.99);
        row["shard_rank"] = json!(1);
        let input = json!({"query":"dinosaur names", "context_similarity_floor":floor});
        let mut out = json!({"shard_fusion":"rrf","results":[row]});
        Policy::parse(&input)
            .unwrap()
            .annotate(&input, &mut out)
            .unwrap();
        assert_eq!(out["insufficient_context"], !accepted);
        if accepted {
            assert!(valid_admitted_row(
                &out["context"],
                &out["context_results"][0]
            ));
        }
    }
}

fn candidate(text: &str, similarity: f64) -> Value {
    json!({"entity":"urn:fixture","text":text,"similarity":similarity,"score":similarity,
        "source":"knowledge","valid_from":"2026-01-01","valid_to":null})
}

fn response(query: &str, rows: &[Value]) -> Value {
    let mut response = json!({"count":rows.len(),"results":rows});
    Policy::parse(&json!({}))
        .unwrap()
        .annotate(&json!({"query":query}), &mut response)
        .unwrap();
    response
}

#[test]
fn three_arms_separate_domain_vocabulary_from_subject_evidence() {
    // Measured score shapes, deliberately small controlled text fixtures.
    // These are not claims about today's whole live graph. Synthetic subjects
    // are constructed so indexing this source cannot manufacture their evidence.
    for (query, text, similarity, reason) in [
        (
            concat!("quaffle", "plex service restart loop journal evidence"),
            "Service restart journal evidence",
            0.566286257,
            "subject_not_covered",
        ),
        (
            concat!("Cassan", "dra nodetool status replication factor"),
            "Quipu RDF performance benchmark",
            0.393081124,
            "no_result_above_floor",
        ),
        (
            "quipu read pool FIFO admission stall",
            "Quipu read pool contention proof",
            0.604687809,
            "sufficient_context",
        ),
    ] {
        let row = candidate(text, similarity);
        let out = response(query, std::slice::from_ref(&row));
        let accepted = reason == "sufficient_context";
        assert_eq!(out["insufficient_context"], !accepted, "{query}");
        assert_eq!(out["context"]["reason"], reason);
        assert_eq!(
            out["results"],
            json!([row]),
            "diagnostic ranking must remain intact"
        );
        assert_eq!(
            out["context_results"].as_array().unwrap().len(),
            usize::from(accepted)
        );
        assert_eq!(
            out["context"]["outcome"],
            if accepted { "CONTEXT" } else { "NO CONTEXT" }
        );
    }
}

#[test]
fn identifiers_are_exact_case_insensitive_and_not_substrings() {
    for id in [
        "aegis-ab12",
        "worker.service",
        "node.example",
        "deadbeef1234",
        "urn:thing/x",
    ] {
        let query = format!("what is {id}");
        let exact = response(
            &query,
            &[candidate(&format!("({})", id.to_uppercase()), 0.8)],
        );
        assert_eq!(exact["insufficient_context"], false, "{id}");
        for wrong in [
            format!("prefix{id}"),
            format!("{id}-other"),
            format!("{id}/child"),
        ] {
            let out = response(&query, &[candidate(&wrong, 0.9)]);
            assert_eq!(out["insufficient_context"], true, "{wrong}");
        }
    }
}

#[test]
fn floor_is_inclusive_and_fused_scores_cannot_stand_in_for_cosine() {
    assert_eq!(
        response("memory", &[candidate("memory", 0.52)])["insufficient_context"],
        false
    );
    assert_eq!(
        response("memory", &[candidate("memory", 0.51999)])["insufficient_context"],
        true
    );
    for row in [
        json!({"text":"memory","score":100}),
        json!({"text":"memory","score":100,"similarity":null}),
        json!({"text":"memory","score":100,"similarity":1.1}),
    ] {
        assert_eq!(
            response("memory", &[row])["context"]["reason"],
            "similarity_unavailable"
        );
    }
    let mut low = candidate("memory", 0.1);
    low["score"] = json!(100);
    assert_eq!(response("memory", &[low])["insufficient_context"], true);
}

#[test]
fn coverage_and_top_hit_must_both_pass_and_provenance_survives() {
    let weak = candidate("memory", 0.9);
    let strong = candidate("memory scheduler allocation budget", 0.8);
    let out = response(
        "memory scheduler allocation budget",
        &[weak, strong.clone()],
    );
    assert_eq!(out["context"]["reason"], "insufficient_term_coverage");
    assert_eq!(out["context_results"], json!([]));
    let out = response(
        "memory scheduler allocation budget",
        &[strong.clone(), candidate("other", 0.7)],
    );
    assert_eq!(out["context_results"], json!([strong]));
    assert_eq!(out["context_results"][0]["valid_from"], "2026-01-01");
    assert_eq!(out["context_results"][0]["source"], "knowledge");
}

#[test]
fn required_terms_is_the_plain_fraction_up_to_six_terms_then_capped() {
    for (n, required) in [
        (1, 1),
        (2, 1),
        (3, 2),
        (4, 2),
        (5, 3),
        (6, 3),
        (7, 3),
        (9, 3),
        (40, 3),
    ] {
        assert_eq!(required_terms(n), required, "{n} terms");
    }
    // The integer form is ceil(MIN_COVERAGE * n) only while the fraction is 0.5.
    assert!((MIN_COVERAGE - 0.5).abs() < f64::EPSILON);
    for n in 1..=2 * MAX_REQUIRED_TERMS {
        let required = required_terms(n);
        assert!(2 * required >= n && 2 * (required - 1) < n, "{n} terms");
    }
}

#[test]
fn long_question_admits_corroborated_rows_k4uz() {
    // Probe-B shape (aegis-k4uz): a nine-term question whose relevant rows
    // carry the subject plus a few terms. Synthetic words keep indexing this
    // source from manufacturing evidence.
    let subject = concat!("zor", "gleplex");
    let query = format!("w3x {subject} commons circle sitting breakaway timetable kort cagel");
    let four = candidate(&format!("w3x {subject} sitting baseline circle"), 0.745);
    let three = candidate(&format!("w3x {subject} circle roster"), 0.570);
    let two = candidate(&format!("w3x {subject} unrelated"), 0.9);
    let out = response(&query, &[four.clone(), three.clone(), two]);
    assert_eq!(out["context"]["reason"], "sufficient_context");
    assert_eq!(out["context_results"], json!([four, three]));
    // Before the cap, 4/9 and 3/9 fell under the 0.5 fraction.
    assert!(out["context"]["top_term_coverage"].as_f64().unwrap() < MIN_COVERAGE);
}

#[test]
fn short_queries_keep_the_exact_fraction_and_refusals_hold_on_long_ones() {
    // Up to six terms, behaviour is unchanged: 2 of 5 terms still refuses.
    let out = response(
        "memory scheduler allocation budget fairness",
        &[candidate("memory scheduler", 0.9)],
    );
    assert_eq!(out["context"]["reason"], "insufficient_term_coverage");
    let subject = concat!("zor", "gleplex");
    let query = format!("w3x {subject} commons circle sitting breakaway timetable kort cagel");
    // Floor, subject and identifier refusals are untouched by the cap.
    let below = response(
        &query,
        &[candidate(&format!("w3x {subject} circle sitting"), 0.51)],
    );
    assert_eq!(below["context"]["reason"], "no_result_above_floor");
    // The admission subject is the first query term ("w3x"), not the rarest.
    let no_subject = response(
        &query,
        &[candidate(&format!("{subject} commons circle sitting"), 0.9)],
    );
    assert_eq!(no_subject["context"]["reason"], "subject_not_covered");
    let id_query = format!("w3x {subject} commons circle sitting breakaway aegis-zz99");
    let no_id = response(
        &id_query,
        &[candidate(&format!("w3x {subject} circle sitting"), 0.9)],
    );
    assert_eq!(no_id["context"]["reason"], "identifier_not_covered");
}

#[test]
fn missing_query_empty_candidates_and_invalid_floors_are_explicit() {
    assert_eq!(
        response("", &[candidate("memory", 0.9)])["context"]["reason"],
        "query_terms_unavailable"
    );
    assert_eq!(response("what is the", &[])["insufficient_context"], true);
    assert_eq!(
        response("memory", &[])["context"]["reason"],
        "no_candidates"
    );
    assert_eq!(
        response(&"é".repeat(4097), &[])["context"]["reason"],
        "query_too_long"
    );
    for floor in [json!(-0.1), json!(1.1), json!("0.52"), Value::Null] {
        assert!(Policy::parse(&json!({"context_similarity_floor":floor})).is_err());
    }
}

#[test]
fn actual_search_carries_context_contract_without_rewriting_ranking() {
    use crate::vector::KnowledgeVectorStore;
    let store = crate::Store::open_in_memory().unwrap();
    let id = store.intern("urn:memory").unwrap();
    store
        .embed_entity(id, "memory scheduler allocation", &[1.0, 0.0], "2026-01-01")
        .unwrap();
    let query = json!({"query":"memory scheduler allocation","embedding":[1.0,0.0]});
    let out = crate::tool_search(&store, &query).unwrap();
    assert_eq!(out["context"]["contract"], "quipu-context/v1");
    assert_eq!(out["insufficient_context"], false, "{out}");
    assert_eq!(out["context_results"], out["results"]);
    let missing = crate::tool_search(
        &store,
        &json!({"query":concat!("quaffle", "plex scheduler allocation"),"embedding":[1.0,0.0]}),
    )
    .unwrap();
    assert_eq!(missing["insufficient_context"], true);
    assert_eq!(missing["context_results"], json!([]));
    assert_eq!(missing["results"].as_array().unwrap().len(), 1);
}

#[test]
fn malformed_backend_response_is_an_error_not_zero_context() {
    let policy = Policy::parse(&json!({})).unwrap();
    for mut body in [
        json!({"error":"unavailable"}),
        json!({"results":null}),
        json!([]),
    ] {
        assert!(
            policy
                .annotate(&json!({"query":"memory"}), &mut body)
                .is_err()
        );
    }
}

#[test]
fn six_historical_score_arrays_project_to_the_provisional_floor() {
    // Dated reported cosine arrays, not reconstructed historical response text.
    // Controlled matching text isolates the floor from subject/coverage tests.
    for (scores, expected) in [
        ([0.533, 0.522, 0.477], true),
        ([0.574, 0.572, 0.559], true),
        ([0.482, 0.454, 0.452], false),
        ([0.392, 0.383, 0.370], false),
        ([0.484, 0.482, 0.473], false),
        ([0.510, 0.495, 0.492], false),
    ] {
        let rows: Vec<_> = scores
            .iter()
            .map(|score| candidate("reference subject", *score))
            .collect();
        let out = response("reference subject", &rows);
        assert_eq!(out["insufficient_context"], !expected);
        assert_eq!(out["results"], json!(rows));
        if !expected {
            assert_eq!(out["context"]["reason"], "no_result_above_floor");
        }
    }
}
#[test]
fn hybrid_context_uses_rank_and_terms_not_cosine() {
    let input = json!({"query":"holon definition"});
    let policy = Policy::parse(&input).unwrap();
    for cosine in [json!(0.1), Value::Null] {
        let row = json!({"entity":"urn:holon","text":"holon definition", "similarity":cosine,
            "ranking_reason":"hybrid","fusion_rank":1,"score":0.016});
        let mut body = json!({"count":1,"ranking":"hybrid","results":[row]});
        policy.annotate(&input, &mut body).unwrap();
        assert_eq!(body["context"]["outcome"], "CONTEXT");
        assert!(valid_admitted_row(&body["context"], &body["results"][0]));
        assert_eq!(
            crate::search_outcome::classify(crate::search_outcome::Operation::Search, &body)
                .outcome,
            crate::search_outcome::Outcome::Hits
        );
        for (field, value) in [
            ("text", json!("unrelated")),
            ("fusion_rank", json!(21)),
            ("score", json!(0)),
            ("score", json!(1.01)),
            ("ranking_reason", json!("semantic")),
        ] {
            let mut bad = body.clone();
            bad["results"][0][field] = value;
            // The entity itself contains holon, so remove it for the no-term control.
            if field == "text" {
                bad["results"][0]["entity"] = json!("urn:unrelated");
            }
            policy.annotate(&input, &mut bad).unwrap();
            assert_eq!(bad["context"]["outcome"], "NO CONTEXT", "{field}");
        }
        let mut identifier = body.clone();
        policy
            .annotate(&json!({"query":"holon aegis-k4uz.1"}), &mut identifier)
            .unwrap();
        assert_eq!(identifier["context"]["outcome"], "NO CONTEXT");
        let mut lower_hit = body.clone();
        let mut unrelated = row.clone();
        unrelated["entity"] = json!("urn:unrelated");
        unrelated["text"] = json!("unrelated");
        lower_hit["results"] = json!([unrelated, row]);
        policy.annotate(&input, &mut lower_hit).unwrap();
        assert_eq!(lower_hit["context"]["outcome"], "NO CONTEXT");
        let mut semantic = body.clone();
        semantic["ranking"] = json!("semantic");
        policy.annotate(&input, &mut semantic).unwrap();
        assert_eq!(semantic["context"]["outcome"], "NO CONTEXT");
    }
}

/// aegis-xc7 diagnosis-only regression: all comments are asserted together, so
/// none is a superseded description. A deterministic provider removes model
/// quality and a missing vector from the failure being measured here.
#[test]
fn entity_terms_split_across_label_and_same_transaction_comments_are_admitted() {
    struct AlignedProvider;
    impl crate::embedding::EmbeddingProvider for AlignedProvider {
        fn embed_text(&self, _text: &str) -> crate::Result<Vec<f32>> {
            Ok(vec![1.0, 0.0])
        }

        fn dimension(&self) -> usize {
            2
        }
    }

    use crate::vector::KnowledgeVectorStore;
    let mut store = crate::Store::open_in_memory().unwrap();
    store.set_embedding_provider(std::sync::Arc::new(AlignedProvider));
    store.embedding_config_mut().auto_embed = true;
    let label = concat!("frob", "nix");
    let entity = "https://example.invalid/subject/one";
    let turtle = format!(
        "@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         <{entity}> rdfs:label \"{label}\" ;\n\
         rdfs:comment \"automation service\", \"container management\", \"inventory fixture\" ."
    );
    crate::rdf::ingest_rdf(
        &mut store,
        turtle.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
    )
    .unwrap();
    let id = store.lookup(entity).unwrap().unwrap();
    let comment = store
        .lookup("http://www.w3.org/2000/01/rdf-schema#comment")
        .unwrap()
        .unwrap();
    let facts = store.entity_facts(id).unwrap();
    let comments: Vec<_> = facts.iter().filter(|f| f.attribute == comment).collect();
    assert_eq!(
        comments.len(),
        3,
        "all three comments must exist in the graph"
    );
    assert!(comments.iter().all(|f| f.tx == comments[0].tx));
    assert_eq!(store.vector_count().unwrap(), 1, "the entity IS indexed");

    let control = crate::tool_search(&store, &json!({"query":label,"verbose":true})).unwrap();
    assert_eq!(control["context_results"][0]["entity"], entity);
    // Keep the short operational lookup separate from the longer coverage
    // regression: its terms are also split across the current comment cohort.
    let short_query = format!("{label} automation container");
    let short = crate::tool_search(&store, &json!({"query":short_query,"verbose":true})).unwrap();
    assert_eq!(short["insufficient_context"], false, "{short}");
    assert_eq!(short["context"]["top_term_coverage"], 1.0);
    assert_eq!(short["context_results"][0]["entity"], entity);
    let query = format!("{label} automation service container management inventory fixture");
    let result = crate::tool_search(&store, &json!({"query":query,"verbose":true})).unwrap();
    assert_eq!(result["results"][0]["entity"], entity);
    assert_eq!(result["results"][0]["similarity"], 1.0);
    assert_eq!(
        result["insufficient_context"], false,
        "an indexed entity must retain corroboration split across its label and current comments: {result}"
    );
    assert_eq!(result["context"]["top_term_coverage"], 1.0);
    assert_eq!(result["context_results"][0]["entity"], entity);
    for text in [
        "automation service",
        "container management",
        "inventory fixture",
    ] {
        assert!(
            result["context_results"][0]["text"]
                .as_str()
                .unwrap()
                .contains(text)
        );
    }
}

/// aegis-k4uz: keyword-only results carry BM25, never cosine. They are admitted
/// by rank plus subject/identifier/term coverage, return a defined outcome
/// instead of `similarity_unavailable`, and an unrelated hit stays NO CONTEXT.
#[test]
fn keyword_context_uses_rank_and_terms_not_similarity() {
    let input = json!({"query":"holon definition"});
    let policy = Policy::parse(&input).unwrap();
    let row = json!({"entity":"urn:holon","text":"holon definition","score":3.2,"bm25":-3.2,
        "ranking_reason":"keyword","keyword_rank":1,"source":"knowledge"});
    let mut body = json!({"count":1,"ranking":"keyword","results":[row]});
    policy.annotate(&input, &mut body).unwrap();
    assert_eq!(body["context"]["outcome"], "CONTEXT");
    assert_eq!(body["context"]["admission"], "keyword-ranked-terms/v1");
    assert!(valid_admitted_row(&body["context"], &body["results"][0]));
    assert_eq!(
        crate::search_outcome::classify(crate::search_outcome::Operation::Search, &body).outcome,
        crate::search_outcome::Outcome::Hits
    );
    for (field, value) in [
        ("text", json!("unrelated")),
        ("keyword_rank", json!(21)),
        ("keyword_rank", Value::Null),
        ("score", json!(-1.0)),
        ("ranking_reason", json!("semantic")),
    ] {
        let mut bad = body.clone();
        bad["results"][0][field] = value;
        if field == "text" {
            bad["results"][0]["entity"] = json!("urn:unrelated");
        }
        policy.annotate(&input, &mut bad).unwrap();
        assert_eq!(bad["context"]["outcome"], "NO CONTEXT", "{field}");
        assert_ne!(
            bad["context"]["reason"], "similarity_unavailable",
            "{field}"
        );
        assert!(
            !valid_admitted_row(&body["context"], &bad["results"][0]),
            "{field}"
        );
    }
    // A fused-rule envelope cannot vouch for a keyword row, nor the reverse.
    let mut forged = body["context"].clone();
    forged["admission"] = json!("hybrid-ranked-terms/v1");
    assert!(!valid_admitted_row(&forged, &body["results"][0]));
    forged["admission"] = json!("keyword-ranked-terms/v2");
    assert!(!valid_admitted_row(&forged, &body["results"][0]));
}

/// Live misses on 2026-12-01 (0.19.8): the entity whose label is the
/// query was ranked first with full term coverage and still refused.
#[test]
fn identifier_boundaries_accept_prefixes_and_sentence_punctuation() {
    let id = "helper-is-assistant-and-patrol-not-ops-minutia2";
    for text in [
        format!("a:{id} Directive"),
        format!("http://graph.example/ontology/{id}"),
        format!("Directive {id}. The operator ruled it."),
        format!("Directive {id}: no ops minutia"),
    ] {
        assert!(exact_identifier(&text, id), "{text}");
    }
    // A longer identifier is still a different identifier.
    for text in ["item-k4uz.1", "xitem-k4uz", "item-k4uz-2", "item-k4uz/1"] {
        assert!(!exact_identifier(text, "item-k4uz"), "{text}");
    }
}

#[test]
fn hyphenated_prose_is_not_a_required_identifier() {
    assert!(identifiers("read-only follow-up per-crew work-item rules").is_empty());
    assert_eq!(
        identifiers("read-only item-k4uz.1 graph_search 2026-11-30 a:Directive"),
        ["2026-11-30", "a:directive", "graph_search", "item-k4uz.1"]
    );
    let admitted = response(
        "helper-is-assistant-and-patrol-not-ops-minutia",
        &[candidate(
            "a:helper-is-assistant-and-patrol-not-ops-minutia. the helper is the assistant and runs patrol, not ops minutia",
            0.715,
        )],
    );
    assert_eq!(admitted["context"]["outcome"], "CONTEXT");
}

#[test]
fn a_row_first_by_name_cannot_withdraw_context_that_ranking_earned() {
    let mut named = candidate("alpha", 0.31);
    named["exact_name"] = json!("query");
    let near = candidate("alpha backup schedule", 0.8);
    let out = response("alpha", &[named.clone(), near.clone()]);
    assert_eq!(out["context"]["outcome"], "CONTEXT");
    assert_eq!(out["context_results"], json!([named, near]));
    assert_eq!(out["context"]["name_evidence"]["admitted_count"], 1);
    // The name does not admit a row that ranking refused: the first row
    // without a name is below the floor, so the last one stays out.
    let far = candidate("alpha notes", 0.4);
    let out = response("alpha", &[named.clone(), far, near.clone()]);
    assert_eq!(out["context_results"], json!([named]));
    // The same low score without a name match still decides.
    named.as_object_mut().unwrap().remove("exact_name");
    let out = response("alpha", &[named, near]);
    assert_eq!(out["context"]["reason"], "top_result_below_floor");
}
