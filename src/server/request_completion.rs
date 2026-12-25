//! Terminal accounting for a polled HTTP request future, including abandonment.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

pub(super) use super::super::query_usage::request_alloc::Registration as Alloc;

#[derive(Default)]
pub(super) struct Cancellations(Mutex<BTreeMap<(String, String), u64>>);

impl Cancellations {
    fn observe(&self, client: &str, endpoint: &str) {
        let mut map = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Match the existing attribution budget: 31 named clients plus other.
        // Endpoint labels are route templates supplied by the middleware.
        let known: BTreeSet<&str> = map
            .keys()
            .map(|(client, _)| client.as_str())
            .filter(|client| *client != "other")
            .collect();
        let client = if known.contains(client) || known.len() < 31 {
            client
        } else {
            "other"
        };
        *map.entry((client.into(), endpoint.into())).or_default() += 1;
    }

    pub(super) fn render(&self, out: &mut String) {
        out.push_str(
            "# HELP quipu_http_requests_cancelled_total Request futures dropped before a response, by caller and route template.\n\
             # TYPE quipu_http_requests_cancelled_total counter\n",
        );
        for ((client, endpoint), count) in self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
        {
            // JSON string escaping also escapes quotes, slashes and newlines in
            // Prometheus labels. Route templates and clients are already bounded.
            let _ = writeln!(
                out,
                "quipu_http_requests_cancelled_total{{client={},endpoint={}}} {count}",
                serde_json::to_string(client).unwrap(),
                serde_json::to_string(endpoint).unwrap()
            );
        }
    }
}

pub(super) fn cancellations() -> &'static Cancellations {
    static COUNTERS: OnceLock<Cancellations> = OnceLock::new();
    COUNTERS.get_or_init(Cancellations::default)
}

pub(super) struct Completion<'a> {
    pub(super) resolve: Option<crate::resolve_profile::Call>,
    pub(super) worker_report: Option<crate::resolve_profile::Report>,
    pub(super) episode: Option<quipu::episode_profile::Request>,
    pub(super) episode_timing: crate::request_middleware::episode_timing::Timeline,
    pub(super) search: Option<std::sync::Arc<super::super::search_observation::Call>>,
    pub(super) auth_phases: Option<super::super::auth_phase::Observation>,
    pub(super) alloc: Alloc,
    pub(super) id: u64,
    pub(super) response_bytes: Option<u64>,
    pub(super) client: String,
    pub(super) task: String,
    pub(super) method: String,
    pub(super) path: String,
    pub(super) endpoint: String,
    pub(super) declared_host: Option<String>,
    pub(super) declared_agent: Option<String>,
    /// Caller-declared metrics bucket for the agent; see `metrics::agents`.
    pub(super) declared_agent_class: Option<String>,
    /// Verified bearer identity on an open read, set from the response.
    pub(super) authenticated: Option<quipu::request_usage::AuthenticatedAttribution>,
    pub(super) command_context: super::request_command::CommandContext,
    pub(super) started: Instant,
    pub(super) metrics: &'a quipu::metrics::Metrics,
    pub(super) cancellations: &'a Cancellations,
    pub(super) emit: Box<dyn FnMut(String) + Send + 'a>,
    pub(super) finished: bool,
}

