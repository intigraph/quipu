//! Time-expiry sweep on writable primaries only (`src/store/lapse.rs`).
use super::super::SharedStore;

/// How often passed `quipu:expiresAt` deadlines are turned into events.
const TICK_SECS: u64 = 60;
/// Events appended per pass at most; the rest wait for the next tick.
const MAX_PER_PASS: usize = 500;

pub(super) fn spawn(store: &SharedStore) -> tokio::task::JoinHandle<()> {
    let store = store.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(TICK_SECS));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let store = store.clone();
            let result = tokio::task::spawn_blocking(move || {
                store
                    .lock()
                    .emit_lapses(&quipu::time::now_iso(), MAX_PER_PASS)
            })
            .await;
            match result {
                Ok(Ok(s)) if s.emitted == 0 && s.unparseable == 0 => {}
                Ok(Ok(s)) => eprintln!(
                    "lapse: emitted {} entity.lapsed event(s); {} unparseable expiresAt value(s)",
                    s.emitted, s.unparseable
                ),
                Ok(Err(e)) => eprintln!("lapse: sweep failed: {e}"),
                Err(e) => {
                    eprintln!("lapse: sweep worker stopped: {e}");
                    return;
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scheduled_first_pass_emits_a_passed_deadline() {
        let mut store = quipu::Store::open_in_memory().unwrap();
        let datum = quipu::store::Datum {
            entity: store.intern("http://example.org/pr/1").unwrap(),
            attribute: store.intern(quipu::store::lapse::EXPIRES_AT).unwrap(),
            value: quipu::Value::Str("2020-01-01T00:00:00Z".into()),
            valid_from: "2019-12-30T00:00:00Z".into(),
            valid_to: None,
            op: quipu::Op::Assert,
        };
        store
            .transact(&[datum], "2019-12-30T00:00:00Z", None, None)
            .unwrap();
        let store: SharedStore = std::sync::Arc::new(crate::StoreHandle::writer_only(store));
        let task = spawn(&store);
        let types = [quipu::store::lapse::LAPSE_EVENT.to_string()];
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let n = store
                    .lock()
                    .events_after(0, 10, Some(&types), None)
                    .unwrap()
                    .len();
                if n == 1 {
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
