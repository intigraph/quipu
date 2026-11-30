//! Inert, explicitly scoped resolve diagnostics for a private synthetic probe.
//! Fixed phase names only; no request names, properties, IRIs or hashes.
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{cell::RefCell, sync::Arc, time::Instant};
#[derive(Clone, Default)]
#[doc(hidden)]
pub struct Trace(Arc<Mutex<Data>>);
#[derive(Default)]
struct Data {
    phases: Vec<(&'static str, u64)>,
    cache: Option<&'static str>,
    provider: Option<bool>,
}
thread_local! { static ACTIVE: RefCell<Option<Trace>> = const { RefCell::new(None) }; }
struct Scope(Option<Trace>);
impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.with(|a| *a.borrow_mut() = self.0.take());
    }
}
#[doc(hidden)]
pub struct Timer {
    trace: Trace,
    name: &'static str,
    start: Instant,
}
impl Drop for Timer {
    fn drop(&mut self) {
        self.trace.record(self.name, self.start.elapsed());
    }
}
#[doc(hidden)]
pub fn phase(name: &'static str) -> Option<Timer> {
    ACTIVE.with(|a| {
        a.borrow().as_ref().map(|trace| Timer {
            trace: trace.clone(),
            name,
            start: Instant::now(),
        })
    })
}
#[doc(hidden)]
pub fn cache(outcome: &'static str) {
    ACTIVE.with(|a| {
        if let Some(t) = a.borrow().as_ref() {
            t.0.lock().cache = Some(outcome);
        }
    });
}
#[doc(hidden)]
pub fn provider(present: bool) {
    ACTIVE.with(|a| {
        if let Some(t) = a.borrow().as_ref() {
            t.0.lock().provider = Some(present);
        }
    });
}
impl Trace {
    #[doc(hidden)]
    pub fn scope<T>(&self, work: impl FnOnce() -> T) -> T {
        let old = ACTIVE.with(|a| a.replace(Some(self.clone())));
        let _scope = Scope(old);
        work()
    }
    #[doc(hidden)]
    pub fn record(&self, name: &'static str, duration: std::time::Duration) {
        self.0
            .lock()
            .phases
            .push((name, u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)));
    }
    #[doc(hidden)]
    pub fn report(&self, total: std::time::Duration) -> Value {
        let data = self.0.lock();
        let mut phases = serde_json::Map::new();
        for (name, ns) in &data.phases {
            let old = phases.get(*name).and_then(Value::as_u64).unwrap_or(0);
            phases.insert((*name).into(), json!(old + ns));
        }
        let accounted: u64 = data.phases.iter().map(|(_, ns)| *ns).sum();
        let total = u64::try_from(total.as_nanos()).unwrap_or(u64::MAX);
        json!({"event":"private_resolve_trace", "phase_ns":phases,"outer_ns":total,"accounted_ns":accounted,"uncovered_ns":total.checked_sub(accounted),"accounting_overlap":accounted>total,"cache_outcome":data.cache,"provider_present":data.provider,"stage_cpu_ns":Value::Null})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_resolve_trace_scope_is_inert_and_restored_after_error() {
        assert!(phase("embedding").is_none());
        let trace = Trace::default();
        let result: Result<(), ()> = trace.scope(|| {
            let _phase = phase("embedding");
            cache("scan_cold");
            Err(())
        });
        assert!(result.is_err());
        assert!(phase("embedding").is_none());
        let report = trace.report(std::time::Duration::from_secs(1));
        assert!(report["phase_ns"]["embedding"].is_u64());
        assert_eq!(report["cache_outcome"], "scan_cold");
        assert!(report["stage_cpu_ns"].is_null());
        assert!(!report.to_string().contains("properties"));
    }
}
