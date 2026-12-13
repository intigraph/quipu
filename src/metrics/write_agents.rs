//! Write-side HTTP completions. The allowlist is fixed before the first
//! request. Caller declarations are telemetry only and confer no authority.
use super::{MAX_CLIENTS, agents::MAX_AGENTS, esc};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Mutex;

const ROUTES: [&str; 3] = ["/update", "/identity", "/graphs"];
type Counts = Vec<[u64; ROUTES.len()]>;

pub(super) struct WriteAgents {
    names: Vec<String>,
    clients: Mutex<BTreeMap<String, Counts>>,
}

impl Default for WriteAgents {
    fn default() -> Self {
        Self::new(&std::env::var("QUIPU_WRITE_AGENTS").unwrap_or_default())
    }
}

impl WriteAgents {
    fn new(list: &str) -> Self {
        let mut names = vec!["other".to_string()];
        for name in list.split(',').map(str::trim) {
            if names.len() == MAX_AGENTS {
                break;
            }
            if !name.is_empty()
                && name.len() <= 32
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                && !names.iter().any(|n| n.eq_ignore_ascii_case(name))
            {
                names.push(name.to_ascii_lowercase());
            }
        }
        Self {
            names,
            clients: Mutex::default(),
        }
    }

    fn observe(&self, client: &str, endpoint: &str, agent: Option<&str>) {
        let Some(route) = ROUTES.iter().position(|&r| r == endpoint) else {
            return;
        };
        let index = agent
            .and_then(|s| self.names.iter().position(|n| n.eq_ignore_ascii_case(s)))
            .unwrap_or(0);
        let mut clients = self
            .clients
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(counts) = clients.get_mut(client) {
            counts[index][route] += 1;
            return;
        }
        let named = clients.len() - usize::from(clients.contains_key("other"));
        let key = if named < MAX_CLIENTS - 1 {
            client
        } else {
            "other"
        };
        let counts = clients
            .entry(key.to_string())
            .or_insert_with(|| vec![[0; ROUTES.len()]; self.names.len()]);
        counts[index][route] += 1;
    }

    pub(super) fn render(&self, out: &mut String) {
        out.push_str("# HELP quipu_http_agent_write_requests_total Completed write-side requests by client, declared agent and route, including cancellations.\n# TYPE quipu_http_agent_write_requests_total counter\n");
        let clients = self
            .clients
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (client, counts) in clients.iter() {
            let client = esc(client);
            for (agent, values) in self.names.iter().zip(counts) {
                for (endpoint, value) in ROUTES.iter().zip(values) {
                    let _ = writeln!(
                        out,
                        "quipu_http_agent_write_requests_total{{client=\"{client}\",agent=\"{agent}\",endpoint=\"{endpoint}\"}} {value}"
                    );
                }
            }
        }
    }
}

impl super::Metrics {
    /// Attribute one terminal HTTP event on a monitored write-side route.
    pub fn observe_agent_write(&self, client: &str, endpoint: &str, agent: Option<&str>) {
        self.write_agents.observe(client, endpoint, agent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_agent_names_are_fixed_before_traffic() {
        let m = WriteAgents::new("Alpha,alpha, ,Other,invalid!,beta");
        assert_eq!(m.names, ["other", "alpha", "beta"]);
        for name in [
            None,
            Some("unknown"),
            Some("alpha!"),
            Some("alpha/session"),
            Some("ALPHA"),
        ] {
            m.observe("seeds", "/update", name);
        }
        let mut text = String::new();
        m.render(&mut text);
        assert_eq!(text.lines().filter(|l| !l.starts_with('#')).count(), 9);
        for (agent, n) in [("alpha", 1), ("beta", 0), ("other", 4)] {
            assert!(text.contains(&format!("agent=\"{agent}\",endpoint=\"/update\"}} {n}\n")));
        }
    }

    #[test]
    fn write_agent_flood_preserves_counts_within_both_caps() {
        let names: Vec<_> = (0..MAX_AGENTS * 2).map(|i| format!("agent{i}")).collect();
        let m = WriteAgents::new(&names.join(","));
        for i in 0..MAX_CLIENTS * 2 {
            for name in &names {
                m.observe(&format!("c{i}"), "/graphs", Some(name));
            }
        }
        let mut text = String::new();
        m.render(&mut text);
        let counts: Vec<usize> = text
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| l.rsplit_once(' ').unwrap().1.parse().unwrap())
            .collect();
        assert_eq!(counts.len(), MAX_CLIENTS * MAX_AGENTS * ROUTES.len());
        assert_eq!(counts.iter().sum::<usize>(), MAX_CLIENTS * 2 * names.len());
        assert!(!text.contains("agent31\""));
        assert!(!text.contains("client=\"c31\""));
    }
}
