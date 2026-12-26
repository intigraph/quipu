use super::*;
use crate::search_outcome::observation::Call;
use crate::search_outcome::{Summary, classify};
use serde_json::json;

#[test]
fn unknown_reason_text_never_becomes_a_metric_label() {
    let metrics = SearchMetrics::default();
    let mut event = event(Summary {
        outcome: Outcome::NoContext,
        zero_kind: Some(ZeroKind::AllRejected),
        candidate_count: Some(1),
        admitted_count: Some(0),
        result_count: None,
    });
    event.details = Some(crate::search_outcome::evidence::Details {
        context_reason: Some("private-reason-sentinel".into()),
        ..Default::default()
    });
    metrics.observe(&event);
    let mut text = String::new();
    metrics.render(&mut text);
    assert!(text.contains("reason=\"other\"} 1"));
    assert!(!text.contains("private-reason-sentinel"));
}

fn event(summary: Summary) -> Event {
    Call::new(Surface::Http, Operation::Query)
        .finish(Some(200), Some(summary))
        .unwrap()
}

#[test]
fn failures_and_missing_metadata_never_increment_a_zero_counter() {
    let metrics = SearchMetrics::default();
    for outcome in [
        Outcome::Unknown,
        Outcome::Error,
        Outcome::Timeout,
        Outcome::Refused,
    ] {
        metrics.observe(&event(Summary::unavailable(outcome)));
    }
    let mut text = String::new();
    metrics.render(&mut text);
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("quipu_search_requests_total{"))
            .count(),
        4
    );
    assert!(
        !text
            .lines()
            .any(|line| line.starts_with("quipu_search_zero_results_total{"))
    );
    assert!(!text.contains("cli_local")); // Unobserved surface is absent, not zero.
}

#[test]
fn positive_and_genuine_empty_controls_use_one_disjoint_zero_kind() {
    let metrics = SearchMetrics::default();
    metrics.observe(&event(classify(Operation::Query, &json!({"result":false}))));
    metrics.observe(&event(classify(
        Operation::Query,
        &json!({"rows":[],"count":0}),
    )));
    let mut text = String::new();
    metrics.render(&mut text);
    assert!(text.contains("outcome=\"hits\"} 1"));
    assert!(text.contains("outcome=\"empty\"} 1"));
    assert!(text.contains("kind=\"empty_rows\"} 1"));
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("quipu_search_zero_results_total{"))
            .count(),
        1
    );
    assert!(!text.contains("logical_call_id"));
    assert!(!text.contains("query_sha256"));
}

#[test]
fn malformed_external_summaries_cannot_fabricate_a_zero() {
    let metrics = SearchMetrics::default();
    let mut summary = Summary::unavailable(Outcome::Error);
    summary.zero_kind = Some(ZeroKind::EmptyRows);
    summary.result_count = Some(0);
    metrics.observe(&event(summary));
    let mut text = String::new();
    metrics.render(&mut text);
    assert!(
        !text
            .lines()
            .any(|line| line.starts_with("quipu_search_zero_results_total{"))
    );
}

#[test]
fn a_partial_zero_counts_one_request_and_no_miss_on_each_surface() {
    let body = |partial: bool| {
        json!({"results":[],"count":0,"context_results":[],"insufficient_context":true,
            "context":{"contract":"quipu-context/v1","similarity_floor":0.52,
                "outcome":"NO CONTEXT","reason":"no_candidates",
                "candidate_count":0,"admitted_count":0},
            "search_scope":{"partial":partial}})
    };
    let metrics = SearchMetrics::default();
    for surface in [Surface::Http, Surface::Mcp] {
        for partial in [true, false] {
            let call = Call::new(surface, Operation::Search);
            call.response(&json!({"query":"fixture"}), &body(partial));
            metrics.observe(&call.finish(Some(200), None).unwrap());
        }
    }
    let mut text = String::new();
    metrics.render(&mut text);
    let mut series: Vec<_> = text.lines().filter(|line| !line.starts_with('#')).collect();
    series.sort_unstable();
    // Every call is one request; only the complete search is also a miss.
    assert_eq!(
        series,
        [
            r#"quipu_search_miss_reasons_total{surface="http",operation="search",reason="no_candidates"} 1"#,
            r#"quipu_search_miss_reasons_total{surface="mcp",operation="search",reason="no_candidates"} 1"#,
            r#"quipu_search_requests_total{surface="http",operation="search",outcome="empty"} 1"#,
            r#"quipu_search_requests_total{surface="http",operation="search",outcome="unknown"} 1"#,
            r#"quipu_search_requests_total{surface="mcp",operation="search",outcome="empty"} 1"#,
            r#"quipu_search_requests_total{surface="mcp",operation="search",outcome="unknown"} 1"#,
            r#"quipu_search_zero_results_total{surface="http",operation="search",kind="no_candidates"} 1"#,
            r#"quipu_search_zero_results_total{surface="mcp",operation="search",kind="no_candidates"} 1"#,
        ]
    );
}
