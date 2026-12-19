//! Write-side HTTP completions by declared agent.
//!
//! The agent label is chosen exactly as for the `/query` agent metrics: the
//! caller's `X-Quipu-Agent-Class` when usable, otherwise `X-Quipu-Agent`,
//! normalised by [`normalize_agent`]. The value is declared, never
//! authenticated, and confers no authority.
//!
//! Cardinality is fixed: three write routes, at most [`MAX_CLIENTS`] clients
//! and [`MAX_AGENTS`] agents, each folding into `other` past its budget. A
//! missing or unusable agent is `undeclared`. At most 32 x 32 x 3 series.
use super::agents::{MAX_AGENTS, bounded, normalize_agent};
use super::{MAX_CLIENTS, esc};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::Mutex;

const ROUTES: [&str; 3] = ["/episode", "/knot", "/update"];

#[derive(Default)]
pub(super) struct WriteAgents {
    map: Mutex<BTreeMap<(String, String), [u64; ROUTES.len()]>>,
}

impl WriteAgents {
    fn observe(&self, client: &str, endpoint: &str, agent: Option<&str>) {
        let Some(route) = ROUTES.iter().position(|&r| r == endpoint) else {
            return;
        };
        let agent = normalize_agent(agent);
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
            bounded(&clients, client, MAX_CLIENTS).to_string(),
            bounded(&agents, &agent, MAX_AGENTS).to_string(),
        );
        map.entry(key).or_default()[route] += 1;
    }

    pub(super) fn render(&self, out: &mut String) {
        out.push_str(
            "# HELP quipu_http_agent_write_requests_total Completed /episode, /knot and /update requests by caller, DECLARED agent (or agent class) and route, including cancellations.\n\
             # TYPE quipu_http_agent_write_requests_total counter\n",
        );
        let map = self
            .map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for ((client, agent), counts) in map.iter() {
            let (client, agent) = (esc(client), esc(agent));
            for (endpoint, value) in ROUTES.iter().zip(counts) {
                let _ = writeln!(
                    out,
                    "quipu_http_agent_write_requests_total{{client=\"{client}\",agent=\"{agent}\",endpoint=\"{endpoint}\"}} {value}"
                );
            }
        }
    }
}

impl super::Metrics {
    /// Attribute one terminal HTTP event on a write route to its metrics
    /// agent bucket (see [`super::agents::metrics_agent`]).
    pub fn observe_agent_write(&self, client: &str, endpoint: &str, agent: Option<&str>) {
        self.write_agents.observe(client, endpoint, agent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(m: &WriteAgents) -> Vec<String> {
        let mut text = String::new();
        m.render(&mut text);
        text.lines()
            .filter(|l| !l.starts_with('#'))
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn write_agents_share_the_query_agent_normalisation() {
        let m = WriteAgents::default();
        for agent in [Some("Alpha"), Some("alpha/session"), None, Some("!!")] {
            m.observe("client", "/update", agent);
        }
        m.observe("client", "/query", Some("alpha"));
        m.observe("client", "/graphs", Some("alpha"));
        let lines = series(&m);
        assert_eq!(lines.len(), 6, "{lines:?}");
        for (agent, n) in [("alpha", 2), ("undeclared", 2)] {
            let line = format!(
                "quipu_http_agent_write_requests_total{{client=\"client\",agent=\"{agent}\",endpoint=\"/update\"}} {n}"
            );
            assert!(lines.contains(&line), "{lines:?}");
        }
    }

    #[test]
    fn write_agent_flood_preserves_counts_within_both_caps() {
        let m = WriteAgents::default();
        let names: Vec<_> = (0..MAX_AGENTS * 2).map(|i| format!("agent{i}")).collect();
        for i in 0..MAX_CLIENTS * 2 {
            for name in &names {
                m.observe(&format!("c{i}"), "/knot", Some(name));
            }
        }
        let lines = series(&m);
        let counts: Vec<usize> = lines
            .iter()
            .map(|l| l.rsplit_once(' ').unwrap().1.parse().unwrap())
            .collect();
        assert!(counts.len() <= MAX_CLIENTS * MAX_AGENTS * ROUTES.len());
        assert_eq!(counts.iter().sum::<usize>(), MAX_CLIENTS * 2 * names.len());
        assert!(!lines.iter().any(|l| l.contains("agent=\"agent31\"")));
        assert!(!lines.iter().any(|l| l.contains("client=\"c31\"")));
    }
}
