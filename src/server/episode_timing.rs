//! Exclusive wall-clock spans on the existing terminal HTTP event.
//! Only one leg of an episode runs at once. A blocking leg may outlive
//! cancellation, so completion takes the timeline away from all its clones.

use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

tokio::task_local! {
    pub(crate) static CURRENT: Timeline;
}

#[derive(Clone, Default)]
pub(crate) struct Timeline(Option<Arc<Mutex<Option<Snapshot>>>>);

pub(crate) struct Snapshot {
    start: Instant,
    last_us: u128,
    active: &'static str,
    spans: BTreeMap<&'static str, u128>,
}

impl Timeline {
    pub(crate) fn new(method: &str, endpoint: &str, start: Instant) -> Self {
        if (method, endpoint) != ("POST", "/episode") {
            return Self::default();
        }
        Self(Some(Arc::new(Mutex::new(Some(Snapshot {
            start,
            last_us: 0,
            active: "request",
            spans: BTreeMap::new(),
        })))))
    }

    pub(crate) fn current() -> Self {
        CURRENT.try_with(Clone::clone).unwrap_or_default()
    }

    pub(crate) fn enter(&self, next: &'static str) {
        if let Some(shared) = &self.0
            && let Some(s) = shared.lock().as_mut()
        {
            s.record(Instant::now());
            s.active = next;
        }
    }

    pub(crate) fn finish(&self) -> Option<(Instant, Snapshot)> {
        let mut s = self.0.as_ref()?.lock().take()?;
        let end = Instant::now();
        s.record(end);
        Some((end, s))
    }
}

impl Snapshot {
    fn record(&mut self, now: Instant) {
        // Round cumulative boundaries so short spans don't lose a microsecond each.
        let us = now.duration_since(self.start).as_micros();
        *self.spans.entry(self.active).or_default() += us - self.last_us;
        self.last_us = us;
    }

    pub(crate) fn annotate(self, log: &mut serde_json::Value, cancelled: bool) {
        log["episode_spans_us"] = serde_json::json!(self.spans);
        if cancelled {
            log["episode_cancelled_in"] = self.active.into();
        }
    }
}
