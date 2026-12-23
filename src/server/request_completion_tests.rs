use super::*;
use std::future::Future;
use std::sync::Arc;

fn completion<'a>(
    metrics: &'a quipu::metrics::Metrics,
    counters: &'a Cancellations,
    logs: Arc<Mutex<Vec<String>>>,
) -> Completion<'a> {
    Completion {
        resolve: None,
        worker_report: None,
        episode: None,
        response_bytes: None,
        search: None,
        auth_phases: None,
        episode_timing: Default::default(),
        alloc: crate::query_usage::request_alloc::Registration::begin(
            7,
            "test-client",
            "unattributed",
            "/pending",
        ),
        id: 7,
        client: "test-client".into(),
        task: "unattributed".into(),
        method: "GET".into(),
        path: "/pending".into(),
        endpoint: "/pending".into(),
        declared_host: None,
        declared_agent: None,
        declared_agent_class: None,
        authenticated: None,
        command_context: super::super::request_command::CommandContext::default(),
        started: Instant::now(),
        metrics,
        cancellations: counters,
        emit: Box::new(move |log| logs.lock().unwrap().push(log)),
        finished: false,
    }
}

#[tokio::test]
async fn dropping_polled_pending_future_accounts_once() {
    let metrics = quipu::metrics::Metrics::default();
    let counters = Cancellations::default();
    let logs = Arc::new(Mutex::new(Vec::new()));
    let guard = completion(&metrics, &counters, logs.clone());
    let mut request = Box::pin(async move {
        let _guard = guard;
        std::future::pending::<()>().await;
    });
    std::future::poll_fn(|cx| {
        assert!(request.as_mut().poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    assert!(logs.lock().unwrap().is_empty());
    drop(request);
    let logs = logs.lock().unwrap();
    assert_eq!(logs.len(), 1);
    let event: serde_json::Value = serde_json::from_str(&logs[0]).unwrap();
    assert_eq!(event["event"], "request_complete");
    assert_eq!(event["request_id"], 7);
    assert_eq!(event["status"], 499);
    assert_eq!(event.get("response_bytes"), Some(&serde_json::Value::Null));
    assert_eq!(event["completion_outcome"], "cancelled");
    assert!(event["duration_ms"].is_u64());
    assert_eq!(event["auth_outcome"], "pending");
    assert!(event.get("result_size").is_none());
    let text = metrics.render(0, 0, 0, None);
    assert!(text.contains("quipu_http_requests_total{endpoint=\"/pending\",status=\"499\"} 1"));
    assert!(text.contains("quipu_http_request_duration_seconds_count{endpoint=\"/pending\"} 1"));
    assert!(text.contains("quipu_http_client_requests_total{client=\"test-client\",task=\"unattributed\",endpoint=\"/pending\",outcome=\"client_closed\"} 1"));
    assert_eq!(
        *counters
            .0
            .lock()
            .unwrap()
            .get(&("test-client".into(), "/pending".into()))
            .unwrap(),
        1
    );
}

#[test]
fn authenticated_open_read_logs_the_principal_over_declared_headers() {
    let metrics = quipu::metrics::Metrics::default();
    let counters = Cancellations::default();
    let logs = Arc::new(Mutex::new(Vec::new()));
    let mut guard = completion(&metrics, &counters, logs.clone());
    guard.declared_agent = Some("agent-adhoc".into());
    let mut response = axum::response::Response::new(axum::body::Body::empty());
    response
        .extensions_mut()
        .insert(quipu::request_usage::AuthOutcome::AuthenticatedNamed);
    response
        .extensions_mut()
        .insert(quipu::request_usage::AuthenticatedAttribution {
            principal: "urn:crew:alice".into(),
            credential_id: Some("alice-1".into()),
        });
    let _response = guard.finish_response(response);
    let logs = logs.lock().unwrap();
    let event: serde_json::Value = serde_json::from_str(&logs[0]).unwrap();
    assert_eq!(event["auth_outcome"], "authenticated_named");
    assert_eq!(event["attribution_source"], "authenticated_bearer");
    assert_eq!(event["principal"], "urn:crew:alice");
    assert_eq!(event["credential_id"], "alice-1");
    assert_eq!(event["agent"], "agent-adhoc");
    assert_eq!(event["declared_agent_mismatch"], true);
}

#[test]
fn completed_response_disarms_drop_and_retains_metadata() {
    let metrics = quipu::metrics::Metrics::default();
    let counters = Cancellations::default();
    let logs = Arc::new(Mutex::new(Vec::new()));
    let mut guard = completion(&metrics, &counters, logs.clone());
    let mut response = axum::response::Response::new(axum::body::Body::from("private π"));
    response
        .extensions_mut()
        .insert(quipu::request_usage::AuthOutcome::NotRequired);
    let _response = guard.finish_response(response);
    guard.finish(500, quipu::request_usage::AuthOutcome::Pending, None, false);
    drop(guard);
    let logs = logs.lock().unwrap();
    assert_eq!(logs.len(), 1);
    let event: serde_json::Value = serde_json::from_str(&logs[0]).unwrap();
    assert_eq!(event["status"], 200);
    assert_eq!(event["response_bytes"], 10);
    assert!(!logs[0].contains("private"));
    assert_eq!(event["completion_outcome"], "response");
    assert_eq!(event["auth_outcome"], "not_required");
    assert!(event.get("auth_phase_us").is_none());
    assert!(counters.0.lock().unwrap().is_empty());
    let text = metrics.render(0, 0, 0, None);
    assert!(text.contains("quipu_http_request_duration_seconds_count{endpoint=\"/pending\"} 1"));
    // Monitored /query outcomes are exported at zero before any such request.
    // Completing this /pending response must not count a dropped request.
    assert!(text.contains("quipu_http_requests_total{endpoint=\"/query\",status=\"499\"} 0"));
    assert!(!text.contains("quipu_http_requests_total{endpoint=\"/pending\",status=\"499\"}"));
    assert!(text.contains("quipu_http_requests_total{endpoint=\"/pending\",status=\"200\"} 1"));
}

#[test]
fn cancelled_auth_wait_keeps_partial_phase_on_the_same_single_terminal_event() {
    use crate::auth_phase::{Observation, Phase};
    let metrics = quipu::metrics::Metrics::default();
    let counters = Cancellations::default();
    let logs = Arc::new(Mutex::new(Vec::new()));
    let mut guard = completion(&metrics, &counters, logs.clone());
    let trace = Observation::default();
    trace.start(Phase::PreWait);
    guard.auth_phases = Some(trace);
    drop(guard);
    let logs = logs.lock().unwrap();
    assert_eq!(logs.len(), 1);
    let event: serde_json::Value = serde_json::from_str(&logs[0]).unwrap();
    assert_eq!(event["request_id"], 7);
    assert_eq!(event["status"], 499);
    assert_eq!(event["completion_outcome"], "cancelled");
    assert_eq!(event["auth_phase_started"], 4);
    assert_eq!(event["auth_phase_complete"], 0);
    assert!(event["auth_phase_us"][2].is_u64());
    assert!(event["auth_phase_us"][3].is_null());
}

#[test]
fn cancellation_cardinality_reserves_overflow_and_escapes_labels() {
    let counters = Cancellations::default();
    for i in 0..100 {
        counters.observe(&format!("client-{i}"), "/pending");
    }
    assert_eq!(counters.0.lock().unwrap().len(), 32);
    counters.observe("new-client", "/route/\"quoted\"");
    let mut text = String::new();
    counters.render(&mut text);
    assert!(text.contains("client=\"other\",endpoint=\"/pending\"} 69"));
    assert!(text.contains("endpoint=\"/route/\\\"quoted\\\"\""));
}

#[test]
fn response_and_cancellation_preserve_the_same_command_context() {
    for cancelled in [false, true] {
        let metrics = quipu::metrics::Metrics::default();
        let counters = Cancellations::default();
        let logs = Arc::new(Mutex::new(Vec::new()));
        let mut guard = completion(&metrics, &counters, logs.clone());
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-quipu-source", "st-stop_policy".parse().unwrap());
        headers.insert("x-quipu-operation", "list".parse().unwrap());
        guard.command_context =
            super::super::request_command::CommandContext::from_headers(&headers);
        if !cancelled {
            guard.finish(
                200,
                quipu::request_usage::AuthOutcome::NotRequired,
                None,
                false,
            );
        }
        drop(guard);
        let logs = logs.lock().unwrap();
        assert_eq!(logs.len(), 1);
        let event: serde_json::Value = serde_json::from_str(&logs[0]).unwrap();
        assert_eq!(event["declared_source"], "st-stop_policy");
        assert_eq!(event["declared_operation"], "list");
        assert_eq!(event["status"], if cancelled { 499 } else { 200 });
        assert_eq!(event["request_id"], 7);
        assert!(!metrics.render(0, 0, 0, None).contains("st-stop_policy"));
    }
}

#[test]
fn query_completion_counts_its_declared_operation_once_even_when_cancelled() {
    for cancelled in [false, true] {
        let metrics = quipu::metrics::Metrics::default();
        let counters = Cancellations::default();
        let logs = Arc::new(Mutex::new(Vec::new()));
        let mut guard = completion(&metrics, &counters, logs.clone());
        guard.endpoint = "/query".into();
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-quipu-operation", "change-follow".parse().unwrap());
        guard.command_context =
            super::super::request_command::CommandContext::from_headers(&headers);
        if !cancelled {
            guard.finish(
                200,
                quipu::request_usage::AuthOutcome::NotRequired,
                None,
                false,
            );
        }
        drop(guard);
        let text = metrics.render(0, 0, 0, None);
        assert!(text.contains(
            "quipu_http_operation_query_requests_total{client=\"test-client\",operation=\"change-follow\"} 1\n"
        ), "{text}");
        assert!(!text.contains("operation=\"unlabelled\""), "{text}");
    }
    // A completion with no declaration is counted, as `unlabelled`.
    let metrics = quipu::metrics::Metrics::default();
    let counters = Cancellations::default();
    let mut guard = completion(&metrics, &counters, Arc::new(Mutex::new(Vec::new())));
    guard.endpoint = "/query".into();
    drop(guard);
    assert!(metrics.render(0, 0, 0, None).contains(
        "quipu_http_operation_query_requests_total{client=\"test-client\",operation=\"unlabelled\"} 1\n"
    ));
}

#[test]
fn terminal_status_reaches_the_client_outcome_counter_once() {
    for (status, outcome) in [
        (101, "ok"),
        (202, "ok"),
        (401, "client_error"),
        (408, "timeout"),
        (499, "client_closed"),
        (503, "unavailable"),
        (500, "server_error"),
    ] {
        let metrics = quipu::metrics::Metrics::default();
        let counters = Cancellations::default();
        let logs = Arc::new(Mutex::new(Vec::new()));
        let mut guard = completion(&metrics, &counters, logs);
        guard.finish(
            status,
            quipu::request_usage::AuthOutcome::NotRequired,
            None,
            false,
        );
        guard.finish(
            200,
            quipu::request_usage::AuthOutcome::NotRequired,
            None,
            false,
        );
        drop(guard);
        let text = metrics.render(0, 0, 0, None);
        let lines: Vec<_> = text
            .lines()
            .filter(|l| l.starts_with("quipu_http_client_requests_total{"))
            .collect();
        assert_eq!(lines.len(), 6, "status {status}: {lines:?}");
        let lines: Vec<_> = lines.into_iter().filter(|l| l.ends_with(" 1")).collect();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains(&format!("outcome=\"{outcome}\"")));
        assert!(lines[0].ends_with(" 1"));
    }
}

#[test]
fn query_agent_outcome_preserves_actual_status_and_synthetic_cancellation_once() {
    for (status, expected) in [
        (Some(408), "timeout"),
        (Some(503), "unavailable"),
        (Some(200), "ok"),
        (None, "client_closed"),
    ] {
        let metrics = quipu::metrics::Metrics::default();
        let counters = Cancellations::default();
        let mut guard = completion(&metrics, &counters, Arc::new(Mutex::new(Vec::new())));
        guard.endpoint = "/query".into();
        guard.declared_agent = Some("Worker".into());
        if let Some(status) = status {
            guard.finish(
                status,
                quipu::request_usage::AuthOutcome::Pending,
                None,
                false,
            );
            guard.finish(500, quipu::request_usage::AuthOutcome::Pending, None, false);
        }
        drop(guard);
        let text = metrics.render(0, 0, 0, None);
        let outcomes: Vec<_> = text
            .lines()
            .filter(|line| line.starts_with("quipu_http_agent_query_outcomes_total{"))
            .collect();
        assert_eq!(outcomes.len(), 6);
        let nonzero: Vec<_> = outcomes
            .iter()
            .filter(|line| line.ends_with(" 1"))
            .collect();
        assert_eq!(nonzero.len(), 1);
        assert!(nonzero[0].contains(&format!("agent=\"worker\",outcome=\"{expected}\"")));
        assert!(text.contains(
            "quipu_http_agent_query_requests_total{client=\"test-client\",agent=\"worker\"} 1\n"
        ));
        assert!(text.contains("quipu_query_agent_deadline_interrupts_total{client=\"test-client\",agent=\"worker\"} 0\n"));
    }
}

#[test]
fn keyword_path_is_logged_only_on_search_including_cancellation() {
    use quipu::search_outcome::{
        Operation,
        observation::{Call, Surface},
    };
    let metrics = quipu::metrics::Metrics::default();
    let counters = Cancellations::default();
    let logs = Arc::new(Mutex::new(Vec::new()));
    for (endpoint, path, expected) in [
        ("/search", "fts_independent", Some("fts_independent")),
        ("/search", "caller text", Some("unobserved")),
        ("/query", "fts_shared", None),
    ] {
        let call = Call::new(Surface::Http, Operation::Search);
        call.receive_keyword_path(path);
        let mut guard = completion(&metrics, &counters, logs.clone());
        guard.endpoint = endpoint.into();
        guard.search = Some(call);
        if path == "caller text" {
            drop(guard);
        } else {
            guard.finish(
                200,
                quipu::request_usage::AuthOutcome::NotRequired,
                None,
                false,
            );
            drop(guard);
        }
        let line = logs.lock().unwrap().pop().unwrap();
        let log: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(log["keyword_path"].as_str(), expected);
        assert!(!line.contains("caller text"));
    }
}

#[test]
fn search_shard_histogram_reconciles_with_http_duration_across_outcomes() {
    use quipu::search_outcome::Operation;
    use quipu::search_outcome::observation::{Call, Surface, record_planned_shards};
    let metrics = quipu::metrics::Metrics::default();
    let counters = Cancellations::default();
    let logs = Arc::new(Mutex::new(Vec::new()));
    // success x3, partial success, refusal before planning, timeout, cancellation.
    let cases = [
        (Some(1), 200),
        (Some(2), 200),
        (Some(3), 200),
        (Some(2), 200),
        (None, 429),
        (Some(2), 408),
        (Some(7), 499),
    ];
    for (shards, status) in cases {
        let call = Call::new(Surface::Http, Operation::Search);
        if let Some(n) = shards {
            call.scope(|| record_planned_shards(n));
        }
        let mut guard = completion(&metrics, &counters, logs.clone());
        guard.endpoint = "/search".into();
        guard.search = Some(call);
        if status == 499 {
            drop(guard);
        } else {
            guard.finish(
                status,
                quipu::request_usage::AuthOutcome::NotRequired,
                None,
                false,
            );
        }
    }
    // A non-search route never feeds the search histogram.
    completion(&metrics, &counters, logs.clone()).finish(
        200,
        quipu::request_usage::AuthOutcome::NotRequired,
        None,
        false,
    );
    let text = metrics.render(0, 0, 0, None);
    let count = |series: &str| -> u64 {
        let line = text
            .lines()
            .find(|line| line.starts_with(series))
            .unwrap_or_else(|| panic!("missing {series}: {text}"));
        line.rsplit(' ').next().unwrap().parse().unwrap()
    };
    let name = "quipu_search_request_duration_seconds_count";
    let by_bucket =
        ["1", "2", "3+", "unknown"].map(|b| count(&format!("{name}{{shards=\"{b}\"}}")));
    assert_eq!(by_bucket, [1, 3, 2, 1]);
    let http = count("quipu_http_request_duration_seconds_count{endpoint=\"/search\"}");
    assert_eq!(by_bucket.iter().sum::<u64>(), http);
    assert_eq!(http, cases.len() as u64);
}

#[test]
fn episode_wait_cancelled_request_has_a_single_terminal_timeline() {
    let metrics = quipu::metrics::Metrics::default();
    let counters = Cancellations::default();
    let logs = Arc::new(Mutex::new(Vec::new()));
    let mut guard = completion(&metrics, &counters, logs.clone());
    guard.method = "POST".into();
    guard.endpoint = "/episode".into();
    guard.path = "/episode".into();
    guard.episode_timing = crate::request_middleware::episode_timing::Timeline::new(
        &guard.method,
        &guard.endpoint,
        guard.started,
    );
    drop(guard);
    let logs = logs.lock().unwrap();
    assert_eq!(logs.len(), 1);
    let event: serde_json::Value = serde_json::from_str(&logs[0]).unwrap();
    assert_eq!(event["request_id"], 7);
    assert_eq!(event["completion_outcome"], "cancelled");
    assert_eq!(event["episode_cancelled_in"], "request");
    assert!(event["episode_spans_us"]["request"].is_u64());
    assert_eq!(
        event["episode_wall_us"],
        event["episode_spans_us"]["request"]
    );
    assert_eq!(
        event["episode_wall_us"].as_u64().unwrap() / 1000,
        event["duration_ms"]
    );
}

#[tokio::test]
async fn episode_wait_cancellation_freezes_partial_span_before_worker_returns() {
    use crate::request_middleware::episode_timing::Timeline;
    let metrics = quipu::metrics::Metrics::default();
    let counters = Cancellations::default();
    let logs = Arc::new(Mutex::new(Vec::new()));
    let mut guard = completion(&metrics, &counters, logs.clone());
    guard.endpoint = "/episode".into();
    guard.method = "POST".into();
    guard.episode_timing = Timeline::new(&guard.method, &guard.endpoint, guard.started);
    let worker = guard.episode_timing.clone();
    let (ready, entered) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let handle = tokio::task::spawn_blocking(move || {
        worker.enter("lock_wait");
        ready.send(()).unwrap();
        wait.recv().unwrap();
        worker.enter("write");
        assert!(worker.finish_at(std::time::Instant::now()).is_none());
    });
    entered.await.unwrap();
    drop(guard);
    release.send(()).unwrap();
    handle.await.unwrap();
    let logs = logs.lock().unwrap();
    assert_eq!(logs.len(), 1);
    let event: serde_json::Value = serde_json::from_str(&logs[0]).unwrap();
    assert_eq!(event["episode_cancelled_in"], "lock_wait");
    assert!(event["episode_spans_us"]["lock_wait"].is_u64());
    assert!(event["episode_spans_us"].get("write").is_none());
}

#[test]
fn episode_phase_cancellation_stops_at_http_completion() {
    use quipu::episode_profile::{Request, waiting_for_writer, writer_window};
    let metrics = quipu::metrics::Metrics::default();
    let counters = Cancellations::default();
    let mut guard = completion(&metrics, &counters, Default::default());
    guard.endpoint = "/episode".into();
    let profile = Request::new(guard.started);
    guard.episode = Some(profile.clone());
    profile.writer(|| {
        waiting_for_writer();
        let _window = writer_window();
        drop(guard);
    });
    let rendered = metrics.render(0, 0, 0, None);
    let sum = |prefix: &str| -> f64 {
        rendered
            .lines()
            .filter(|l| l.starts_with(prefix))
            .map(|l| l.split_whitespace().nth(1).unwrap().parse::<f64>().unwrap())
            .sum()
    };
    assert_eq!(sum("quipu_episode_phase_seconds_count"), 26.);
    let http = sum("quipu_http_request_duration_seconds_sum");
    assert!(http > 0. && (sum("quipu_episode_phase_seconds_sum") - http).abs() < 1e-9);
}

#[test]
fn resolve_profile_cancelled_once() {
    let metrics = quipu::metrics::Metrics::default();
    let counters = Cancellations::default();
    let logs = Arc::new(Mutex::new(Vec::new()));
    let mut guard = completion(&metrics, &counters, logs.clone());
    guard.endpoint = "/resolve".into();
    guard.resolve = Some(crate::resolve_profile::Call::new(guard.started, false));
    drop(guard);
    let logs = logs.lock().unwrap();
    assert_eq!(logs.len(), 1);
    let log: serde_json::Value = serde_json::from_str(&logs[0]).unwrap();
    assert!(log["resolve"]["total_ns"].is_u64());
}

/// The request's worker allocation reaches `request_complete`, and a request
/// whose work never reached a worker reports null rather than zero.
#[test]
fn request_complete_carries_the_worker_allocation() {
    use crate::query_usage::request_alloc::Span;
    let metrics = quipu::metrics::Metrics::default();
    let counters = Cancellations::default();
    let logs = Arc::new(Mutex::new(Vec::new()));
    let mut idle = completion(&metrics, &counters, logs.clone());
    idle.finish(200, quipu::request_usage::AuthOutcome::Pending, None, false);
    let mut worked = completion(&metrics, &counters, logs.clone());
    let slot = futures::executor::block_on(
        worked
            .alloc
            .scope(async { crate::query_usage::request_alloc::current() }),
    );
    std::thread::spawn(move || {
        let _span = Span::begin(slot);
        let buffer = std::hint::black_box(vec![1_u8; 4 << 20]);
        drop(buffer);
    })
    .join()
    .unwrap();
    worked.finish(200, quipu::request_usage::AuthOutcome::Pending, None, false);
    let logs = logs.lock().unwrap();
    let idle: serde_json::Value = serde_json::from_str(&logs[0]).unwrap();
    let worked: serde_json::Value = serde_json::from_str(&logs[1]).unwrap();
    assert!(idle["request_alloc_bytes"].is_null(), "{idle}");
    assert!(idle["request_peak_alloc_bytes"].is_null(), "{idle}");
    assert!(
        worked["request_alloc_bytes"].as_u64().unwrap() >= 4 << 20,
        "{worked}"
    );
    assert!(
        worked["request_peak_alloc_bytes"].as_u64().unwrap() >= 4 << 20,
        "{worked}"
    );
}

#[test]
fn write_agent_requests_count_write_routes_by_agent_class_once() {
    let metrics = quipu::metrics::Metrics::default();
    let counters = Cancellations::default();
    for endpoint in ["/episode", "/knot", "/update", "/query", "/graphs"] {
        for (agent, class) in [
            (Some("worker-x7"), Some("Worker")),
            (Some("Alpha"), None),
            (None, None),
        ] {
            let mut request = completion(&metrics, &counters, Arc::default());
            request.endpoint = endpoint.into();
            request.client = "seeds".into();
            request.declared_agent = agent.map(str::to_owned);
            request.declared_agent_class = class.map(str::to_owned);
            if agent.is_some() {
                request.finish(
                    200,
                    quipu::request_usage::AuthOutcome::NotRequired,
                    None,
                    false,
                );
            } // Otherwise drop the request to cover terminal 499 accounting.
        }
    }
    let text = metrics.render(0, 0, 0, None);
    let lines: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with("quipu_http_agent_write_requests_total{"))
        .collect();
    assert_eq!(lines.len(), 9, "{lines:?}");
    for endpoint in ["/episode", "/knot", "/update"] {
        for agent in ["worker", "alpha", "undeclared"] {
            let expected = format!(
                "quipu_http_agent_write_requests_total{{client=\"seeds\",agent=\"{agent}\",endpoint=\"{endpoint}\"}} 1"
            );
            assert!(lines.contains(&expected.as_str()), "{lines:?}");
        }
    }
}

#[test]
fn neighborhood_duration_uses_http_buckets_without_a_shard_sample() {
    use quipu::search_outcome::Operation;
    use quipu::search_outcome::observation::{Call, Surface, record_neighborhood};
    let metrics = quipu::metrics::Metrics::default();
    let counters = Cancellations::default();
    let call = Call::new(Surface::Http, Operation::Search);
    call.scope(record_neighborhood);
    let mut guard = completion(&metrics, &counters, Arc::new(Mutex::new(Vec::new())));
    guard.endpoint = "/search".into();
    guard.search = Some(call);
    guard.finish(
        200,
        quipu::request_usage::AuthOutcome::NotRequired,
        None,
        false,
    );
    let text = metrics.render(0, 0, 0, None);
    let buckets = |prefix: &str| {
        text.lines()
            .filter_map(|l| l.strip_prefix(prefix))
            .collect::<Vec<_>>()
    };
    let endpoint = buckets("quipu_http_request_duration_seconds_bucket{endpoint=\"/search\",");
    assert!(!endpoint.is_empty());
    assert_eq!(
        endpoint,
        buckets("quipu_neighborhood_request_duration_seconds_bucket{scope=\"strict\",")
    );
    let shards = buckets("quipu_search_request_duration_seconds_count{");
    assert_eq!(shards.len(), 4);
    assert!(shards.iter().all(|s| s.ends_with(" 0")));
}
