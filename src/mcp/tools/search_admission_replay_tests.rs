//! Judged admission replay: score proposed context-admission rules against the
//! served rule on identical captured candidates.
//!
//! The suite holds captured `/search` responses (diagnostic `results` included)
//! with graded judgments of each candidate. Every variant re-runs the real
//! admission code over the same rows, so the only difference measured is the
//! rule. Private captures stay outside the repository; run them with
//! `just search-eval admission <suite.json>`.
use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::{Policy, Subject, Variant};

const SUITE_SCHEMA: &str = "quipu-admission-replay/v1";

fn variants() -> Vec<(&'static str, Variant)> {
    let v = |decide_within, subject| Variant {
        decide_within,
        subject,
    };
    vec![
        ("served", Variant::SERVED),
        ("top3_decides", v(3, Subject::FirstTerm)),
        ("top5_decides", v(5, Subject::FirstTerm)),
        ("top20_decides", v(20, Subject::FirstTerm)),
        ("coverage_subject", v(1, Subject::Coverage)),
        ("coverage_subject+top5", v(5, Subject::Coverage)),
        ("coverage_subject+top20", v(20, Subject::Coverage)),
    ]
}

struct Outcome {
    reason: String,
    admitted: Vec<String>,
}

fn admit(input: &Value, captured: &Value, variant: Variant) -> Outcome {
    let mut response = json!({
        "results": captured["results"].clone(),
        "ranking": captured["ranking"].clone(),
        "shard_fusion": captured["shard_fusion"].clone(),
    });
    Policy::parse(input)
        .expect("captured input parses")
        .annotate_with(input, &mut response, variant)
        .expect("captured response annotates");
    Outcome {
        reason: response["context"]["reason"]
            .as_str()
            .unwrap_or("")
            .to_owned(),
        admitted: response["context_results"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| row["entity"].as_str().unwrap_or("").to_owned())
            .collect(),
    }
}

fn ratio(n: usize, d: usize) -> Value {
    if d == 0 {
        Value::Null
    } else {
        json!(n as f64 / d as f64)
    }
}

/// Score every variant. Grades are 0..=3; a grade above zero is relevant.
/// Unjudged admitted rows are counted, never assumed relevant or irrelevant.
fn replay(suite: &Value) -> Value {
    assert_eq!(suite["schema"], SUITE_SCHEMA, "unknown suite schema");
    let queries = suite["queries"].as_array().expect("queries array");
    assert!(!queries.is_empty(), "empty suite");
    let mut served_reasons = Vec::new();
    for q in queries {
        let served = admit(&q["input"], &q["response"], Variant::SERVED);
        // Fidelity: replaying the served rule must reproduce what the server
        // said, or the capture is not the input the server judged.
        if let Some(said) = q["response"]["context"]["reason"].as_str() {
            assert_eq!(
                served.reason, said,
                "replay diverges from capture: {}",
                q["id"]
            );
        }
        served_reasons.push(served.reason);
    }
    let grade = |q: &Value, e: &str| q["relevance"][e].as_u64();
    let answerable = queries
        .iter()
        .filter(|q| {
            q["relevance"]
                .as_object()
                .is_some_and(|m| m.values().any(|g| g.as_u64().unwrap_or(0) > 0))
        })
        .count();
    let mut report = BTreeMap::new();
    // Query -> variant -> first admitted entity (null: NO CONTEXT). The judge
    // grades these decision rows first; they set query precision.
    let mut first_admitted: BTreeMap<String, BTreeMap<&str, Value>> = BTreeMap::new();
    for (name, variant) in variants() {
        let (mut context, mut rel_rows, mut irr_rows, mut unj_rows) = (0, 0, 0, 0);
        let (mut top_rel, mut top_irr, mut top_unj) = (0, 0, 0);
        let (mut gained, mut lost, mut wrong) = (vec![], vec![], vec![]);
        for (q, served_reason) in queries.iter().zip(&served_reasons) {
            let out = admit(&q["input"], &q["response"], variant);
            let id = q["id"].as_str().unwrap_or("").to_owned();
            let admitted = out.reason == "sufficient_context";
            first_admitted.entry(id.clone()).or_default().insert(
                name,
                if admitted {
                    json!(out.admitted.first())
                } else {
                    Value::Null
                },
            );
            match (served_reason == "sufficient_context", admitted) {
                (false, true) => gained.push(id.clone()),
                (true, false) => lost.push(id.clone()),
                _ => {}
            }
            if !admitted {
                continue;
            }
            context += 1;
            for e in &out.admitted {
                match grade(q, e) {
                    Some(0) => irr_rows += 1,
                    Some(_) => rel_rows += 1,
                    None => unj_rows += 1,
                }
            }
            match out.admitted.first().and_then(|e| grade(q, e)) {
                Some(0) => {
                    top_irr += 1;
                    wrong.push(id);
                }
                Some(_) => top_rel += 1,
                None => top_unj += 1,
            }
        }
        report.insert(
            name,
            json!({
                "context_queries": context,
                "first_admitted_relevant": top_rel,
                "first_admitted_irrelevant": top_irr,
                "first_admitted_unjudged": top_unj,
                "query_precision": ratio(top_rel, top_rel + top_irr),
                "answerable_recall": ratio(top_rel, answerable),
                "admitted_rows": {"relevant": rel_rows, "irrelevant": irr_rows, "unjudged": unj_rows},
                "row_precision": ratio(rel_rows, rel_rows + irr_rows),
                "gained_vs_served": gained,
                "lost_vs_served": lost,
                "wrong_first_admitted": wrong,
            }),
        );
    }
    json!({
        "schema": "quipu-admission-replay-report/v1",
        "queries": queries.len(),
        "answerable": answerable,
        "variants": report,
        "first_admitted": first_admitted,
    })
}

