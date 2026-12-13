//! Admission and telemetry ownership follow the actual blocking closure.
use super::{AdmissionStamp, AppError, WriteWaitGuard, reject_expired_write};
use crate::base::blocking_pretracked;

pub(super) async fn admit_tracked<T, F>(
    admission: &'static tokio::sync::Semaphore,
    kind: &'static str,
    deadline: Option<quipu::time::Deadline>,
    started: std::time::Instant,
    stamp: Option<AdmissionStamp>,
    f: F,
    registry: std::sync::Arc<quipu::metrics::inflight::Registry>,
) -> Result<T, AppError>
where
    F: FnOnce() -> Result<T, AppError> + Send + 'static,
    T: Send + 'static,
{
    // aegis-69x: when read shedding is armed, a sheddable read either gets a
    // permit within its wait or is refused with 429 before it runs. OFF (the
    // default) yields no policy and the original acquisition is unchanged.
    let shed_policy = if super::shed::sheddable(kind) {
        super::shed::policy()
    } else {
        None
    };
    let queue = if kind == "heavy-read" {
        super::shed::Queue::HeavyShared
    } else {
        super::shed::Queue::Ordinary
    };
    let Some(permit) = super::shed::acquire(shed_policy, queue, admission, deadline, started)
        .await
        .map_err(AppError::from)?
    else {
        return admit_tracked_permit(
            admission.acquire(),
            kind,
            deadline,
            started,
            stamp,
            f,
            registry,
        )
        .await;
    };
    let priority = super::shed::current_priority();
    admit_tracked_permit(
        std::future::ready(Ok(permit)),
        kind,
        deadline,
        started,
        stamp,
        move || {
            // A blocking worker may have been unavailable after both permits
            // were granted. Do not charge that delay as service or run stale work.
            if queue == super::shed::Queue::HeavyShared
                && shed_policy.is_some_and(|p| p.expired(started, deadline))
            {
                return Err(queue
                    .refuse(
                        super::shed::ShedReason::NormalWait,
                        priority,
                        started,
                        admission,
                    )
                    .into());
            }
            let _serving = super::shed::InService::start();
            let ran = std::time::Instant::now();
            let result = f();
            super::shed::record_service(ran.elapsed());
            result
        },
        registry,
    )
    .await
}

/// Dynamic owners retain an owned permit rather than borrowing the legacy
/// static semaphore. Everything after acquisition follows the same path.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) async fn admit_tracked_owned<T, F>(
    admission: std::sync::Arc<tokio::sync::Semaphore>,
    kind: &'static str,
    deadline: Option<quipu::time::Deadline>,
    started: std::time::Instant,
    stamp: Option<AdmissionStamp>,
    f: F,
    registry: std::sync::Arc<quipu::metrics::inflight::Registry>,
) -> Result<T, AppError>
where
    F: FnOnce() -> Result<T, AppError> + Send + 'static,
    T: Send + 'static,
{
    admit_tracked_permit(
        admission.acquire_owned(),
        kind,
        deadline,
        started,
        stamp,
        f,
        registry,
    )
    .await
}

pub(super) async fn admit_tracked_permit<T, F, A, P>(
    acquire: A,
    kind: &'static str,
    deadline: Option<quipu::time::Deadline>,
    started: std::time::Instant,
    stamp: Option<AdmissionStamp>,
    f: F,
    registry: std::sync::Arc<quipu::metrics::inflight::Registry>,
) -> Result<T, AppError>
where
    F: FnOnce() -> Result<T, AppError> + Send + 'static,
    T: Send + 'static,
    A: std::future::Future<Output = Result<P, tokio::sync::AcquireError>> + Send,
    P: Send + 'static,
{
    let lane = match kind {
        "write" => quipu::metrics::inflight::Lane::Write,
        "point-read" => quipu::metrics::inflight::Lane::PointRead,
        _ => quipu::metrics::inflight::Lane::Read,
    };
    let work = registry.start(lane, quipu::metrics::inflight::Phase::Waiting);
    let acquired = if matches!(kind, "point-read" | "episode-read" | "heavy-read") {
        if let Some(deadline) = deadline {
            let remaining = deadline.remaining_millis();
            let limit_ms = u128::from(remaining) + started.elapsed().as_millis();
            tokio::time::timeout(std::time::Duration::from_millis(remaining), acquire)
                .await
                .map_err(|_| {
                    if kind == "episode-read" {
                        AppError::from(deadline.request_timeout())
                    } else {
                        AppError::from(quipu::Error::RequestTimeout {
                            elapsed_ms: started.elapsed().as_millis(),
                            limit_ms,
                        })
                    }
                })?
        } else {
            acquire.await
        }
    } else {
        acquire.await
    };
    let permit = acquired.map_err(|_| {
        AppError::from(quipu::Error::InvalidValue(format!(
            "{kind} admission is closed"
        )))
    })?;
    if let Some(stamp) = stamp {
        let _ = stamp.set(std::time::Instant::now());
    }
    blocking_pretracked(move || {
        let _permit = permit;
        work.activate();
        let _work = work;
        // Held across `f()` and restored on drop: blocking threads are pooled
        // and reused, so a leaked deadline would be inherited by an unrelated
        // later request on the same thread.
        let _deadline = quipu::time::set_request_deadline(deadline);
        let _wait = WriteWaitGuard::start((kind == "write").then_some(started));
        if kind == "write" {
            reject_expired_write()?;
        }
        f()
    })
    .await
}
