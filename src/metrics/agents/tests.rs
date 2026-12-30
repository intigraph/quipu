use super::*;

#[test]
fn missing_and_unusable_agents_are_undeclared() {
    assert_eq!(normalize_agent(None), "undeclared");
    assert_eq!(normalize_agent(Some("  ")), "undeclared");
    assert_eq!(normalize_agent(Some("\"}\n")), "undeclared");
    assert_eq!(normalize_agent(Some("Franklin")), "franklin");
    assert_eq!(normalize_agent(Some("tim/session 7")), "tim");
    assert_eq!(normalize_agent(Some(&"x".repeat(80))).len(), 32);
}

#[test]
fn declared_class_replaces_the_agent_only_when_usable() {
    assert_eq!(
        metrics_agent(Some("worker-review-x7"), Some("worker-review")),
        Some("worker-review")
    );
    assert_eq!(metrics_agent(Some("tim"), None), Some("tim"));
    // A class that cleans to nothing must not hide the declared agent.
    assert_eq!(metrics_agent(Some("tim"), Some("")), Some("tim"));
    assert_eq!(metrics_agent(Some("tim"), Some("/// ")), Some("tim"));
    assert_eq!(
        metrics_agent(None, Some("worker-task")),
        Some("worker-task")
    );
    assert_eq!(metrics_agent(None, None), None);
    // No naming scheme is built in: a per-run name keeps its own label.
    assert_eq!(
        normalize_agent(Some("worker-review-x7")),
        "worker-review-x7"
    );
    // The class is bounded exactly like the agent.
    assert_eq!(
        normalize_agent(metrics_agent(Some("tim"), Some(&"X".repeat(80)))),
        "x".repeat(32)
    );
}

#[test]
fn declared_classes_keep_per_run_agents_within_the_budget() {
    let m = AgentQueryMetrics::default();
    for i in 0..MAX_AGENTS * 4 {
        let agent = format!("worker-review-r{i}");
        m.observe(
            "seeds",
            "/query",
            metrics_agent(Some(&agent), Some("worker-review")),
            200,
            0.5,
        );
    }
    m.observe(
        "seeds",
        "/query",
        metrics_agent(Some("worker-task-t1"), Some("worker-task")),
        200,
        0.5,
    );
    m.observe(
        "seeds",
        "/query",
        metrics_agent(Some("tim"), None),
        200,
        0.5,
    );
    let mut out = String::new();
    m.render(&mut out);
    assert!(out.contains(&format!(
        "quipu_http_agent_query_requests_total{{client=\"seeds\",agent=\"worker-review\"}} {}\n",
        MAX_AGENTS * 4
    )));
    assert!(out.contains(
        "quipu_http_agent_query_requests_total{client=\"seeds\",agent=\"worker-task\"} 1\n"
    ));
    assert!(
        out.contains("quipu_http_agent_query_requests_total{client=\"seeds\",agent=\"tim\"} 1\n")
    );
    assert!(!out.contains("agent=\"other\""));
}

#[test]
fn agents_fold_into_other_at_the_cap_and_existing_ones_keep_counting() {
    let m = AgentQueryMetrics::default();
    for i in 0..MAX_AGENTS + 10 {
        m.observe("seeds", "/query", Some(&format!("crew{i}")), 200, 0.5);
    }
    m.observe("seeds", "/query", Some("crew0"), 200, 0.5);
    m.observe("seeds", "/query", None, 200, 0.25);
    let map = m.map.lock().unwrap();
    let agents: BTreeSet<&str> = map.keys().map(|(_, a)| a.as_str()).collect();
    assert!(agents.len() <= MAX_AGENTS, "{}", agents.len());
    assert_eq!(
        map[&("seeds".into(), "crew0".into())]
            .outcomes
            .iter()
            .sum::<u64>(),
        2
    );
    // crew0..crew30 named, then everything else (incl. undeclared, which came late) is other.
    assert_eq!(
        map[&("seeds".into(), "other".into())]
            .outcomes
            .iter()
            .sum::<u64>(),
        12
    );
}

#[test]
fn render_names_both_series_and_escapes_nothing_unsafe() {
    let m = AgentQueryMetrics::default();
    m.observe("seeds", "/query", Some("tim"), 200, 1.5);
    m.observe("seeds", "/knot", Some("tim"), 200, 9.0);
    m.observe("seeds", "/query", None, 200, 0.5);
    let mut out = String::new();
    m.render(&mut out);
    assert!(
        out.contains("quipu_http_agent_query_requests_total{client=\"seeds\",agent=\"tim\"} 1\n")
    );
    assert!(out.contains(
        "quipu_http_agent_query_requests_total{client=\"seeds\",agent=\"undeclared\"} 1\n"
    ));
    assert!(
        out.contains("quipu_http_agent_query_seconds_total{client=\"seeds\",agent=\"tim\"} 1.5\n")
    );
    assert!(out.contains("DECLARED"));
}

