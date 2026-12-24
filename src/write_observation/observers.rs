//! What each post-commit observer cost one committed write.
//!
//! The `hooks` stage bounds every observer together. This splits it: elapsed
//! time, rules woken and tuples written, per observer. An observer's own
//! derived writes notify the observers again, so time is recorded as SELF time:
//! a nested observer is charged for its own work and its caller is not. The
//! observers of one write therefore add up to the time observers took.
//!
//! Costs settle once, when the outermost write has notified every observer:
//! into the metrics registry, into the current [`super::Observation`], and into
//! an enclosing [`collect`]. Only closed observer names, rule ids and counts are
//! kept, never an IRI or a fact.
#![cfg_attr(not(feature = "reactive-reasoner"), allow(dead_code))]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Name of the Datalog reasoner, [`crate::ReactiveReasoner`].
pub const DATALOG: &str = "datalog";
/// Name of the OWL materializer, `ReactiveOwl`.
pub const OWL: &str = "owl";

/// Most rule names kept per write or per process, the overflow name included.
pub const MAX_RULES: usize = 64;
/// Shared name of rules past [`MAX_RULES`] and of ids unfit for a label.
pub const OTHER_RULE: &str = "other";

/// How often one rule was woken, and how often that woke it for nothing.
/// `wakes - skips - failures` is the number of completed evaluations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RuleTally {
    /// Times a write selected the rule for re-evaluation.
    pub wakes: u64,
    /// Wakes that could derive nothing: the rule names a head constant the
    /// store has never seen, has a shape the evaluator does not support, or was
    /// not reached because an earlier rule failed.
    pub skips: u64,
    /// Wakes whose evaluation or write returned an error.
    pub failures: u64,
}

impl RuleTally {
    pub(crate) fn add(&mut self, other: Self) {
        self.wakes += other.wakes;
        self.skips += other.skips;
        self.failures += other.failures;
    }
}

/// What happened to one woken rule.
#[derive(Debug, Clone, Copy)]
pub(crate) enum RuleEvent {
    Woken,
    Skipped,
    Failed,
}

/// Tallies by rule name, never more than [`MAX_RULES`] of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleTallies(BTreeMap<String, RuleTally>);

impl RuleTallies {
    /// The tally of `id`. A rule id is author-chosen text and defaults to the
    /// rule's IRI, so anything but a short plain token becomes [`OTHER_RULE`].
    pub(crate) fn entry(&mut self, id: &str) -> &mut RuleTally {
        let plain = (1..=64).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        let named = self.0.len() - usize::from(self.0.contains_key(OTHER_RULE));
        let fits = plain && (self.0.contains_key(id) || named < MAX_RULES - 1);
        self.0
            .entry(if fits { id } else { OTHER_RULE }.to_owned())
            .or_default()
    }

    pub(crate) fn merge(&mut self, other: &Self) {
        for (id, tally) in &other.0 {
            self.entry(id).add(*tally);
        }
    }

    /// Every tally, by rule name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &RuleTally)> {
        self.0.iter().map(|(id, tally)| (id.as_str(), tally))
    }

    fn names(&self, count: impl Fn(&RuleTally) -> u64) -> Vec<&str> {
        self.iter()
            .filter(|(_, tally)| count(tally) > 0)
            .map(|(id, _)| id)
            .collect()
    }
}

/// One observer's share of a write.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cost {
    /// Time in this observer, without the observers its own writes notified.
    pub elapsed: Duration,
    /// Tuples it asserted.
    pub asserted: u64,
    /// Tuples it retracted.
    pub retracted: u64,
    /// The rules it woke. Empty for an observer without rules.
    pub rules: RuleTallies,
}

/// Costs by observer name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Costs(BTreeMap<&'static str, Cost>);

impl Costs {
    /// The cost of one observer, if it ran.
    #[must_use]
    pub fn get(&self, observer: &str) -> Option<&Cost> {
        self.0.get(observer)
    }

    pub(super) fn merge(&mut self, other: &Self) {
        for (name, cost) in &other.0 {
            let mine = self.0.entry(name).or_default();
            mine.elapsed += cost.elapsed;
            mine.asserted += cost.asserted;
            mine.retracted += cost.retracted;
            mine.rules.merge(&cost.rules);
        }
    }

