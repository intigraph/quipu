//! Exclusive wall times for one synchronous central read on its worker.
use std::{cell::RefCell, collections::BTreeMap, time::Instant};

struct Clock {
    since: Instant,
    phase: &'static str,
    nanos: BTreeMap<&'static str, u64>,
}

impl Clock {
    fn advance(&mut self, next: &'static str, now: Instant) {
        let elapsed = (now - self.since).as_nanos();
        *self.nanos.entry(self.phase).or_default() += u64::try_from(elapsed).unwrap_or(u64::MAX);
        self.phase = next;
        self.since = now;
    }
}

thread_local! {
    static ACTIVE: RefCell<Option<Clock>> = const { RefCell::new(None) };
}

/// Switch intervals at the same instant, accumulating repeated phases.
pub fn enter(phase: &'static str) {
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(clock) = slot {
            clock.advance(phase, Instant::now());
        }
    });
}

/// Measure from observation creation through worker completion. Restore the
/// previous clock even on unwind so a reused worker cannot inherit a query.
pub fn measure<T>(
    started: Instant,
    work: impl FnOnce() -> T,
) -> (T, Instant, BTreeMap<&'static str, u64>) {
    struct Restore(Option<Clock>);
    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.set(self.0.take());
        }
    }
    let _restore = Restore(ACTIVE.replace(Some(Clock {
        since: started,
        phase: "pre_worker",
        nanos: BTreeMap::new(),
    })));
    enter("capture");
    let output = work();
    let end = Instant::now();
    let mut clock = ACTIVE.take().expect("active read clock");
    clock.advance("done", end);
    (output, end, clock.nanos)
}
