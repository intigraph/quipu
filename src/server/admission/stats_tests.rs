//! Exercise the real /stats handler with isolated process-wide admission.
use super::*;
use axum::extract::State;
use std::{sync::Arc, time::Duration};

#[test]
fn stats_uses_cancellable_read_admission() {
    const CHILD: &str = "QUIPU_WLT_STATS_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "stats_uses_cancellable_read_admission",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    // Other server tests cannot change this child's global permit count.
    init_read_admission(1);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (_dir, handle) = crate::tests::pooled_handle(2);
        let store = Arc::new(handle);
        let held = read_admission().acquire().await.unwrap();
        let mut queued = tokio::spawn(super::super::base::stats(State(store.clone())));
        let premature = tokio::time::timeout(Duration::from_millis(200), &mut queued).await;
        drop(held); // Always release before asserting the RED condition.
        let response = match premature {
            Ok(result) => {
                drop(result.unwrap().unwrap());
                panic!("/stats bypassed exhausted read admission (aegis-wlt)");
            }
            Err(_) => tokio::time::timeout(Duration::from_secs(5), queued)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
        };
        // Positive control: both released and uncontended requests answer.
        assert!(response.0["facts"].is_number());
        let free = tokio::time::timeout(
            Duration::from_secs(5),
            super::super::base::stats(State(store)),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(response.0["facts"], free.0["facts"]);
    });
}
