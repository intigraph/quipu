//! Validity of the ingest pilot's startup writer grant (aegis-4qv).
//!
//! The grant is read only when the owner starts. If it has expired by then,
//! startup now goes ahead with pilot writes disabled instead of refusing, so
//! the operator needs a signal that does not depend on reading logs. The
//! expiry time is exported as well as an expired flag, so an alert can fire
//! before the grant lapses (renewal window) and again once it has.
use std::fmt::Write as _;
use std::sync::Mutex;

#[derive(Clone, Copy)]
struct State {
    valid_until: u64,
    installed: bool,
}

#[derive(Default)]
pub(super) struct PilotWriterGrantMetrics {
    state: Mutex<Option<State>>,
}

impl PilotWriterGrantMetrics {
    pub(super) fn observe(&self, valid_until: u64, installed: bool) {
        *self.state.lock().unwrap() = Some(State {
            valid_until,
            installed,
        });
    }

    pub(super) fn render_at(&self, out: &mut String, now: u64) {
        // Nothing is exported unless a writer grant was configured, so a
        // server without the pilot does not report a grant it never had.
        let Some(s) = *self.state.lock().unwrap() else {
            return;
        };
        let _ = write!(
            out,
            "# HELP quipu_pilot_writer_grant_valid_until_seconds Unix time the ingest pilot's startup writer grant expires.\n\
             # TYPE quipu_pilot_writer_grant_valid_until_seconds gauge\n\
             quipu_pilot_writer_grant_valid_until_seconds {}\n\
             # HELP quipu_pilot_writer_grant_expired 1 when the startup writer grant has expired and pilot writes are refused.\n\
             # TYPE quipu_pilot_writer_grant_expired gauge\n\
             quipu_pilot_writer_grant_expired {}\n\
             # HELP quipu_pilot_writer_grant_installed 1 when startup installed or recognised the grant; 0 when it was skipped as expired.\n\
             # TYPE quipu_pilot_writer_grant_installed gauge\n\
             quipu_pilot_writer_grant_installed {}\n",
            s.valid_until,
            u8::from(now >= s.valid_until),
            u8::from(s.installed),
        );
    }

    pub(super) fn render(&self, out: &mut String) {
        self.render_at(out, crate::time::epoch_secs());
    }
}

impl super::Metrics {
    /// Record the startup writer grant's expiry and whether startup installed
    /// it (`false` when it was skipped because it had already expired).
    pub fn observe_pilot_writer_grant(&self, valid_until: u64, installed: bool) {
        self.pilot_writer_grant.observe(valid_until, installed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_without_a_configured_grant() {
        let m = PilotWriterGrantMetrics::default();
        let mut out = String::new();
        m.render_at(&mut out, 100);
        assert!(out.is_empty());
    }

    #[test]
    fn expiry_is_computed_at_scrape_time() {
        let m = PilotWriterGrantMetrics::default();
        m.observe(200, true);
        let mut out = String::new();
        m.render_at(&mut out, 199);
        assert!(out.contains("quipu_pilot_writer_grant_valid_until_seconds 200\n"));
        assert!(out.contains("quipu_pilot_writer_grant_expired 0\n"));
        assert!(out.contains("quipu_pilot_writer_grant_installed 1\n"));
        // A grant that lapses while the server runs reports expired without
        // any new observation: the store refuses its writes from that second.
        let mut out = String::new();
        m.render_at(&mut out, 200);
        assert!(out.contains("quipu_pilot_writer_grant_expired 1\n"));
    }

    #[test]
    fn skipped_at_startup_reports_not_installed() {
        let m = PilotWriterGrantMetrics::default();
        m.observe(50, false);
        let mut out = String::new();
        m.render_at(&mut out, 100);
        assert!(out.contains("quipu_pilot_writer_grant_expired 1\n"));
        assert!(out.contains("quipu_pilot_writer_grant_installed 0\n"));
    }
}