fn hit(entity: &str, text: &str, rank: u64) -> Value {
    json!({"entity": entity, "text": text, "ranking_reason": "hybrid",
           "shard_rank": rank, "fusion_rank": rank, "evidence_score": 1.0 / (60.0 + rank as f64),
           "score": 1.0 / (60.0 + rank as f64)})
}

/// Synthetic shapes of the measured failures: a generic class row ranked
/// first, held answers below it, and a query whose subject is not first.
fn fixture() -> Value {
    let parallel = |rows: Vec<Value>, reason: &str| {
        json!({"shard_fusion": "rrf", "ranking": "hybrid", "results": rows,
               "context": {"reason": reason}})
    };
    json!({"schema": SUITE_SCHEMA, "queries": [
        {"id": "top-row-veto",
         "input": {"query": "zorbit directive dawn sweep"},
         "response": parallel(vec![
             hit("ex:Directive", "Directive", 1),
             hit("ex:zorbit-dawn-sweep", "zorbit directive: dawn sweep runs at six", 2),
             hit("ex:zorbit-other", "zorbit directive about sweep cadence", 3),
         ], "subject_not_covered"),
         "relevance": {"ex:Directive": 0, "ex:zorbit-dawn-sweep": 3, "ex:zorbit-other": 1}},
        {"id": "subject-not-first",
         "input": {"query": "systemd quellbox restart"},
         "response": parallel(vec![
             hit("ex:quellbox-restart", "quellbox service runbook: restart with systemctl", 1),
         ], "subject_not_covered"),
         "relevance": {"ex:quellbox-restart": 3}},
        {"id": "coincidence-below",
         "input": {"query": "vantor lease renewal"},
         "response": parallel(vec![
             hit("ex:lease", "lease renewal policy for office space", 1),
             hit("ex:vantor-unrelated", "vantor renewal of a domain lease", 2),
         ], "subject_not_covered"),
         "relevance": {"ex:lease": 0, "ex:vantor-unrelated": 0}},
        {"id": "served-correct",
         "input": {"query": "pellmar backup schedule"},
         "response": parallel(vec![
             hit("ex:pellmar-backup", "pellmar backup schedule is nightly", 1),
         ], "sufficient_context"),
         "relevance": {"ex:pellmar-backup": 2}},
    ]})
}

#[test]
fn served_variant_is_the_production_rule() {
    // annotate() and annotate_with(SERVED) must agree on every fixture shape.
    for q in fixture()["queries"].as_array().unwrap() {
        let mut a = q["response"].clone();
        let mut b = q["response"].clone();
        let policy = Policy::parse(&q["input"]).unwrap();
        policy.annotate(&q["input"], &mut a).unwrap();
        policy
            .annotate_with(&q["input"], &mut b, Variant::SERVED)
            .unwrap();
        assert_eq!(a, b);
    }
}

#[test]
fn replay_scores_each_rule_on_the_same_candidates() {
    let report = replay(&fixture());
    let v = |name: &str| report["variants"][name].clone();
    assert_eq!(report["answerable"], 3);
    assert_eq!(v("served")["context_queries"], 1);
    assert_eq!(v("served")["query_precision"], 1.0);
    // Removing the top-row veto recovers the held answer at rank 2, and also
    // admits the lower-ranked coincidence the veto exists to refuse.
    let wider = v("top3_decides");
    assert_eq!(
        wider["gained_vs_served"],
        json!(["top-row-veto", "coincidence-below"])
    );
    assert_eq!(wider["wrong_first_admitted"], json!(["coincidence-below"]));
    assert_eq!(wider["query_precision"], 2.0 / 3.0);
    // Coverage-only subject admits the runbook whose subject was not first,
    // and also the top-ranked row that never names the query's subject.
    let coverage = v("coverage_subject");
    assert_eq!(
        coverage["gained_vs_served"],
        json!(["subject-not-first", "coincidence-below"])
    );
    assert_eq!(
        coverage["wrong_first_admitted"],
        json!(["coincidence-below"])
    );
    assert_eq!(coverage["lost_vs_served"], json!([]));
    assert_eq!(coverage["admitted_rows"]["relevant"], 2);
    assert_eq!(
        report["first_admitted"]["top-row-veto"]["served"],
        Value::Null
    );
    assert_eq!(
        report["first_admitted"]["top-row-veto"]["top3_decides"],
        "ex:zorbit-dawn-sweep"
    );
}

#[test]
#[should_panic(expected = "replay diverges from capture")]
fn a_capture_the_served_rule_does_not_reproduce_is_refused() {
    let mut suite = fixture();
    suite["queries"][3]["response"]["context"]["reason"] = json!("no_candidates");
    replay(&suite);
}

/// Run a private judged capture: `QUIPU_ADMISSION_REPLAY=<suite.json>`.
#[test]
#[ignore = "needs a private judged capture; run with just search-eval admission"]
fn judged_admission_replay() {
    let path = std::env::var("QUIPU_ADMISSION_REPLAY").expect("QUIPU_ADMISSION_REPLAY");
    let suite: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("read suite")).unwrap();
    let report = replay(&suite);
    let out = serde_json::to_string_pretty(&report).unwrap();
    if let Ok(dest) = std::env::var("QUIPU_ADMISSION_REPORT") {
        std::fs::write(dest, &out).expect("write report");
    }
    println!("{out}");
}
