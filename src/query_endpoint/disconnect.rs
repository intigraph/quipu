//! Tie cancellation to the outer HTTP future. An inner timeout (for
//! example a singleflight follower's retry) is still an ordinary response.

use quipu::sparql::cancellation::Cancellation;

tokio::task_local! {
    static REQUEST: Cancellation;
}

struct OnDrop(Option<Cancellation>);

impl Drop for OnDrop {
    fn drop(&mut self) {
        if let Some(signal) = &self.0 {
            signal.cancel();
        }
    }
}

pub(crate) async fn watch<T>(request: impl Future<Output = T>) -> T {
    let signal = Cancellation::default();
    let mut guard = OnDrop(Some(signal.clone()));
    let result = REQUEST.scope(signal, request).await;
    guard.0 = None;
    result
}

pub(crate) fn worker<T>(work: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let signal = REQUEST.try_with(Clone::clone).ok();
    move || match signal {
        Some(signal) => signal.scope(work),
        None => work(),
    }
}
