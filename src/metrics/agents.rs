//! `/query` load by declared agent (aegis-ufw).
//!
//! `X-Quipu-Agent` already reaches the server (seeds `sd` sends the crew name on
//! every read) but was recorded only in the per-request log, which is not
//! readable by the callers who need the answer. This counter makes it a bounded
//! metric. The value is DECLARED by the caller, never authenticated: it names
//! who said they were asking, not who provably did.
//!
//! Cardinality is fixed: `/query` only, keyed by `(client, agent)`, with at most
//! [`MAX_AGENTS`] agents and the same client budget as the other client metrics.
//! Six fixed completion outcomes and one worker-interrupt counter share that
//! registry. No task or endpoint dimension, so it cannot multiply into an
//! agent x task x endpoint grid. Missing or unusable values are `undeclared`;
//! overflow folds into `other`. Both are real answers, measured, never dropped.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::Mutex;

/// Distinct declared agents retained per process before folding into `other`.
pub const MAX_AGENTS: usize = 32;

/// Header a caller sets to declare the bucket its agent is counted under.
///
/// A caller that mints a fresh agent name per run (one name per job, say)
/// would exhaust [`MAX_AGENTS`] and fold into `other`. It may instead declare
/// a stable class here, such as `worker-review`, and the agent metrics count
/// that class. Quipu knows no caller's naming scheme: without this header the
/// declared agent is the label, exactly as before. The value is as
/// unauthenticated as `X-Quipu-Agent` and is bounded by the same rules.
pub const AGENT_CLASS_HEADER: &str = "x-quipu-agent-class";

/// Same character rules as the client label, capped at 32 characters.
fn clean_agent(declared: Option<&str>) -> String {
    declared
        .unwrap_or("")
        .split(['/', ' ', '\t', '\n', '\r'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(32)
        .collect()
}

/// Normalise a declared agent into a bounded label. Same character rules as
/// the client label; absent or empty after cleaning is `undeclared`.
#[must_use]
pub fn normalize_agent(declared: Option<&str>) -> String {
    let cleaned = clean_agent(declared);
    if cleaned.is_empty() {
        "undeclared".to_string()
    } else {
        cleaned
    }
}

/// The value the agent metrics count: the caller's declared class
/// ([`AGENT_CLASS_HEADER`]) when it survives normalisation, otherwise the
/// declared agent. Request logs keep the declared agent either way.
#[must_use]
pub fn metrics_agent<'a>(agent: Option<&'a str>, class: Option<&'a str>) -> Option<&'a str> {
    class.filter(|c| !clean_agent(Some(c)).is_empty()).or(agent)
}

/// Read the caller's declared class ([`AGENT_CLASS_HEADER`]) from a request.
/// The single place the header is read, so every surface agrees on it.
#[cfg(feature = "server")]
#[must_use]
pub fn declared_class(headers: &axum::http::HeaderMap) -> Option<String> {
    let value = headers.get(AGENT_CLASS_HEADER)?;
    value.to_str().ok().map(str::to_owned)
}

/// The metrics bucket a request is counted under: [`metrics_agent`] over its
/// declared agent (`X-Quipu-Agent`) and its [`declared_class`].
#[cfg(feature = "server")]
#[must_use]
pub fn metrics_agent_for(headers: &axum::http::HeaderMap) -> Option<String> {
    let agent = headers.get("x-quipu-agent").and_then(|v| v.to_str().ok());
    let class = declared_class(headers);
    metrics_agent(agent, class.as_deref()).map(str::to_owned)
}

#[derive(Default)]
pub(crate) struct AgentQueryMetrics {
    map: Mutex<BTreeMap<(String, String), QueryCounts>>,
}

#[derive(Default)]
struct QueryCounts {
    outcomes: [u64; 6],
    seconds: f64,
    interrupts: u64,
}

pub(super) fn bounded<'a>(known: &BTreeSet<&str>, value: &'a str, cap: usize) -> &'a str {
    if known.contains(value) || known.len() < cap - 1 {
        value
    } else {
        "other"
    }
}