#[test]
fn outcomes_partition_completions_and_interrupts_do_not_manufacture_responses() {
    let m = AgentQueryMetrics::default();
    for (status, outcome) in [
        (101, "ok"),
        (200, "ok"),
        (302, "ok"),
        (401, "client_error"),
        (408, "timeout"),
        (499, "client_closed"),
        (503, "unavailable"),
        (500, "server_error"),
    ] {
        m.observe("seeds", "/query", Some("Worker/session"), status, 0.25);
        let mut out = String::new();
        m.render(&mut out);
        assert!(out.contains(&format!("agent=\"worker\",outcome=\"{outcome}\"")));
    }
    m.interrupt("seeds", Some("worker"));
    m.interrupt("seeds", Some("worker"));
    let map = m.map.lock().unwrap();
    let entry = &map[&("seeds".into(), "worker".into())];
    assert_eq!(entry.outcomes, [3, 1, 1, 1, 1, 1]);
    assert_eq!(entry.seconds, 2.0);
    assert_eq!(entry.interrupts, 2);
    drop(map);
    let mut out = String::new();
    m.render(&mut out);
    assert!(
        out.contains(
            "quipu_http_agent_query_requests_total{client=\"seeds\",agent=\"worker\"} 8\n"
        )
    );
    assert!(out.contains(
        "quipu_query_agent_deadline_interrupts_total{client=\"seeds\",agent=\"worker\"} 2\n"
    ));
}

#[test]
fn worker_only_identity_has_zero_response_baselines_and_shared_caps() {
    let m = AgentQueryMetrics::default();
    m.interrupt("seeds", None);
    let mut out = String::new();
    m.render(&mut out);
    for outcome in super::super::outcomes::LABELS {
        assert!(out.contains(&format!("agent=\"undeclared\",outcome=\"{outcome}\"}} 0\n")));
    }
    assert!(out.contains("agent=\"undeclared\"} 0\n"));
    for client in 0..40 {
        for agent in 0..40 {
            let client = format!("client{client}");
            let agent = format!("agent{agent}");
            m.observe(&client, "/query", Some(&agent), 408, 0.0);
            m.interrupt(&client, Some(&agent));
        }
    }
    let map = m.map.lock().unwrap();
    assert!(map.len() <= super::super::MAX_CLIENTS * MAX_AGENTS);
    assert_eq!(map.values().map(|v| v.interrupts).sum::<u64>(), 1601);
    assert_eq!(map.values().flat_map(|v| v.outcomes).sum::<u64>(), 1600);
}

#[cfg(feature = "server")]
#[test]
fn header_helpers_read_the_class_and_fall_back_to_the_agent() {
    use axum::http::{HeaderMap, HeaderValue};
    let mut headers = HeaderMap::new();
    assert_eq!(declared_class(&headers), None);
    assert_eq!(metrics_agent_for(&headers), None);
    headers.insert("x-quipu-agent", HeaderValue::from_static("worker-task-x7"));
    assert_eq!(
        metrics_agent_for(&headers).as_deref(),
        Some("worker-task-x7")
    );
    headers.insert(AGENT_CLASS_HEADER, HeaderValue::from_static("  "));
    assert_eq!(
        metrics_agent_for(&headers).as_deref(),
        Some("worker-task-x7")
    );
    headers.insert(AGENT_CLASS_HEADER, HeaderValue::from_static("worker-task"));
    assert_eq!(declared_class(&headers).as_deref(), Some("worker-task"));
    assert_eq!(metrics_agent_for(&headers).as_deref(), Some("worker-task"));
}

#[test]
fn native_query_totals_cannot_identify_the_slow_request() {
    fn window(first_status: u16, second_status: u16) -> String {
        let metrics = AgentQueryMetrics::default();
        let client = crate::request_usage::NATIVE_MCP_CLIENT;
        for i in 0..MAX_AGENTS - 1 {
            metrics.observe(client, "/query", Some(&format!("reader{i}")), 200, 0.0);
        }
        metrics.observe(client, "/query", Some("first"), first_status, 8.0);
        metrics.observe(client, "/query", Some("second"), second_status, 2.0);
        metrics.observe(client, "/ask", Some("second"), 408, 20.0);
        let mut out = String::new();
        metrics.render(&mut out);
        out
    }

    let slow_timeout = window(408, 200);
    assert!(slow_timeout.contains(
        "quipu_http_agent_query_seconds_total{client=\"native-mcp\",agent=\"other\"} 10\n"
    ));
    assert!(slow_timeout.contains(
        "quipu_http_agent_query_outcomes_total{client=\"native-mcp\",agent=\"other\",outcome=\"timeout\"} 1\n"
    ));
    assert_eq!(slow_timeout, window(200, 408));
}
