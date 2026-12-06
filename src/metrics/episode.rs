//! Bounded per-client distributions for exclusive episode writer phases.
use super::{Hist, MAX_CLIENTS, esc};
use crate::episode_profile::Phase;
use std::{collections::BTreeMap, sync::Mutex};

#[derive(Default)]
pub(super) struct EpisodeMetrics(Mutex<BTreeMap<String, [Hist; Phase::ALL.len()]>>);
impl EpisodeMetrics {
    pub(super) fn observe(&self, client: &str, seconds: &[f64; Phase::ALL.len()]) {
        let client = super::normalize_client(Some(client), None);
        let mut map = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ordinary = map.keys().filter(|c| c.as_str() != "other").count();
        let key = if client == "other" || map.contains_key(&client) || ordinary < MAX_CLIENTS - 1 {
            client
        } else {
            "other".into()
        };
        let hist = map.entry(key).or_default();
        for (hist, seconds) in hist.iter_mut().zip(seconds) {
            hist.observe(*seconds);
        }
    }
    pub(super) fn render(&self, out: &mut String) {
        out.push_str("# HELP quipu_episode_phase_seconds Exclusive writer-held time per episode attempt; includes failed attempts and reacquired windows, excludes reader preparation, lock wait and unlocked work.\n# TYPE quipu_episode_phase_seconds histogram\n");
        let map = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (client, hist) in map.iter() {
            for phase in Phase::ALL {
                hist[phase as usize].render(
                    out,
                    "quipu_episode_phase_seconds",
                    &format!("client=\"{}\",phase=\"{}\"", esc(client), phase.name()),
                );
            }
        }
    }
}

impl super::Metrics {
    pub(crate) fn observe_episode_phases(&self, client: &str, seconds: &[f64; Phase::ALL.len()]) {
        self.episode_phases.observe(client, seconds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phase_series_are_bounded_and_histograms_are_cumulative() {
        let metrics = EpisodeMetrics::default();
        let mut seconds = [0.; Phase::ALL.len()];
        seconds[Phase::Insert as usize] = 0.02;
        metrics.observe("GitHub-Ingress/1", &seconds);
        metrics.observe("github-ingress", &seconds);
        for i in 0..100 {
            metrics.observe(&format!("client-{i}"), &seconds);
        }
        assert_eq!(metrics.0.lock().unwrap().len(), MAX_CLIENTS);
        let mut out = String::new();
        metrics.render(&mut out);
        assert!(out.contains("quipu_episode_phase_seconds_bucket{client=\"github-ingress\",phase=\"insert\",le=\"0.005\"} 0"));
        assert!(out.contains("quipu_episode_phase_seconds_bucket{client=\"github-ingress\",phase=\"insert\",le=\"0.025\"} 2"));
        assert!(out.contains(
            "quipu_episode_phase_seconds_sum{client=\"github-ingress\",phase=\"insert\"} 0.04"
        ));
        assert!(out.contains(
            "quipu_episode_phase_seconds_count{client=\"github-ingress\",phase=\"commit\"} 2"
        ));
        assert!(out.contains("client=\"other\""));
        assert!(!out.contains("client-99"));
    }
}
