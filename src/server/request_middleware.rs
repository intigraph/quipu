//! Cross-cutting HTTP request middleware.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "request_completion.rs"]
mod request_completion;

#[path = "request_sizes.rs"]
mod request_sizes;

#[path = "request_command.rs"]
mod request_command;

static REQUEST_STARTS: AtomicU64 = AtomicU64::new(0);

tokio::task_local! {
    pub(crate) static EPISODE: quipu::episode_profile::Request;
    static REQUEST_ID: u64;
}

#[derive(Clone)]
pub(super) struct StoreWorkContext {
    pub lane: quipu::metrics::inflight::Lane,
    pub registry: std::sync::Arc<quipu::metrics::inflight::Registry>,
}

tokio::task_local! {
    static STORE_WORK: StoreWorkContext;
}

pub(super) fn request_store_work() -> Option<StoreWorkContext> {
    STORE_WORK.try_with(Clone::clone).ok()
}

pub(super) fn request_id() -> Option<u64> {
    REQUEST_ID.try_with(|id| *id).ok()
}

/// Install the deployment's generic cap on distinct declared labels (aegis-z29i).
pub(super) fn init_declared_label_cap(config: &quipu::config::ServerConfig) {
    request_command::init(config);
}

/// The same finite, duplicate-refusing declaration used by completion logs.
/// This is cooperative scheduling metadata, never an authorization result.
pub(super) fn declared_operation(headers: &axum::http::HeaderMap) -> Option<String> {
    request_command::CommandContext::from_headers(headers)
        .operation()
        .map(str::to_owned)
}

/// Arrivals include pending/cancelled requests and the metrics scrape itself.
/// Completion counters cannot distinguish low traffic from stalled handlers.
pub(crate) fn render_request_starts(out: &mut String) {
    out.push_str(
        "# HELP quipu_http_requests_started_total HTTP requests received, including pending and cancelled requests.\n\
         # TYPE quipu_http_requests_started_total counter\n",
    );
    let _ = writeln!(
        out,
        "quipu_http_requests_started_total {}",
        REQUEST_STARTS.load(Ordering::Relaxed)
    );
    request_completion::cancellations().render(out);
    quipu::metrics::inflight::http().render(out, false);
    quipu::metrics::inflight::store().render(out, true);
}

tokio::task_local! {
    /// The write code path of this request (aegis-gwkd76), from its route.
    static REQUEST_WRITE_KIND: Option<quipu::write_kind::WriteKind>;
}

/// The request's write kind, to carry across a `spawn_blocking` hop.
pub(crate) fn request_write_kind() -> Option<quipu::write_kind::WriteKind> {
    REQUEST_WRITE_KIND.try_with(|k| *k).ok().flatten()
}

tokio::task_local! {
    /// The declared write provenance of this request (aegis-7zp4rc), set on
    /// write routes only.
    static REQUEST_WRITE_PROVENANCE: Option<std::sync::Arc<quipu::write_provenance::RequestProvenance>>;
}

/// The request's write provenance, to carry across a `spawn_blocking` hop.
pub(crate) fn request_write_provenance()
-> Option<std::sync::Arc<quipu::write_provenance::RequestProvenance>> {
    REQUEST_WRITE_PROVENANCE
        .try_with(Clone::clone)
        .ok()
        .flatten()
}

/// Run `fut` with this request's write provenance credited with a VERIFIED
/// attestation identity (aegis-7zp4rc.2). Call only after the attestation has
/// verified. A request with no write provenance (not a write route) is left as
/// it is.
pub(crate) async fn with_verified_write_identity<F: std::future::Future>(fut: F) -> F::Output {
    let credited =
        request_write_provenance().map(|p| std::sync::Arc::new(p.with_verified_identity()));
    REQUEST_WRITE_PROVENANCE.scope(credited, fut).await
}

/// Classify the request's provenance headers, for a write route only.
fn write_provenance_of(
    headers: &axum::http::HeaderMap,
    client: &str,
    endpoint: &str,
) -> Option<std::sync::Arc<quipu::write_provenance::RequestProvenance>> {
    quipu::write_kind::WriteKind::for_route(endpoint)?;
    let value = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    Some(std::sync::Arc::new(
        quipu::write_provenance::RequestProvenance::classify(
            client,
            endpoint,
            [
                value("x-quipu-agent"),
                value("x-quipu-harness"),
                value("x-quipu-host"),
                value("x-quipu-session"),
                value("x-quipu-model"),
            ],
        ),
    ))
}

pub(crate) async fn log_request(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    log_request_with_sequence(req, next, &REQUEST_STARTS).await
}

