//! Bounded nonce retention on writable primaries only.
use super::super::SharedStore;

pub(super) fn spawn(store: &SharedStore, batch: usize) -> Option<tokio::task::JoinHandle<()>> {
    if batch == 0 {
        return None;
    }
    let store = store.clone();
    Some(tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let store = store.clone();
            let result = tokio::task::spawn_blocking(move || {
                store.lock().attestation_prune_nonces_batch(
                    quipu::time::epoch_secs(),
                    quipu::session_attestation::ATTESTATION_SKEW_SECS,
                    batch,
                )
            })
            .await;
            match result {
                Ok(Ok(0)) => {}
                Ok(Ok(n)) => eprintln!("attestation: pruned {n} expired nonce(s)"),
                Ok(Err(e)) => eprintln!("attestation: nonce prune failed: {e}"),
                Err(e) => {
                    eprintln!("attestation: nonce prune worker stopped: {e}");
                    return;
                }
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quipu::session_attestation::AttestationBindings;

    fn fixture() -> SharedStore {
        let store = quipu::Store::open_in_memory().unwrap();
        for nonce in ["old-a", "old-b"] {
            store.consume_nonce("example-session", nonce, 1).unwrap();
        }
        std::sync::Arc::new(crate::StoreHandle::writer_only(store))
    }

    #[test]
    fn disabled_worker_never_spawns() {
        let store = fixture();
        assert!(spawn(&store, 0).is_none());
        assert!(
            store
                .lock()
                .attestation_nonce_spent("example-session", "old-a")
                .unwrap()
        );
    }

    #[tokio::test]
    async fn scheduled_first_pass_is_bounded() {
        let store = fixture();
        let task = spawn(&store, 1).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let guard = store.lock();
                let remaining = ["old-a", "old-b"]
                    .into_iter()
                    .filter(|nonce| {
                        guard
                            .attestation_nonce_spent("example-session", nonce)
                            .unwrap()
                    })
                    .count();
                drop(guard);
                if remaining == 1 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        task.abort();
    }
}
