//! Opt-in local workers. Never retry a request or fall back to the writer.
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderName, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use quipu::{
    config::{QuipuConfig, VectorBackend},
    memory_budget::MemoryAllocation,
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    io::Read,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::Semaphore;

const KEY: &str = "QUIPU_READ_WORKER_KEY";
const PARENT: &str = "QUIPU_READ_WORKER_PARENT";
const HEADER: &str = "x-quipu-read-worker-key";
const KEYWORD: &str = "x-quipu-read-worker-keyword";
const SHARDS: &str = "x-quipu-read-worker-shards";
const PID: &str = "x-quipu-read-worker-pid";
const PEER: &str = "x-quipu-read-worker-peer";

pub(crate) fn is_worker() -> bool {
    std::env::var_os(KEY).is_some()
}

pub(crate) fn validate(config: &QuipuConfig, args: &[String]) -> Result<(), String> {
    if config.server.read_processes == 0 {
        return Ok(());
    }
    if !cfg!(target_os = "linux") {
        return Err("reader processes currently require Linux parent-lifetime tracking".into());
    }
    if (!config.attachments.is_empty() || !config.graph_stores.is_empty())
        || !matches!(config.vector.backend, VectorBackend::Sqlite)
        || !config.federation.remotes.is_empty()
    {
        return Err("reader processes require local SQLite with no attachments or federation; refusing to drop providers".into());
    }
    if args.iter().any(|a| a == "--mcp-stdio") || config.store_path.to_str() == Some(":memory:") {
        return Err("reader processes require an on-disk store and an HTTP listener".into());
    }
    if config.server.reserve_point_reads {
        return Err("reader processes do not support reserve_point_reads".into());
    }
    if is_worker() {
        if config.server.replica.is_none() || std::env::var(PARENT).is_err() {
            return Err("incomplete reader worker identity".into());
        }
    } else if config.server.replica.is_some() || config.server.read_only {
        return Err("configure reader processes on the primary, not on an external replica/read_only server".into());
    }
    let bind: std::net::SocketAddr = config
        .server
        .bind
        .parse()
        .map_err(|_| "bind must be a numeric TCP address")?;
    if bind.port() == 0 {
        return Err("reader processes require a fixed primary port".into());
    }
    let end = u32::from(config.server.read_process_base_port) + config.server.read_processes as u32;
    if config.server.read_process_base_port == 0 || end > 65_536 {
        return Err("reader port range invalid".into());
    }
    if !is_worker()
        && (u32::from(config.server.read_process_base_port)..end).contains(&u32::from(bind.port()))
    {
        return Err("reader port range overlaps the primary listener".into());
    }
    Ok(())
}

fn parent_identity(pid: u32) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    if matches!(
        stat.rsplit_once(')')?.1.split_whitespace().next()?,
        "Z" | "X"
    ) {
        return None;
    }
    // Fields after comm begin at field3; starttime is field22. comm may contain spaces/parentheses.
    let start = stat.rsplit_once(')')?.1.split_whitespace().nth(19)?;
    Some(format!("{pid}:{start}"))
}

struct Worker {
    url: String,
    pid: u32,
    identity: String,
    available: Arc<Semaphore>,
    heavy_available: Arc<Semaphore>,
}

fn worker_input(address: &str) -> Result<Stdio, String> {
    #[cfg(target_os = "linux")]
    {
        let listener = std::net::TcpListener::bind(address).map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        Ok(Stdio::from(std::os::fd::OwnedFd::from(listener)))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = address;
        Err("reader processes require Linux".into())
    }
}
struct Routing {
    configured: usize,
    workers: Vec<Worker>,
    key: String,
    next: AtomicUsize,
    timeout: Duration,
    response_limit: usize,
    heavy_permits: usize,
    /// The deployment's configured heavy operation labels.
    heavy_operations: Vec<String>,
}

#[path = "process_pool_routing.rs"]
mod scheduling;
use scheduling::hop_header;

pub(crate) struct ProcessPool {
    children: Vec<Child>,
    routing: Option<Arc<Routing>>,
    internal_worker: bool,
}
#[path = "process_pool_auth.rs"]
mod auth_config;
#[path = "process_pool_signed_handoff.rs"]
pub(crate) mod signed_handoff;

