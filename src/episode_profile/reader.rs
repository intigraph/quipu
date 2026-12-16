//! Exclusive steps inside the `reader_preparation` phase of `/episode`.
//!
//! The request phase histogram reports reader preparation as one total. These
//! steps divide it, so a slow batch can be attributed to the reader pool,
//! frozen-layer sync, query embedding, the vector scan, label matching or
//! snapshot admission. Timers are thread-local and only read the clock inside
//! [`observe`]; library callers and writer paths pay nothing.
use std::{cell::RefCell, time::Instant};

/// Fixed labels: payload values can never introduce a step series.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Step {
    /// Waiting for a pooled reader connection.
    PoolWait,
    /// Bringing the reader's mounted frozen layers up to date.
    AttachmentSync,
    /// Query embedding inference for each node's resolution text.
    Embedding,
    /// The batched brute-force vector scan, including candidate metadata.
    VectorScan,
    /// Label index loading and per-node candidate matching and selection.
    Matching,
    /// Snapshot SHACL admission preparation.
    Admission,
    /// Everything else: parsing, vocabulary checks and snapshot setup.
    Other,
}

impl Step {
    /// Every step, in exposition order.
    pub const ALL: [Self; 7] = [
        Self::PoolWait,
        Self::AttachmentSync,
        Self::Embedding,
        Self::VectorScan,
        Self::Matching,
        Self::Admission,
        Self::Other,
    ];

    /// The metric label.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::PoolWait => "pool_wait",
            Self::AttachmentSync => "attachment_sync",
            Self::Embedding => "embedding",
            Self::VectorScan => "vector_scan",
            Self::Matching => "matching",
            Self::Admission => "admission",
            Self::Other => "other",
        }
    }
}

/// Seconds per step, indexed by `Step as usize`.
pub type Seconds = [f64; Step::ALL.len()];

thread_local! { static CURRENT: RefCell<Option<Seconds>> = const { RefCell::new(None) }; }

/// Adds its lifetime to one step when dropped. Steps must not nest.
#[must_use]
pub struct Timer {
    step: Step,
    started: Option<Instant>,
}

/// Time one step if this thread is inside [`observe`].
pub fn step(step: Step) -> Timer {
    Timer {
        step,
        started: CURRENT.with(|c| c.borrow().is_some()).then(Instant::now),
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        if let Some(started) = self.started {
            let elapsed = started.elapsed().as_secs_f64();
            CURRENT.with(|c| {
                if let Some(seconds) = c.borrow_mut().as_mut() {
                    seconds[self.step as usize] += elapsed;
                }
            });
        }
    }
}

/// Run `work` with step timing, returning its result and the steps. Time not
/// covered by a step is `other`, so the steps sum to the observed duration.
pub fn observe<T>(work: impl FnOnce() -> T) -> (T, Seconds) {
    struct Restore(Option<Seconds>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            CURRENT.with(|c| *c.borrow_mut() = previous);
        }
    }
    let started = Instant::now();
    let restore = Restore(CURRENT.with(|c| c.replace(Some([0.; Step::ALL.len()]))));
    let result = work();
    let mut seconds = CURRENT
        .with(|c| c.borrow_mut().take())
        .unwrap_or([0.; Step::ALL.len()]);
    drop(restore);
    let covered: f64 = seconds.iter().sum();
    seconds[Step::Other as usize] = (started.elapsed().as_secs_f64() - covered).max(0.);
    (result, seconds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn steps_partition_the_observed_time_and_restore_the_caller() {
        assert!(
            step(Step::Embedding).started.is_none(),
            "inactive outside observe"
        );
        let ((), seconds) = observe(|| {
            {
                let _scan = step(Step::VectorScan);
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(10));
        });
        assert!(seconds[Step::VectorScan as usize] >= 0.02);
        assert!(seconds[Step::Other as usize] >= 0.01);
        assert_eq!(seconds[Step::Embedding as usize], 0.);
        assert!(CURRENT.with(|c| c.borrow().is_none()));
        let _ = std::panic::catch_unwind(|| observe(|| panic!("fixture")));
        assert!(CURRENT.with(|c| c.borrow().is_none()));
    }
}
