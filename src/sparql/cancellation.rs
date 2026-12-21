//! Cooperative cancellation for a single synchronous read. Only its worker
//! polls the signal, so no connection handle can outlive a pool checkout.

use std::cell::RefCell;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

const REQUESTED: u8 = 1;
const STOPPED: u8 = 2;

/// A fresh signal per request. Clones refer to the same read.
#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicU8>);

thread_local! {
    static CURRENT: RefCell<Option<Cancellation>> = const { RefCell::new(None) };
}

struct Restore(Option<Cancellation>);

impl Drop for Restore {
    fn drop(&mut self) {
        CURRENT.replace(self.0.take());
    }
}

impl Cancellation {
    /// Ask the worker to stop at its next checkpoint.
    pub fn cancel(&self) {
        self.0.fetch_max(REQUESTED, Ordering::Relaxed);
    }

    /// Install only on the synchronous worker, restoring its prior state
    /// even on panic or early return.
    pub fn scope<T>(self, work: impl FnOnce() -> T) -> T {
        let _restore = Restore(CURRENT.replace(Some(self)));
        work()
    }
}

pub(super) fn active() -> bool {
    CURRENT.with_borrow(Option::is_some)
}

/// A checkpoint observed the request, as distinct from a late disconnect
/// after the worker had already computed its answer.
pub fn stopped() -> bool {
    CURRENT.with_borrow(|slot| {
        slot.as_ref()
            .is_some_and(|signal| signal.0.load(Ordering::Relaxed) == STOPPED)
    })
}

pub(super) fn interrupt() -> bool {
    CURRENT.with_borrow(|slot| {
        slot.as_ref().is_some_and(|signal| {
            if signal.0.load(Ordering::Relaxed) == 0 {
                return false;
            }
            signal.0.store(STOPPED, Ordering::Relaxed);
            true
        })
    })
}

/// Poll at a read checkpoint outside `SQLite`.
pub fn check() -> crate::error::Result<()> {
    if interrupt() {
        return Err(crate::Error::Store("query cancelled".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sparql::ProgressGuard;

    #[test]
    fn cancellation_is_confined_to_the_worker_and_checkout() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let sum = || {
            conn.query_row(
                "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<10000)
                 SELECT sum(x) FROM n",
                [],
                |row| row.get::<_, i64>(0),
            )
        };
        let signal = Cancellation::default();
        signal.clone().scope(|| {
            let _guard =
                ProgressGuard::install(&conn, crate::time::Deadline::after_millis(30000)).unwrap();
            signal.cancel();
            assert!(!stopped());
            assert_eq!(
                sum().unwrap_err().sqlite_error_code(),
                Some(rusqlite::ErrorCode::OperationInterrupted)
            );
            assert!(stopped());
            Cancellation::default().scope(|| assert!(check().is_ok()));
            assert!(stopped());
        });
        assert!(!active());
        assert_eq!(sum().unwrap(), 50_005_000);
    }

    #[test]
    fn cancellation_without_a_deadline_reaches_path_and_join_checks() {
        let signal = Cancellation::default();
        signal.clone().scope(|| {
            signal.cancel();
            let ctx = crate::sparql::TemporalContext::default();
            assert!(crate::sparql::path_budget::step(&ctx).is_err());
            assert!(crate::sparql::pattern_util::check_eval_budget(&ctx, 0, 0).is_err());
        });
    }
}
