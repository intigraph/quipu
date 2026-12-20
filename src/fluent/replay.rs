//! A snapshot walk in source order. Keep only the newest producing event
//! per input: derived Latest compares the greatest order in each provenance
//! set, and the feed never emits provenance itself.
use super::{ProjectedChanges, Projection};
use crate::Result;
use crate::fluent::{Current, Log, Observation, Order, Policy, Registry, Scalar, integer, invalid};
use std::collections::{BTreeMap, BTreeSet};

struct Input {
    policy: Policy,
    values: BTreeSet<Scalar>,
    sum: i128,
    producer: Option<String>,
}

impl Input {
    fn apply(&mut self, event: &Observation) -> Result<()> {
        match self.policy {
            Policy::Set => {
                self.values.insert(event.value.clone());
            }
            Policy::Sum => {
                self.sum = self
                    .sum
                    .checked_add(i128::from(integer(event)?))
                    .ok_or_else(|| invalid("integer sum overflow"))?;
                // An out-of-range prefix has no projection, but later
                // increments can bring the exact total back into range.
                self.values.clear();
                if let Ok(n) = i64::try_from(self.sum) {
                    self.values.insert(Scalar::Integer(n));
                }
            }
            Policy::Max | Policy::Latest => {
                if self.policy == Policy::Max
                    && self.values.last().is_some_and(|v| v > &event.value)
                {
                    return Ok(());
                }
                self.values.clear();
                self.values.insert(event.value.clone());
            }
        }
        self.producer = Some(event.order.event.clone());
        Ok(())
    }
}

/// Owned replay of one immutable snapshot. Drop it after the final page.
pub struct FluentReplay {
    registry: Registry,
    log: Log,
    fluent: String,
    inputs: BTreeMap<String, Input>,
    orders: std::iter::Peekable<std::vec::IntoIter<Order>>,
    head: i64,
    scanned: u64,
    last: Projection,
    #[cfg(test)]
    applied: usize,
}

impl FluentReplay {
    pub(super) fn new(
        registry: Registry,
        mut log: Log,
        fluent: &str,
        after: u64,
        head: i64,
    ) -> Result<Self> {
        let inputs: BTreeMap<_, _> = registry
            .inputs(fluent)?
            .into_iter()
            .map(|(name, policy)| {
                (
                    name,
                    Input {
                        policy,
                        values: BTreeSet::new(),
                        sum: 0,
                        producer: None,
                    },
                )
            })
            .collect();
        log.events
            .retain(|_, event| inputs.contains_key(&event.fluent));
        let mut orders: Vec<_> = log
            .events
            .values()
            .map(|event| event.order.clone())
            .collect();
        orders.sort_unstable();
        let mut replay = Self {
            registry,
            log,
            fluent: fluent.into(),
            inputs,
            orders: orders.into_iter().peekable(),
            head,
            scanned: after,
            last: None,
            #[cfg(test)]
            applied: 0,
        };
        replay.advance(after)?;
        replay.last = replay.value();
        Ok(replay)
    }

    fn advance(&mut self, through: u64) -> Result<()> {
        while let Some(order) = self.orders.next_if(|order| order.tx <= through) {
            let event = &self.log.events[&order.event];
            self.inputs
                .get_mut(&event.fluent)
                .expect("indexed input")
                .apply(event)?;
            #[cfg(test)]
            {
                self.applied += 1;
            }
        }
        Ok(())
    }

    fn value(&self) -> Projection {
        let mut cache = BTreeMap::new();
        for (name, input) in &self.inputs {
            if input.values.is_empty() {
                return None;
            }
            cache.insert(
                name.clone(),
                Current {
                    values: input.values.clone(),
                    produced_by: [input.producer.clone()?].into(),
                },
            );
        }
        if cache.is_empty() {
            return None;
        }
        self.registry
            .evaluate(&self.fluent, &self.log, &mut cache, &mut 1024)
            .ok()
            .map(|current| current.values)
    }

    /// Advance by at most `budget` distinct input transactions.
    pub fn page(&mut self, budget: usize) -> Result<ProjectedChanges> {
        self.walk(budget, budget)
    }

    /// Stop at the first changed value or after `budget` input transactions.
    /// An empty, incomplete result means the caller can yield before continuing.
    pub fn next_change(&mut self, budget: usize) -> Result<ProjectedChanges> {
        self.walk(budget, 1)
    }

    fn walk(&mut self, budget: usize, change_limit: usize) -> Result<ProjectedChanges> {
        let mut changes = Vec::new();
        for _ in 0..budget {
            let Some(tx) = self.orders.peek().map(|order| order.tx) else {
                break;
            };
            self.advance(tx)?;
            self.scanned = tx;
            let value = self.value();
            if value != self.last {
                changes.push((transaction(tx)?, value.clone()));
                self.last = value;
                if changes.len() == change_limit {
                    break;
                }
            }
        }
        let complete = self.orders.peek().is_none();
        Ok(ProjectedChanges {
            changes,
            scanned: if complete {
                self.head
            } else {
                transaction(self.scanned)?
            },
            complete,
        })
    }
}