impl Drop for ProcessPool {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// A pool with no workers: every request is served in-process.
#[cfg(test)]
pub(crate) fn in_process() -> ProcessPool {
    ProcessPool {
        children: Vec::new(),
        routing: None,
        internal_worker: false,
    }
}

#[path = "process_pool/startup.rs"]
mod startup;
pub(crate) use startup::start;

/// Only bounded data routes. Streams, exports, health/metrics and writes remain primary.
fn routed(path: &str, method: &str) -> bool {
    if !matches!(method, "GET" | "POST" | "HEAD")
        || quipu::http_auth::is_write_request(path, method)
    {
        return false;
    }
    matches!(
        path,
        "/query"
            | "/search"
            | "/search_query"
            | "/unified_search"
            | "/hybrid_search"
            | "/search_nodes"
            | "/search_facts"
            | "/search/nodes"
            | "/ask"
            | "/resolve"
            | "/graphs"
            | "/entity"
            | "/fragments"
            | "/reconcile"
    )
}
fn unavailable(message: &'static str) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(serde_json::json!({"error":message,"reason":"read_process_unavailable"})),
    )
        .into_response()
}

pub(crate) fn route<S: Clone + Send + Sync + 'static>(
    app: Router<S>,
    pool: &ProcessPool,
) -> Router<S> {
    if let Some(routing) = &pool.routing {
        app.layer(middleware::from_fn_with_state(routing.clone(), proxy))
    } else {
        app
    }
}

pub(crate) fn protect_worker(app: Router) -> Router {
    if is_worker() {
        app.layer(middleware::from_fn(signed_handoff::worker_guard))
    } else {
        app
    }
}

