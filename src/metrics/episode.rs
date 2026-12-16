//! Bounded per-client distributions for exclusive episode request phases.
use super::{Hist, MAX_CLIENTS, esc};
use crate::episode_profile::{Phase, reader, reader::Step};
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
        out.push_str("# HELP quipu_episode_phase_seconds Exclusive HTTP episode time per request, including refusals, cancellations and reacquired writer windows.\n# TYPE quipu_episode_phase_seconds histogram\n");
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

/// Process-wide distributions of the steps inside reader preparation.
#[derive(Default)]
pub(super) struct ReaderStepMetrics(Mutex<[Hist; Step::ALL.len()]>);
impl ReaderStepMetrics {
    pub(super) fn render(&self, out: &mut String) {
        out.push_str("# HELP quipu_episode_reader_step_seconds Exclusive steps of /episode reader preparation; they sum to the reader_preparation phase.\n# TYPE quipu_episode_reader_step_seconds histogram\n");
        let hist = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for step in Step::ALL {
            hist[step as usize].render(
                out,
                "quipu_episode_reader_step_seconds",
                &format!("step=\"{}\"", step.name()),
            );
        }
    }
}

impl super::Metrics {
    pub(crate) fn observe_episode_phases(&self, client: &str, seconds: &[f64; Phase::ALL.len()]) {
        self.episode_phases.observe(client, seconds);
    }

    /// One reader preparation's steps.
    pub fn observe_episode_reader_steps(&self, seconds: &reader::Seconds) {
        let mut hist = self
            .episode_reader_steps
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (hist, seconds) in hist.iter_mut().zip(seconds) {
            hist.observe(*seconds);
        }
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
        let steps = ReaderStepMetrics::default();
        let mut reader = [0.; Step::ALL.len()];
        reader[Step::VectorScan as usize] = 2.0;
        steps.0.lock().unwrap()[Step::VectorScan as usize]
            .observe(reader[Step::VectorScan as usize]);
        let mut out = String::new();
        steps.render(&mut out);
        assert!(out.contains(
            "quipu_episode_reader_step_seconds_bucket{step=\"vector_scan\",le=\"2.5\"} 1"
        ));
        assert!(out.contains("quipu_episode_reader_step_seconds_count{step=\"pool_wait\"} 0"));
    }
}