    /// The `observers` field of a write log line.
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        self.0
            .iter()
            .map(|(name, cost)| {
                let value = serde_json::json!({
                    "elapsed_ms": (cost.elapsed.as_secs_f64() * 1_000_000.0).round() / 1_000.0,
                    "asserted": cost.asserted,
                    "retracted": cost.retracted,
                    "rules_woken": cost.rules.names(|t| t.wakes),
                    "rules_skipped": cost.rules.names(|t| t.skips),
                    "rules_failed": cost.rules.names(|t| t.failures),
                });
                ((*name).to_owned(), value)
            })
            .collect::<serde_json::Map<_, _>>()
            .into()
    }
}

struct Frame {
    observer: &'static str,
    started: Option<Instant>,
    nested: Duration,
}

thread_local! {
    static WRITES: Cell<usize> = const { Cell::new(0) };
    static FRAMES: RefCell<Vec<Frame>> = const { RefCell::new(Vec::new()) };
    static COSTS: RefCell<Costs> = const { RefCell::new(Costs(BTreeMap::new())) };
    static COLLECTED: RefCell<Option<Costs>> = const { RefCell::new(None) };
}

/// Notifying the observers of one committed write; the outermost one settles.
#[must_use]
pub(crate) struct Write(());

/// Enter the notification of one write's observers.
pub(crate) fn write() -> Write {
    WRITES.with(|writes| writes.set(writes.get() + 1));
    Write(())
}

impl Drop for Write {
    fn drop(&mut self) {
        let outer = WRITES.with(|writes| {
            writes.set(writes.get() - 1);
            writes.get()
        });
        if outer > 0 {
            return;
        }
        let costs = COSTS.with(RefCell::take);
        crate::metrics::writes::reactive::observe(&costs);
        super::CURRENT.with(|current| {
            if let Some(observation) = current.borrow().as_ref() {
                observation.add_observers(&costs);
            }
        });
        COLLECTED.with(|collected| {
            if let Some(collected) = collected.borrow_mut().as_mut() {
                collected.merge(&costs);
            }
        });
    }
}

struct Running;

impl Drop for Running {
    fn drop(&mut self) {
        FRAMES.with(|frames| {
            let mut frames = frames.borrow_mut();
            let Some(frame) = frames.pop() else { return };
            let elapsed = frame.started.map_or(Duration::ZERO, |s| s.elapsed());
            if let Some(caller) = frames.last_mut() {
                caller.nested += elapsed;
            }
            charge(frame.observer, |cost| {
                cost.elapsed += elapsed.saturating_sub(frame.nested);
            });
        });
    }
}

/// Run one observer and charge it for its own time.
pub(crate) fn run<T>(observer: &'static str, f: impl FnOnce() -> T) -> T {
    // wasm32-unknown-unknown has no clock: count there, but do not time.
    let started = cfg!(not(target_arch = "wasm32")).then(Instant::now);
    FRAMES.with(|frames| {
        frames.borrow_mut().push(Frame {
            observer,
            started,
            nested: Duration::ZERO,
        });
    });
    let _running = Running;
    f()
}

fn charge(observer: &'static str, f: impl FnOnce(&mut Cost)) {
    COSTS.with(|costs| f(costs.borrow_mut().0.entry(observer).or_default()));
}

/// Charge the running observer; outside one there is no write to charge.
fn charge_running(f: impl FnOnce(&mut Cost)) {
    if let Some(observer) = FRAMES.with(|frames| frames.borrow().last().map(|x| x.observer)) {
        charge(observer, f);
    }
}

/// Count tuples the running observer wrote.
pub(crate) fn tuples(asserted: usize, retracted: usize) {
    charge_running(|cost| {
        cost.asserted += asserted as u64;
        cost.retracted += retracted as u64;
    });
}

/// Count what happened to one rule of the running observer.
pub(crate) fn rule(id: &str, event: RuleEvent) {
    charge_running(|cost| {
        let tally = cost.rules.entry(id);
        match event {
            RuleEvent::Woken => tally.wakes += 1,
            RuleEvent::Skipped => tally.skips += 1,
            RuleEvent::Failed => tally.failures += 1,
        }
    });
}

struct Collecting(Option<Costs>);

impl Drop for Collecting {
    fn drop(&mut self) {
        COLLECTED.with(|collected| collected.replace(self.0.take()));
    }
}

/// Run `f` and return the observer costs of the writes it committed on this
/// thread, for a log line that has no [`super::Observation`].
pub fn collect<T>(f: impl FnOnce() -> T) -> (T, Costs) {
    let _restore =
        Collecting(COLLECTED.with(|collected| collected.replace(Some(Costs::default()))));
    let out = f();
    let costs = COLLECTED.with(RefCell::take).unwrap_or_default();
    (out, costs)
}

#[cfg(test)]
#[path = "observers_tests.rs"]
mod tests;