fn transaction(tx: u64) -> Result<i64> {
    i64::try_from(tx).map_err(|_| invalid("transaction out of range"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fluent::{Binding, Declaration, Observable};

    fn registry(policy: Policy) -> Registry {
        let mut registry = Registry::new("urn:graph").unwrap();
        for name in ["urn:a", "urn:b"] {
            registry
                .declare(
                    name,
                    Binding {
                        graph: "urn:graph".into(),
                        subject: name.into(),
                        declaration: Declaration {
                            shape: "urn:shape".into(),
                            predicate: "urn:value".into(),
                            policy,
                        },
                    },
                )
                .unwrap();
        }
        registry
            .register(Observable {
                graph: "urn:graph".into(),
                name: "urn:derived".into(),
                observes: ["urn:a".into(), "urn:b".into()].into(),
                computed_by: Policy::Latest,
            })
            .unwrap();
        registry
    }

    fn append(log: &mut Log, name: &str, tx: u64, n: i64) {
        log.append(Observation {
            fluent: name.into(),
            order: Order {
                tx,
                writer: "urn:writer".into(),
                event: format!("{name}:{tx}"),
            },
            as_of: "2026-01-01T00:00:00Z".into(),
            recorded_on: "2026-01-01T00:00:00Z".into(),
            value: Scalar::Integer(n),
        })
        .unwrap();
    }

    #[test]
    fn replay_applies_each_relevant_observation_once_across_pages() {
        let mut log = Log::default();
        for tx in 1..=4096 {
            append(&mut log, if tx % 2 == 0 { "urn:a" } else { "urn:b" }, tx, 1);
        }
        let mut replay = FluentReplay::new(registry(Policy::Sum), log, "urn:a", 512, 4097).unwrap();
        assert_eq!(replay.applied, 256);
        let mut count = 0;
        loop {
            let page = replay.page(256).unwrap();
            count += page.changes.len();
            if page.complete {
                assert_eq!(page.scanned, 4097);
                break;
            }
        }
        assert_eq!(count, 1792);
        assert_eq!(replay.applied, 2048);
    }

    #[test]
    fn resumed_set_stops_at_each_change_and_bounds_unchanged_work() {
        let mut log = Log::default();
        for tx in 1..=512 {
            append(&mut log, "urn:a", tx, tx as i64);
        }
        for tx in 513..=768 {
            append(&mut log, "urn:a", tx, 1);
        }
        append(&mut log, "urn:a", 769, 769);
        let mut replay = FluentReplay::new(registry(Policy::Set), log, "urn:a", 256, 770).unwrap();
        for tx in 257..=512 {
            let step = replay.next_change(256).unwrap();
            assert_eq!(step.changes.len(), 1);
            assert_eq!(step.scanned, tx);
            assert_eq!(replay.applied, usize::try_from(tx).unwrap());
            assert!(!step.complete);
        }
        let unchanged = replay.next_change(256).unwrap();
        assert!(unchanged.changes.is_empty());
        assert!(!unchanged.complete);
        assert_eq!(unchanged.scanned, 768);
        assert_eq!(replay.applied, 768);
        let last = replay.next_change(256).unwrap();
        assert!(last.complete);
        assert_eq!(last.scanned, 770);
        assert_eq!(last.changes[0].0, 769);
        assert_eq!(replay.applied, 769);
    }

    #[test]
    fn replay_matches_snapshot_projections_at_transaction_boundaries() {
        for policy in [Policy::Sum, Policy::Latest, Policy::Max, Policy::Set] {
            let registry = registry(policy);
            let mut log = Log::default();
            let mut expected = Vec::new();
            let mut last = None;
            for (tx, a, b) in [
                (1, Some(3), None),
                (2, None, Some(5)),
                (3, Some(3), None),
                (4, Some(1), None),
                (5, Some(i64::MAX), Some(2)),
                (6, Some(-9), None),
            ] {
                if let Some(n) = a {
                    append(&mut log, "urn:a", tx, n);
                }
                if let Some(n) = b {
                    append(&mut log, "urn:b", tx, n);
                }
                let value = registry.current("urn:derived", &log).ok().map(|c| c.values);
                if value != last {
                    expected.push((tx as i64, value.clone()));
                    last = value;
                }
            }
            let mut replay = FluentReplay::new(registry, log, "urn:derived", 0, 6).unwrap();
            assert_eq!(replay.page(6).unwrap().changes, expected, "{policy:?}");
        }
    }
}
