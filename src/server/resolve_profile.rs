//! One monotonic timeline per HTTP hop. Only the primary publishes the profile.
use Phase::*;
use parking_lot::Mutex;
use quipu::resolution::{cache_counters::Lookup, observation::Event};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc, time::Instant};

pub(crate) const HEADER: &str = "x-quipu-read-worker-resolve";
#[derive(Clone, Copy)]
pub(crate) struct Worker;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
    Ingress,
    WorkerIngress,
    WorkerEgress,
    Routing,
    Ipc,
    Admission,
    Dispatch,
    Connection,
    Input,
    Labels,
    EmbedQuery,
    VectorSearch,
    Sparql,
    VectorCount,
    Candidates,
    Rank,
    Serialization,
    Egress,
}
impl Phase {
    fn handler(self) -> bool {
        !matches!(
            self,
            Ingress | WorkerIngress | WorkerEgress | Routing | Ipc | Egress
        )
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Shape {
    #[default]
    Unknown,
    Name,
    Properties,
    Scoped,
    Unscoped,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Cache {
    #[default]
    Unknown,
    Hit,
    CatchUp,
    Cold,
    Uncertified,
    Disabled,
    InTransaction,
    KeyError,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Route {
    #[default]
    Direct,
    Routed,
    Unobserved,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Report {
    total_ns: u64,
    handler_start_ns: Option<u64>,
    handler_end_ns: Option<u64>,
    handler_ns: Option<u64>,
    phases_ns: BTreeMap<Phase, u64>,
    shape: Shape,
    cache: Cache,
    route: Route,
    worker_ns: Option<u64>,
    valid: bool,
}

impl Report {
    fn reconciles(&self) -> bool {
        let sum = |handler| {
            self.phases_ns
                .iter()
                .filter(|(p, _)| p.handler() == handler)
                .map(|(_, v)| *v)
                .try_fold(0u64, u64::checked_add)
        };
        let Some(handler) = sum(true) else {
            return false;
        };
        let Some(outer) = sum(false) else {
            return false;
        };
        if outer.checked_add(handler) != Some(self.total_ns) {
            return false;
        }
        match (self.handler_start_ns, self.handler_end_ns, self.handler_ns) {
            (None, None, None) => !self.phases_ns.keys().any(|p| p.handler()),
            (Some(start), Some(end), Some(ns)) => {
                let (ingress, egress, elapsed) = match self.worker_ns {
                    Some(worker) => (WorkerIngress, WorkerEgress, worker),
                    None => (Ingress, Egress, self.total_ns),
                };
                self.phases_ns.get(&ingress) == Some(&start)
                    && self
                        .phases_ns
                        .get(&egress)
                        .and_then(|ns| end.checked_add(*ns))
                        == Some(elapsed)
                    && end.checked_sub(start) == Some(ns)
                    && ns == handler
            }
            _ => false,
        }
    }

    // Worker elapsed is nested inside the independently timed IPC interval.
    // Remove exactly that interval before combining exclusive durations.
    fn include(&mut self, worker: Self) {
        if !worker.valid
            || !worker.reconciles()
            || worker.route != Route::Direct
            || worker.worker_ns.is_some()
            || worker.phases_ns.contains_key(&WorkerIngress)
            || worker.phases_ns.contains_key(&WorkerEgress)
            || worker.phases_ns.contains_key(&Routing)
            || worker.phases_ns.contains_key(&Ipc)
        {
            self.valid = false;
            return;
        }
        let Some(ipc) = self.phases_ns.get_mut(&Ipc) else {
            self.valid = false;
            return;
        };
        let Some(exclusive) = ipc.checked_sub(worker.total_ns) else {
            self.valid = false;
            return;
        };
        *ipc = exclusive;
        self.worker_ns = Some(worker.total_ns);
        self.route = Route::Routed;
        self.handler_start_ns = worker.handler_start_ns;
        self.handler_end_ns = worker.handler_end_ns;
        self.handler_ns = worker.handler_ns;
        self.cache = worker.cache;
        self.shape = worker.shape;
        for (phase, ns) in worker.phases_ns {
            let phase = match phase {
                Ingress => WorkerIngress,
                Egress => WorkerEgress,
                other => other,
            };
            self.phases_ns.insert(phase, ns);
        }
    }
}

struct Timeline {
    last: u64,
    phase: Phase,
    report: Report,
    worker: Option<Report>,
    sealed: bool,
    late: bool,
}

impl Timeline {
    fn advance(&mut self, at: u64, phase: Phase) {
        if let Some(delta) = at.checked_sub(self.last) {
            *self.report.phases_ns.entry(self.phase).or_default() += delta;
        } else {
            self.report.valid = false;
        }
        self.last = at;
        self.phase = phase;
    }
}

#[derive(Clone)]
pub(crate) struct Call {
    start: Instant,
    inner: Arc<Mutex<Timeline>>,
    pub(crate) worker: bool,
    hybrid: bool,
}

tokio::task_local! {
    pub(crate) static REQUEST: Call;
}
pub(crate) fn current() -> Option<Call> {
    REQUEST.try_with(Clone::clone).ok()
}

impl Call {
    #[cfg(test)]
    pub(crate) fn new(start: Instant, worker: bool) -> Self {
        Self::for_endpoint("/resolve", start, worker)
    }

    pub(crate) fn for_endpoint(endpoint: &str, start: Instant, worker: bool) -> Self {
        Self {
            start,
            worker,
            hybrid: endpoint == "/hybrid_search",
            inner: Arc::new(Mutex::new(Timeline {
                last: 0,
                phase: Ingress,
                report: Report {
                    valid: true,
                    ..Report::default()
                },
                worker: None,
                sealed: false,
                late: false,
            })),
        }
    }

    fn update(&self, f: impl FnOnce(&mut Timeline, u64)) {
        let mut t = self.inner.lock();
        if t.sealed {
            if !t.late {
                metrics::late(self.hybrid);
                t.late = true;
            }
            return;
        }
        f(&mut t, self.start.elapsed().as_nanos() as u64);
    }

    pub(crate) fn enter(&self, input: &serde_json::Value) {
        self.update(|t, now| {
            t.report.handler_start_ns = Some(now);
            t.advance(now, Admission);
            t.report.shape = if self.hybrid {
                if input
                    .get("sparql")
                    .is_some_and(serde_json::Value::is_string)
                {
                    Shape::Scoped
                } else {
                    Shape::Unscoped
                }
            } else if input
                .get("name")
                .and_then(serde_json::Value::as_str)
                .is_none()
            {
                Shape::Unknown
            } else if input
                .get("properties")
                .and_then(serde_json::Value::as_object)
                .is_some_and(|p| !p.is_empty())
            {
                Shape::Properties
            } else {
                Shape::Name
            };
        });
    }

    pub(crate) fn exit(&self) {
        self.update(|t, now| {
            t.report.handler_end_ns = Some(now);
            t.report.handler_ns = t
                .report
                .handler_start_ns
                .and_then(|start| now.checked_sub(start));
            t.advance(now, Egress);
        });
    }

    pub(crate) fn phase(&self, phase: Phase) {
        self.update(|t, now| {
            if phase == Routing {
                t.report.route = Route::Unobserved;
            }
            t.advance(now, phase);
        });
    }

    pub(crate) fn core(&self, event: Event) {
        self.phase(match event {
            Event::Labels => Labels,
            Event::Input => Input,
            Event::Embed => EmbedQuery,
            Event::Vector => VectorSearch,
            Event::Sparql => Sparql,
            Event::VectorCount => VectorCount,
            Event::Rank => Rank,
            Event::Candidates => Candidates,
            Event::Serialize => Serialization,
            Event::Lookup(which) => {
                self.update(|t, _| {
                    t.report.cache = match which {
                        Lookup::Hit => Cache::Hit,
                        Lookup::CatchUp => Cache::CatchUp,
                        Lookup::ScanCold => Cache::Cold,
                        Lookup::ScanUncertified => Cache::Uncertified,
                        Lookup::ScanDisabled => Cache::Disabled,
                        Lookup::ScanInTransaction => Cache::InTransaction,
                        Lookup::ScanKeyError => Cache::KeyError,
                    };
                });
                return;
            }
        });
    }

    pub(crate) fn receive(&self, header: Option<&str>) {
        self.update(|t, _| {
            if let Some(raw) = header {
                t.worker = serde_json::from_str(raw).ok();
                if t.worker.is_none() {
                    t.report.valid = false;
                }
            }
        });
    }

    pub(crate) fn finish(&self) -> Report {
        let mut t = self.inner.lock();
        let now = self.start.elapsed().as_nanos() as u64;
        t.advance(now, Egress);
        t.sealed = true;
        let mut report = std::mem::take(&mut t.report);
        report.total_ns = now;
        if let Some(worker) = t.worker.take() {
            report.include(worker);
        }
        report.valid &= report.reconciles();
        report
    }
}

impl Report {
    pub(crate) fn elapsed(&self) -> std::time::Duration {
        std::time::Duration::from_nanos(self.total_ns)
    }
}

#[path = "resolve_metrics.rs"]
pub(crate) mod metrics;
#[cfg(test)]
#[path = "resolve_profile_tests.rs"]
mod tests;