impl Completion<'_> {
    pub(super) fn finish_response(
        &mut self,
        resp: axum::response::Response,
    ) -> axum::response::Response {
        let status = resp.status().as_u16();
        let auth = resp
            .extensions()
            .get::<quipu::request_usage::AuthOutcome>()
            .copied()
            .unwrap_or(quipu::request_usage::AuthOutcome::Pending);
        let usage = resp
            .extensions()
            .get::<quipu::request_usage::RequestUsage>()
            .copied();
        self.authenticated = resp
            .extensions()
            .get::<quipu::request_usage::AuthenticatedAttribution>()
            .cloned();
        let (mut resp, bytes) = super::request_sizes::measure(resp, self.id);
        self.response_bytes = bytes;
        self.finish(status, auth, usage, false);
        if let Some(report) = self.worker_report.take() {
            resp.extensions_mut().insert(report);
        }
        resp
    }

    pub(super) fn finish(
        &mut self,
        status: u16,
        auth: quipu::request_usage::AuthOutcome,
        usage: Option<quipu::request_usage::RequestUsage>,
        cancelled: bool,
    ) {
        if self.finished {
            return;
        }
        // Disarm first so a later panic cannot manufacture a second terminal event.
        self.finished = true;
        if let Some(call) = &self.search {
            super::super::search_observation::finish(call, status, usage);
        }
        // One end instant keeps the phase metrics and the logged spans equal to HTTP time.
        let end = std::time::Instant::now();
        let timeline = self.episode_timing.finish_at(end);
        let profile = self.resolve.take().map(|call| (call.worker, call.finish()));
        let elapsed = match (&profile, self.episode.take()) {
            (Some((_, report)), _) => report.elapsed(),
            (_, Some(p)) => p.finish_at(self.metrics, &self.client, self.started, end),
            _ if timeline.is_some() => end.duration_since(self.started),
            _ => self.started.elapsed(),
        };
        self.metrics
            .observe_request(&self.endpoint, status, elapsed.as_secs_f64());
        if self.endpoint == "/search" && self.search.as_ref().is_some_and(|c| c.is_neighborhood()) {
            self.metrics
                .observe_neighborhood_duration(elapsed.as_secs_f64());
        } else if self.endpoint == "/search" {
            let planned = self.search.as_ref().and_then(|call| call.planned_shards());
            self.metrics
                .observe_search_duration(planned, elapsed.as_secs_f64());
        }
        self.metrics.observe_client(
            &self.client,
            &self.task,
            &self.endpoint,
            status,
            elapsed.as_secs_f64(),
        );
        let agent = quipu::metrics::agents::metrics_agent(
            self.declared_agent.as_deref(),
            self.declared_agent_class.as_deref(),
        );
        self.metrics.observe_agent_query(
            &self.client,
            &self.endpoint,
            agent,
            status,
            elapsed.as_secs_f64(),
        );
        self.metrics
            .observe_agent_write(&self.client, &self.endpoint, agent);
        self.metrics.observe_operation_query(
            &self.client,
            &self.endpoint,
            self.command_context.metric_operation(),
            elapsed.as_secs_f64(),
        );
        if cancelled {
            self.cancellations.observe(&self.client, &self.endpoint);
        } else {
            self.metrics
                .observe_auth_result(&self.client, &self.endpoint, &self.method, status);
        }
        let log = quipu::request_usage::with_declared_attribution(
            quipu::request_usage::structured_request_log(
                "request_complete",
                self.id,
                &self.client,
                &self.task,
                &self.method,
                &self.path,
                &self.endpoint,
                Some(status),
                Some(elapsed.as_millis()),
                auth,
                usage,
            ),
            self.declared_host.as_deref(),
            self.declared_agent.as_deref(),
        );
        let log =
            quipu::request_usage::with_authenticated_attribution(log, self.authenticated.as_ref());
        let mut log: serde_json::Value = serde_json::from_str(&log).unwrap();
        if let Some((worker, report)) = profile {
            if worker {
                self.worker_report = Some(report);
            } else {
                let hybrid = self.endpoint == "/hybrid_search";
                crate::resolve_profile::metrics::observe(&self.client, &report, hybrid);
                log[if hybrid { "hybrid_search" } else { "resolve" }] = serde_json::json!(report);
            }
        }
        if self.endpoint == "/search" {
            log["keyword_path"] = self
                .search
                .as_ref()
                .map_or("unobserved", |c| c.keyword_path())
                .into();
        }
        log["response_bytes"] = self.response_bytes.into();
        log["completion_outcome"] = if cancelled { "cancelled" } else { "response" }.into();
        if let Some(snapshot) = timeline {
            log["episode_wall_us"] = serde_json::json!(elapsed.as_micros());
            snapshot.annotate(&mut log, cancelled);
        }
        if let Some(observation) = &self.auth_phases {
            observation.annotate(&mut log);
        }
        self.alloc.annotate(&mut log);
        (self.emit)(self.command_context.annotate(log.to_string()));
    }
}

impl Drop for Completion<'_> {
    fn drop(&mut self) {
        if !self.finished {
            // 499 is a synthetic log/metric status; no response was delivered.
            // A dropped HTTP future does not prove its blocking worker stopped.
            self.finish(499, quipu::request_usage::AuthOutcome::Pending, None, true);
        }
    }
}

#[cfg(test)]
#[path = "request_completion_tests.rs"]
mod tests;
