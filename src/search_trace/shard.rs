//! Opt-in phase observations owned by the shard coordinator, even on timeout.
use super::*;

#[derive(Clone)]
pub(crate) struct Trace(Option<State>, crate::metrics::search_phases::Context);

impl Trace {
    pub(crate) fn new(input: &Value) -> Self {
        Self(
            (input["explain"] == true).then(|| Arc::new(Mutex::new([None; PHASES.len()]))),
            crate::metrics::search_phases::Context::capture(),
        )
    }

    pub(crate) fn run<T>(&self, work: impl FnOnce() -> T) -> T {
        let Some(state) = &self.0 else {
            return self.1.run(work);
        };
        let previous = ACTIVE.with(|active| active.replace(Some(state.clone())));
        let _scope = Scope(previous);
        self.1.run(work)
    }

    pub(crate) fn annotate(&self, coverage: &mut Value) {
        if let Some(state) = &self.0 {
            let values = state.lock();
            // The coordinator loads prefixes after every shard has finished, so
            // no shard can own that phase.
            coverage["phase_ms"] = PHASES
                .iter()
                .filter(|p| !matches!(p, Phase::PrefixLoad))
                .map(|p| (p.label().to_owned(), json!(values[*p as usize])))
                .collect::<serde_json::Map<_, _>>()
                .into();
        }
    }
}