async fn proxy(State(routing): State<Arc<Routing>>, req: Request, next: Next) -> Response {
    if req.uri().path() == "/health" {
        let alive = routing
            .workers
            .iter()
            .filter(|worker| {
                parent_identity(worker.pid).as_deref() == Some(worker.identity.as_str())
            })
            .count();
        if alive != routing.configured {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                axum::Json(serde_json::json!({
                    "status": "degraded", "reason": "read_process_unavailable",
                    "read_processes": routing.configured, "read_processes_alive": alive
                })),
            )
                .into_response();
        }
        let mut response = next.run(req).await;
        response.headers_mut().insert(
            "x-quipu-read-processes-alive",
            HeaderValue::from_str(&alive.to_string()).expect("numeric count"),
        );
        return response;
    }
    if req
        .extensions()
        .get::<super::protection::SplitAsk>()
        .is_some()
        || !routed(req.uri().path(), req.method().as_str())
    {
        return next.run(req).await;
    }
    use crate::resolve_profile::{self, Phase};
    let profile = resolve_profile::current();
    if let Some(call) = &profile {
        call.phase(Phase::Routing);
    }
    let Ok(handoff) = signed_handoff::for_forward(&req) else {
        return unavailable("signed reader identity was not admitted");
    };
    let operation = super::request_middleware::declared_operation(req.headers());
    let selected = routing.select(routing.heavy(req.uri().path(), operation.as_deref()));
    let Some((worker, permit)) = selected else {
        // aegis-69x: busy is load, not a fault. With read shedding armed it is
        // a 429 + Retry-After the caller can act on; transport, identity and
        // response-budget failures below stay 503.
        if super::admission::shed::policy().is_some() {
            let priority = super::admission::shed::ReadPriority::from_headers(req.headers());
            return super::base::AppError::from(super::admission::shed::shed(
                super::admission::shed::ShedReason::WorkersBusy,
                priority,
                std::time::Duration::ZERO,
                routing.configured,
            ))
            .into_response();
        }
        return unavailable("all read processes are busy");
    };
    let url = format!(
        "{}{}",
        worker.url,
        req.uri().path_and_query().map_or("/", |p| p.as_str())
    );
    let search = (req.uri().path() == "/search")
        .then(super::search_observation::current)
        .flatten();
    let worker_pid = worker.pid;
    let expected_pid = worker_pid.to_string();
    let peer = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|info| info.0.to_string());
    let (parts, body) = req.into_parts();
    let Ok(body) = to_bytes(body, 4 * 1024 * 1024).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let transport = profile.clone();
    let result = match tokio::task::spawn_blocking(move || {
        let _permit = permit; // Client cancellation cannot free a still-running worker slot.
        let client = ureq::AgentBuilder::new()
            .timeout(routing.timeout)
            .redirects(0)
            .build();
        let mut request = client.request(parts.method.as_str(), &url);
        for (name, value) in &parts.headers {
            if !hop_header(name.as_str())
                && name.as_str() != HEADER
                && name.as_str() != signed_handoff::HEADER
                && name.as_str() != PEER
                && name.as_str() != "x-quipu-operation"
                && name.as_str() != "accept-encoding"
                && let Ok(value) = value.to_str()
            {
                request = request.set(name.as_str(), value);
            }
        }
        request = request
            .set(HEADER, &routing.key)
            .set("accept-encoding", "identity");
        // Preserve the finite parser's UNKNOWN result. Repeated ureq::set calls
        // otherwise collapse duplicate declarations into a valid last value.
        if let Some(operation) = operation {
            request = request.set("x-quipu-operation", &operation);
        }
        if let Some(handoff) = handoff {
            request = request.set(signed_handoff::HEADER, &handoff);
        }
        if let Some(peer) = peer {
            request = request.set(PEER, &peer);
        }
        if let Some(call) = &transport {
            call.phase(Phase::Ipc);
        }
        let (Ok(response) | Err(ureq::Error::Status(_, response))) = request.send_bytes(&body)
        else {
            return unavailable("reader transport failed; request was not retried");
        };
        if response.header(PID) != Some(expected_pid.as_str()) {
            return unavailable("reader identity changed");
        }
        if let Some(snapshot) = response.header(crate::handle::resolution_cache::HEADER) {
            crate::handle::resolution_cache::receive(worker_pid, snapshot);
        }
        if let Some(call) = &search
            && let Some(path) = response.header(KEYWORD)
        {
            call.receive_keyword_path(path);
        }
        // Only the selected worker can supply a plan. Keep the primary's
        // original start time and single terminal observation, even on errors.
        if let Some(call) = &search
            && response.header(SHARDS) == Some("strict")
        {
            call.scope(quipu::search_outcome::observation::record_neighborhood);
        } else if let Some(call) = search
            && let Some(count) = response
                .header(SHARDS)
                .and_then(|s| s.parse::<usize>().ok())
        {
            call.scope(|| quipu::search_outcome::observation::record_planned_shards(count));
        }
        let timing = response.header(resolve_profile::HEADER).map(str::to_owned);
        let status = response.status();
        let mut headers = axum::http::HeaderMap::new();
        for name in response.headers_names() {
            if !hop_header(&name)
                && name != HEADER
                && name != signed_handoff::HEADER
                && let (Ok(name), Some(value)) = (
                    HeaderName::from_bytes(name.as_bytes()),
                    response.header(&name),
                )
                && let Ok(value) = HeaderValue::from_str(value)
            {
                headers.insert(name, value);
            }
        }
        let mut bytes = Vec::new();
        if response
            .into_reader()
            .take(routing.response_limit as u64 + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() > routing.response_limit
        {
            return unavailable("reader response exceeded its budget or was incomplete");
        }
        if let Some(call) = transport {
            call.receive(timing.as_deref());
        }
        let mut result = Response::new(Body::from(bytes));
        *result.status_mut() = StatusCode::from_u16(status).expect("HTTP status");
        *result.headers_mut() = headers;
        result
    })
    .await
    {
        Ok(response) => response,
        Err(_) => unavailable("reader forwarding task failed"),
    };
    if let Some(call) = profile {
        call.phase(Phase::Egress);
    }
    result
}

#[cfg(test)]
#[path = "process_pool_tests.rs"]
mod tests;

/// Validate both resource and process topology before opening a store.
pub(crate) fn startup_allocation(
    config: &QuipuConfig,
    args: &[String],
) -> Option<MemoryAllocation> {
    let allocation = MemoryAllocation::for_server(&config.server).unwrap_or_else(|error| {
        eprintln!("invalid memory budget: {error}");
        std::process::exit(1)
    });
    validate(config, args).unwrap_or_else(|error| {
        eprintln!("invalid read process configuration: {error}");
        std::process::exit(1)
    });
    allocation
}

pub(crate) fn apply_startup_allocation(store: &quipu::Store, allocation: Option<MemoryAllocation>) {
    if let Some(allocation) = allocation {
        store
            .apply_memory_allocation(allocation)
            .unwrap_or_else(|error| {
                eprintln!("cannot apply memory allocation: {error}");
                std::process::exit(1)
            });
    }
}
