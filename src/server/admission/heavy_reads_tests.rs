use super::*;
use std::future::Future;
use std::task::Poll;

fn semaphore(n: usize) -> &'static Semaphore {
    Box::leak(Box::new(Semaphore::new(n)))
}

#[tokio::test]
async fn waiting_heavy_reads_leave_shared_readers_available() {
    let cap = semaphore(1);
    let reads = semaphore(4);
    let held = cap.acquire().await.unwrap();
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let mut pending = Box::pin(read_with(
        cap,
        reads,
        std::time::Instant::now(),
        None,
        None,
        move || {
            let _ = wait.recv_timeout(std::time::Duration::from_secs(3));
            Ok(())
        },
    ));
    std::future::poll_fn(|cx| {
        assert!(pending.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    assert_eq!(
        reads.available_permits(),
        4,
        "class waiter consumed shared admission"
    );
    let cheap = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        admit_with_deadline_observed(reads, "read", None, std::time::Instant::now(), None, || {
            Ok(17)
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(cheap, 17);
    drop(pending);
    drop(held);
    drop(release);
    assert_eq!(cap.available_permits(), 1);
    assert_eq!(reads.available_permits(), 4);
}

#[tokio::test]
async fn same_deadline_covers_class_and_shared_queue() {
    for class_blocked in [true, false] {
        let cap = semaphore(1);
        let reads = semaphore(1);
        let held = if class_blocked {
            cap.acquire().await.unwrap()
        } else {
            reads.acquire().await.unwrap()
        };
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            read_with(
                cap,
                reads,
                std::time::Instant::now(),
                Some(quipu::time::Deadline::after_millis(20)),
                None,
                || -> Result<(), AppError> { panic!("expired query executed") },
            ),
        )
        .await
        .expect("admission ignored deadline");
        assert!(result.is_err());
        drop(held);
        assert_eq!(cap.available_permits(), 1);
        assert_eq!(reads.available_permits(), 1);
    }
}

#[tokio::test]
async fn cancelling_shared_wait_returns_class_capacity_without_running() {
    let cap = semaphore(1);
    let reads = semaphore(1);
    let held = reads.acquire().await.unwrap();
    let mut pending = Box::pin(read_with(
        cap,
        reads,
        std::time::Instant::now(),
        None,
        None,
        || -> Result<(), AppError> { panic!("cancelled waiter ran") },
    ));
    std::future::poll_fn(|cx| {
        assert!(pending.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    assert_eq!(cap.available_permits(), 0);
    drop(pending);
    assert_eq!(cap.available_permits(), 1);
    drop(held);
}

#[tokio::test]
async fn cancellation_of_running_query_keeps_both_permits_until_completion() {
    let cap = semaphore(1);
    let reads = semaphore(4);
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let running = tokio::spawn(read_with(
        cap,
        reads,
        std::time::Instant::now(),
        None,
        None,
        move || {
            let _ = entered.send(());
            wait.recv_timeout(std::time::Duration::from_secs(3))
                .unwrap();
            Ok(())
        },
    ));
    started.await.unwrap();
    running.abort();
    assert!(running.await.unwrap_err().is_cancelled());
    assert_eq!(cap.available_permits(), 0);
    assert_eq!(reads.available_permits(), 3);
    release.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while cap.available_permits() != 1 || reads.available_permits() != 4 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

use super::super::shed::{self, ReadPriority, ShedPolicy, TEST_POLICY};
use std::time::{Duration, Instant};

const ARMED: Option<ShedPolicy> = Some(ShedPolicy {
    wait_ms: 50,
    background_reserve: 1,
});

async fn assert_unstarted(error: AppError) {
    use axum::response::IntoResponse;
    let response = error.into_response();
    assert_eq!(response.status(), 429);
    let retry = response.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert!((2..=30).contains(&retry));
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["code"], "read_not_started");
    assert_eq!(body["read_started"], false);
    assert_eq!(body["retry_after_s"], retry);
}

#[tokio::test]
async fn heavy_burst_sheds_at_class_cap_even_with_no_or_shorter_request_deadline() {
    let cap = semaphore(1);
    let reads = semaphore(2);
    let held = cap.acquire().await.unwrap();
    TEST_POLICY
        .scope(ARMED, async {
            let queued = |deadline| {
                read_with(
                    cap,
                    reads,
                    Instant::now(),
                    deadline,
                    None,
                    || -> Result<(), AppError> { panic!("refused query ran") },
                )
            };
            let (a, b, c) = tokio::time::timeout(Duration::from_secs(1), async {
                tokio::join!(
                    queued(None),
                    queued(Some(quipu::time::Deadline::after_millis(10))),
                    queued(Some(quipu::time::Deadline::after_millis(5000)))
                )
            })
            .await
            .expect("class wait ignored shedding");
            for result in [a, b, c] {
                assert_unstarted(result.unwrap_err()).await;
            }
            assert_eq!(reads.available_permits(), 2);
            drop(held);
            read_with(cap, reads, Instant::now(), None, None, || Ok(()))
                .await
                .unwrap();
        })
        .await;
}

#[tokio::test]
async fn shared_pool_cannot_restart_spent_heavy_budget_even_when_free() {
    let reads = semaphore(1);
    // Simulate time already spent at the class cap, without relying on timer precision.
    let started = Instant::now() - Duration::from_millis(60);
    let result = TEST_POLICY
        .scope(
            ARMED,
            admit_with_deadline_observed(
                reads,
                "heavy-read",
                None,
                started,
                None,
                || -> Result<(), AppError> { panic!("expired admission dispatched") },
            ),
        )
        .await;
    assert_unstarted(result.unwrap_err()).await;
    assert_eq!(reads.available_permits(), 1);
}

#[tokio::test]
async fn heavy_background_skips_busy_class_and_reserves_only_shared_readers() {
    let cap = semaphore(1);
    let reads = semaphore(2);
    TEST_POLICY
        .scope(
            ARMED,
            shed::scope(ReadPriority::Background, async {
                let query = || read_with(cap, reads, Instant::now(), None, None, || Ok(()));
                let held = cap.acquire().await.unwrap();
                let refused = std::future::poll_fn(|cx| {
                    Poll::Ready(std::pin::pin!(query()).as_mut().poll(cx))
                })
                .await;
                assert!(matches!(refused, Poll::Ready(Err(_))));
                drop(held);
                let shared = reads.acquire().await.unwrap();
                assert!(query().await.is_err());
                assert_eq!(cap.available_permits(), 1);
                drop(shared);
                query().await.unwrap();
            }),
        )
        .await;
}

#[test]
fn admitted_heavy_read_expiring_before_worker_start_is_unstarted() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(TEST_POLICY.scope(ARMED, async {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let blocker = tokio::task::spawn_blocking(move || {
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        let cap = semaphore(1);
        let reads = semaphore(1);
        let stamp = AdmissionStamp::default();
        let mut request = std::pin::pin!(read_with(
            cap,
            reads,
            Instant::now(),
            None,
            Some(stamp.clone()),
            || -> Result<(), AppError> { panic!("expired work ran") },
        ));
        std::future::poll_fn(|cx| {
            assert!(request.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        assert!(stamp.get().is_some());
        tokio::time::sleep(Duration::from_millis(80)).await;
        release.send(()).unwrap();
        blocker.await.unwrap();
        assert_unstarted(request.await.unwrap_err()).await;
        assert_eq!(cap.available_permits(), 1);
        assert_eq!(reads.available_permits(), 1);
    }));
}