impl AgentQueryMetrics {
    /// Completion and worker interrupts use ONE identity budget.
    fn record(&self, client: &str, declared_agent: Option<&str>, f: impl FnOnce(&mut QueryCounts)) {
        let agent = normalize_agent(declared_agent);
        let mut map = self
            .map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let clients: BTreeSet<&str> = map
            .keys()
            .map(|(c, _)| c.as_str())
            .filter(|c| *c != "other")
            .collect();
        let agents: BTreeSet<&str> = map
            .keys()
            .map(|(_, a)| a.as_str())
            .filter(|a| *a != "other")
            .collect();
        let key = (
            bounded(&clients, client, super::MAX_CLIENTS).to_string(),
            bounded(&agents, &agent, MAX_AGENTS).to_string(),
        );
        f(map.entry(key).or_default());
    }

    /// Status comes from terminal accounting, including synthetic 499 on drop.
    pub(crate) fn observe(
        &self,
        client: &str,
        endpoint: &str,
        agent: Option<&str>,
        status: u16,
        seconds: f64,
    ) {
        if endpoint == "/query" {
            self.record(client, agent, |entry| {
                entry.outcomes[super::outcomes::classify(status)] += 1;
                entry.seconds += seconds;
            });
        }
    }

    /// Runs inside the worker even when its HTTP future has been abandoned.
    pub(crate) fn interrupt(&self, client: &str, agent: Option<&str>) {
        self.record(client, agent, |entry| entry.interrupts += 1);
    }

    pub(crate) fn render(&self, out: &mut String) {
        let map = self
            .map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        out.push_str(
            "# HELP quipu_http_agent_query_requests_total Completed /query requests by normalised caller and DECLARED (unauthenticated) X-Quipu-Agent.\n\
             # TYPE quipu_http_agent_query_requests_total counter\n",
        );
        for ((client, agent), entry) in map.iter() {
            let n: u64 = entry.outcomes.iter().sum();
            let _ = writeln!(
                out,
                "quipu_http_agent_query_requests_total{{client=\"{}\",agent=\"{}\"}} {n}",
                super::esc(client),
                super::esc(agent)
            );
        }
        out.push_str(
            "# HELP quipu_http_agent_query_seconds_total Cumulative /query request seconds by normalised caller and DECLARED X-Quipu-Agent.\n\
             # TYPE quipu_http_agent_query_seconds_total counter\n",
        );
        for ((client, agent), entry) in map.iter() {
            let secs = entry.seconds;
            let _ = writeln!(
                out,
                "quipu_http_agent_query_seconds_total{{client=\"{}\",agent=\"{}\"}} {secs}",
                super::esc(client),
                super::esc(agent)
            );
        }
        out.push_str(
            "# HELP quipu_http_agent_query_outcomes_total Completed /query requests by caller, DECLARED agent and bounded terminal outcome.\n\
             # TYPE quipu_http_agent_query_outcomes_total counter\n",
        );
        for ((client, agent), entry) in map.iter() {
            for (outcome, count) in super::outcomes::LABELS.iter().zip(entry.outcomes) {
                let _ = writeln!(
                    out,
                    "quipu_http_agent_query_outcomes_total{{client=\"{}\",agent=\"{}\",outcome=\"{outcome}\"}} {count}",
                    super::esc(client),
                    super::esc(agent)
                );
            }
        }
        out.push_str(
            "# HELP quipu_query_agent_deadline_interrupts_total Worker query deadline interrupts by caller and DECLARED agent, including after HTTP cancellation.\n\
             # TYPE quipu_query_agent_deadline_interrupts_total counter\n",
        );
        for ((client, agent), entry) in map.iter() {
            let _ = writeln!(
                out,
                "quipu_query_agent_deadline_interrupts_total{{client=\"{}\",agent=\"{}\"}} {}",
                super::esc(client),
                super::esc(agent),
                entry.interrupts
            );
        }
    }
}

impl super::Metrics {
    /// Count a completed `/query` by its DECLARED agent (aegis-ufw); see this module.
    pub fn observe_agent_query(
        &self,
        client: &str,
        ep: &str,
        agent: Option<&str>,
        status: u16,
        secs: f64,
    ) {
        self.agent_queries.observe(client, ep, agent, status, secs);
    }

    /// Attribute an actual worker deadline interrupt independently of HTTP completion.
    pub fn observe_agent_deadline_interrupt(&self, client: &str, agent: Option<&str>) {
        self.agent_queries.interrupt(client, agent);
    }
}

#[cfg(test)]
#[path = "agents/tests.rs"]
mod tests;
