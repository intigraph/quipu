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
fn ephemeral_agents_bucket_by_job_kind() {
    assert_eq!(normalize_agent(Some("eph-review-raptor-3")), "eph-review");
    assert_eq!(normalize_agent(Some("eph-task-compy-18")), "eph-task");
    assert_eq!(normalize_agent(Some("EPH-Review-X")), "eph-review");
    // Not `eph-<job>-<name>`: keep the declared label.
    assert_eq!(normalize_agent(Some("eph-review")), "eph-review");
    assert_eq!(normalize_agent(Some("eph--x")), "eph--x");
    assert_eq!(normalize_agent(Some("eph-review-")), "eph-review-");
    assert_eq!(normalize_agent(Some("ephemera-x-y")), "ephemera-x-y");
    assert_eq!(normalize_agent(Some("dearing")), "dearing");
}

#[test]
fn many_ephemeral_agents_do_not_exhaust_the_budget() {
    let m = AgentQueryMetrics::default();
    for i in 0..MAX_AGENTS * 4 {
        m.observe(
            "seeds",
            "/query",
            Some(&format!("eph-review-r{i}")),
            200,
            0.5,
        );
    }
    m.observe("seeds", "/query", Some("eph-task-t1"), 200, 0.5);
    m.observe("seeds", "/query", Some("tim"), 200, 0.5);
    let mut out = String::new();
    m.render(&mut out);
    assert!(out.contains(&format!(
        "quipu_http_agent_query_requests_total{{client=\"seeds\",agent=\"eph-review\"}} {}\n",
        MAX_AGENTS * 4
    )));
    assert!(out.contains(
        "quipu_http_agent_query_requests_total{client=\"seeds\",agent=\"eph-task\"} 1\n"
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