async fn log_request_with_sequence(
    req: axum::extract::Request,
    next: axum::middleware::Next,
    sequence: &AtomicU64,
) -> axum::response::Response {
    log_request_tracked(
        req,
        next,
        sequence,
        quipu::metrics::inflight::http().clone(),
    )
    .await
}

async fn log_request_tracked(
    req: axum::extract::Request,
    next: axum::middleware::Next,
    sequence: &AtomicU64,
    registry: std::sync::Arc<quipu::metrics::inflight::Registry>,
) -> axum::response::Response {
    log_request_tracked_stores(
        req,
        next,
        sequence,
        registry,
        quipu::metrics::inflight::store().clone(),
    )
    .await
}

async fn log_request_tracked_stores(
    req: axum::extract::Request,
    next: axum::middleware::Next,
    sequence: &AtomicU64,
    registry: std::sync::Arc<quipu::metrics::inflight::Registry>,
    store_registry: std::sync::Arc<quipu::metrics::inflight::Registry>,
) -> axum::response::Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    // Use the route template, not the raw path, to bound metric cardinality.
    let endpoint = req
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map_or_else(|| "unmatched".to_string(), |m| m.as_str().to_string());
    let surface = req
        .extensions()
        .get::<super::search_observation::Surface>()
        .copied()
        .unwrap_or(super::search_observation::Surface::Http);
    let search = req
        .extensions()
        .get::<std::sync::Arc<super::search_observation::Call>>()
        .cloned()
        .or_else(|| super::search_observation::start(&endpoint, surface));
    if let Some(call) = &search {
        let header = |name| {
            req.headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
        };
        call.declare(&[
            ("agent", header("x-quipu-agent")),
            ("session", header("x-quipu-session")),
            ("harness", header("x-quipu-harness")),
            ("host", header("x-quipu-host")),
            ("model", header("x-quipu-model")),
            ("task", header("x-quipu-task")),
            ("client", header("x-quipu-client")),
            ("purpose", header("x-quipu-purpose")),
        ]);
    }
    let lane = if quipu::http_auth::is_write_request(&endpoint, method.as_str()) {
        quipu::metrics::inflight::Lane::Write
    } else if quipu::http_auth::READ_ENDPOINTS.contains(&endpoint.as_str()) {
        quipu::metrics::inflight::Lane::Read
    } else {
        quipu::metrics::inflight::Lane::Other
    };
    let _inflight = registry.start(lane, quipu::metrics::inflight::Phase::Active);
    let client = quipu::metrics::normalize_client(
        req.headers()
            .get("x-quipu-client")
            .and_then(|v| v.to_str().ok()),
        req.headers()
            .get(axum::http::header::USER_AGENT)
            .and_then(|v| v.to_str().ok()),
    );
    let task = quipu::metrics::normalize_task(
        req.headers()
            .get("x-quipu-task")
            .and_then(|v| v.to_str().ok()),
    );
    // Log before dispatch so a request that never completes is still visible.
    let id = sequence.fetch_add(1, Ordering::Relaxed);
    let declared_host = req
        .headers()
        .get("x-quipu-host")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let declared_agent = req
        .headers()
        .get("x-quipu-agent")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let declared_agent_class = req
        .headers()
        .get(quipu::metrics::agents::AGENT_CLASS_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let command_context = request_command::CommandContext::from_headers(req.headers());
    let peer = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|info| info.0);
    let provenance = write_provenance_of(req.headers(), &client, &endpoint);
    let attributed = |log| {
        quipu::request_usage::with_request_context(
            quipu::request_usage::with_declared_attribution(
                log,
                declared_host.as_deref(),
                declared_agent.as_deref(),
            ),
            peer,
            provenance.as_deref(),
        )
    };
    eprintln!(
        "{}",
        request_sizes::start(
            req.headers(),
            command_context.annotate(attributed(quipu::request_usage::structured_request_log(
                "request_start",
                id,
                &client,
                &task,
                method.as_str(),
                &path,
                &endpoint,
                None,
                None,
                quipu::request_usage::AuthOutcome::Pending,
                None,
            )))
        )
    );
    let completion_provenance = provenance.clone();
    let auth_phases = super::auth_phase::Observation::for_request(
        method.as_str(),
        &endpoint,
        req.headers()
            .contains_key(super::auth::write_attest::HEADER),
    );
    let mut req = req;
    if let Some(observation) = &auth_phases {
        req.extensions_mut().insert(observation.clone());
    }
    let started = std::time::Instant::now();
    let mut completion = request_completion::Completion {
        episode: (endpoint == "/episode").then(|| quipu::episode_profile::Request::new(started)),
        response_bytes: None,
        search: search.clone(),
        auth_phases,
        alloc: request_completion::Alloc::begin(id, &client, &task, &endpoint),
        id,
        client: client.clone(),
        task,
        method: method.to_string(),
        path,
        endpoint: endpoint.clone(),
        declared_host,
        declared_agent,
        declared_agent_class,
        authenticated: None,
        command_context,
        started,
        metrics: quipu::metrics::metrics(),
        cancellations: request_completion::cancellations(),
        emit: Box::new(move |log| {
            eprintln!(
                "{}",
                super::query_usage::with_process_id(quipu::request_usage::with_request_context(
                    log,
                    peer,
                    completion_provenance.as_deref()
                ))
            );
        }),
        finished: false,
    };
    let dispatch = STORE_WORK.scope(
        StoreWorkContext {
            lane,
            registry: store_registry,
        },
        REQUEST_WRITE_KIND.scope(
            quipu::write_kind::WriteKind::for_route(&endpoint),
            REQUEST_ID.scope(
                id,
                super::search_observation::REQUEST.scope(
                    search,
                    REQUEST_WRITE_PROVENANCE
                        .scope(provenance.clone(), super::admission::shed::run(next, req)),
                ),
            ),
        ),
    );
    let dispatch = completion.alloc.scope(dispatch);
    let resp = match &completion.episode {
        Some(profile) => EPISODE.scope(profile.clone(), dispatch).await,
        None => dispatch.await,
    };
    let resp = super::knot_refusal::annotate(&endpoint, resp, id).await;
    completion.finish_response(resp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tower::ServiceExt;

    #[tokio::test]
    async fn server_request_identity_is_task_local_across_overlapping_requests() {
        let sequence = Arc::new(AtomicU64::new(0));
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let handler_barrier = barrier.clone();
        let app = axum::Router::new()
            .route(
                "/identity",
                axum::routing::get(move || {
                    let barrier = handler_barrier.clone();
                    async move {
                        barrier.wait().await;
                        request_id().unwrap().to_string()
                    }
                }),
            )
            .layer(axum::middleware::from_fn(move |req, next| {
                let sequence = sequence.clone();
                async move { log_request_with_sequence(req, next, &sequence).await }
            }));
        let request = || {
            axum::http::Request::builder()
                .uri("/identity")
                .body(axum::body::Body::empty())
                .unwrap()
        };
        let (a, b) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            tokio::join!(app.clone().oneshot(request()), app.oneshot(request()))
        })
        .await
        .unwrap();
        let mut ids = Vec::new();
        for response in [a.unwrap(), b.unwrap()] {
            let bytes = axum::body::to_bytes(response.into_body(), 64)
                .await
                .unwrap();
            ids.push(std::str::from_utf8(&bytes).unwrap().parse::<u64>().unwrap());
        }
        ids.sort();
        assert_eq!(ids, [0, 1]);
        assert_eq!(request_id(), None);
    }

    #[tokio::test]
    async fn arrivals_count_before_completion_and_survive_cancellation() {
        let sequence = Arc::new(AtomicU64::new(0));
        let entered = Arc::new(tokio::sync::Notify::new());
        let handler_entered = entered.clone();
        let middleware_sequence = sequence.clone();
        let app = axum::Router::new()
            .route(
                "/pending",
                axum::routing::get(move || async move {
                    handler_entered.notify_one();
                    std::future::pending::<()>().await;
                    "never returned"
                }),
            )
            .route("/done", axum::routing::get(|| async { "done" }))
            .layer(axum::middleware::from_fn(move |req, next| {
                let sequence = middleware_sequence.clone();
                async move { log_request_with_sequence(req, next, &sequence).await }
            }));
        assert_eq!(sequence.load(Ordering::Relaxed), 0);
        let pending = tokio::spawn(
            app.clone().oneshot(
                axum::http::Request::builder()
                    .uri("/pending")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            ),
        );
        tokio::time::timeout(std::time::Duration::from_secs(2), entered.notified())
            .await
            .expect("handler was entered");
        assert_eq!(sequence.load(Ordering::Relaxed), 1);
        pending.abort();
        assert!(pending.await.unwrap_err().is_cancelled());
        assert_eq!(sequence.load(Ordering::Relaxed), 1);
        let mut cancelled = String::new();
        request_completion::cancellations().render(&mut cancelled);
        assert!(cancelled.contains(
            "quipu_http_requests_cancelled_total{client=\"unattributed\",endpoint=\"/pending\"} 1"
        ));
        let metrics = quipu::metrics::metrics().render(0, 0, 0, None);
        assert!(
            metrics.contains("quipu_http_requests_total{endpoint=\"/pending\",status=\"499\"} 1")
        );
        app.oneshot(
            axum::http::Request::builder()
                .uri("/done")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(sequence.load(Ordering::Relaxed), 2);
        let mut cancelled = String::new();
        request_completion::cancellations().render(&mut cancelled);
        assert!(!cancelled.contains("endpoint=\"/done\""));
    }

    /// aegis-7zp4rc: a write route's provenance headers are classified in the
    /// middleware and survive the `blocking` hop to the thread that commits; a
    /// read route carries none.
    #[tokio::test]
    async fn write_provenance_reaches_the_blocking_thread_on_write_routes_only() {
        async fn seen() -> String {
            super::super::base::blocking(|| {
                Ok(quipu::write_provenance::current().map_or_else(
                    || "none".to_string(),
                    |p| format!("{}|{}|{}", p.client, p.endpoint, p.completeness.as_str()),
                ))
            })
            .await
            .map_err(|_| ())
            .unwrap()
        }
        let app = axum::Router::new()
            .route("/knot", axum::routing::post(seen))
            .route("/query", axum::routing::post(seen))
            .layer(axum::middleware::from_fn(log_request));
        let call = |uri: &'static str, headers: &[(&'static str, &'static str)]| {
            let mut req = axum::http::Request::builder().method("POST").uri(uri);
            for (k, v) in headers {
                req = req.header(*k, *v);
            }
            app.clone()
                .oneshot(req.body(axum::body::Body::empty()).unwrap())
        };
        let body = |r: axum::response::Response| async move {
            String::from_utf8(
                axum::body::to_bytes(r.into_body(), 1 << 16)
                    .await
                    .unwrap()
                    .to_vec(),
            )
            .unwrap()
        };
        let named = [
            ("x-quipu-client", "camayoc-ingress"),
            ("x-quipu-agent", "camayoc"),
            ("x-quipu-harness", "cron"),
            ("x-quipu-host", "host-a"),
        ];
        assert_eq!(
            body(call("/knot", &named).await.unwrap()).await,
            "camayoc-ingress|/knot|complete"
        );
        assert_eq!(
            body(
                call("/knot", &[("x-quipu-client", "camayoc-ingress")])
                    .await
                    .unwrap()
            )
            .await,
            "camayoc-ingress|/knot|absent"
        );
        assert_eq!(body(call("/query", &named).await.unwrap()).await, "none");
    }

    /// aegis-ufw: a completed `/query` is counted by its DECLARED agent; a
    /// missing agent is `undeclared`; other routes do not enter this counter.
    #[tokio::test]
    async fn query_completions_are_counted_by_declared_agent() {
        async fn ok() -> &'static str {
            "ok"
        }
        let app = axum::Router::new()
            .route("/query", axum::routing::post(ok))
            .route("/knot", axum::routing::post(ok))
            .layer(axum::middleware::from_fn(log_request));
        let send = |uri: &'static str, agent: Option<&'static str>| {
            let mut req = axum::http::Request::builder()
                .method("POST")
                .uri(uri)
                .header("x-quipu-client", "ufw-agent-probe");
            if let Some(agent) = agent {
                req = req.header("x-quipu-agent", agent);
            }
            app.clone()
                .oneshot(req.body(axum::body::Body::empty()).unwrap())
        };
        let classed = axum::http::Request::builder()
            .method("POST")
            .uri("/query")
            .header("x-quipu-client", "ufw-agent-probe")
            .header("x-quipu-agent", "worker-review-x7")
            .header(quipu::metrics::agents::AGENT_CLASS_HEADER, "worker-review")
            .body(axum::body::Body::empty())
            .unwrap();
        app.clone().oneshot(classed).await.unwrap();
        send("/query", Some("Tim")).await.unwrap();
        send("/query", Some("tim")).await.unwrap();
        send("/query", None).await.unwrap();
        send("/knot", Some("tim")).await.unwrap();
        let metrics = quipu::metrics::metrics().render(0, 0, 0, None);
        assert!(metrics.contains(
            "quipu_http_agent_query_requests_total{client=\"ufw-agent-probe\",agent=\"tim\"} 2\n"
        ), "{metrics}");
        assert!(metrics.contains(
            "quipu_http_agent_query_requests_total{client=\"ufw-agent-probe\",agent=\"undeclared\"} 1\n"
        ));
        assert!(metrics.contains(
            "quipu_http_agent_query_requests_total{client=\"ufw-agent-probe\",agent=\"worker-review\"} 1\n"
        ), "{metrics}");
        assert!(!metrics.contains("agent=\"worker-review-x7\""), "{metrics}");
    }
}

#[cfg(test)]
#[path = "request_inflight_tests.rs"]
mod inflight_tests;

#[cfg(test)]
#[path = "request_generic_inflight_tests.rs"]
mod generic_inflight_tests;
