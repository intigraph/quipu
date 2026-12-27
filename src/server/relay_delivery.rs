use super::*;

pub(super) async fn apply(
    store: &SharedStore,
    relay: &Arc<Relay>,
    event: String,
    data: String,
) -> Option<(Outcome, Option<i64>)> {
    deliver(store, relay, vec![(event, data)]).await
}

async fn deliver(
    store: &SharedStore,
    relay: &Arc<Relay>,
    frames: Vec<(String, String)>,
) -> Option<(Outcome, Option<i64>)> {
    let (writer, applying) = (store.clone(), relay.clone());
    let applied = crate::base::blocking(move || {
        let mut writer = writer.writer.lock();
        let mut applier = applying.applier.lock();
        let mut outcome = Outcome::Idle;
        for (event, data) in frames {
            outcome = applier.apply_frame(&mut writer, &event, &data, applying.now_ms())?;
            if !matches!(outcome, Outcome::Applied { .. } | Outcome::Duplicate) {
                break;
            }
        }
        if matches!(
            outcome,
            Outcome::Rebootstrap { .. } | Outcome::Revoked { .. } | Outcome::Stopped { .. }
        ) {
            applying.failed.store(true, Ordering::Release);
        }
        let coverage = applier.coverage();
        Ok((outcome, coverage))
    })
    .await;
    let Ok((outcome, coverage)) = applied else {
        relay.failed.store(true, Ordering::Release);
        return None;
    };
    Some((outcome, coverage))
}

/// One upstream session, until it ends or a frame says to stop.
pub(super) async fn follow(store: &SharedStore, relay: &Arc<Relay>) {
    let request = request(relay);
    let Some(mut chunks) = relay.upstream.open(request).await else {
        return;
    };
    use quipu::replicate_wire::event::{COVERAGE, TX, TX_COMMIT};
    let mut tail = false;
    let mut pending = Vec::new();
    let mut bytes = 0;
    let mut events = SseParser::default();
    while let Some(chunk) = chunks.next().await {
        for (event, data) in events.push(&chunk) {
            // Keep the last verified view readable until the signed barrier.
            // Bound buffering during catch-up. Longer pages use the original
            // fail-closed coverage check until the next complete page.
            if tail
                && matches!(event.as_str(), TX | TX_COMMIT)
                && pending.len() < 256
                && data.len() <= 1024 * 1024 - bytes
            {
                bytes += data.len();
                pending.push((event, data));
                continue;
            }
            let barrier = event == COVERAGE;
            pending.push((event, data));
            bytes = 0;
            let Some((outcome, coverage)) =
                deliver(store, relay, std::mem::take(&mut pending)).await
            else {
                return;
            };
            tail = barrier && relay.upstream.requests_shapes() && coverage.is_some();
            match outcome {
                Outcome::ProofAccepted { t_send_ms } => {
                    if let Some(watermark) = coverage {
                        relay.proofs.send_replace(Some((t_send_ms, watermark)));
                    }
                }
                // Reconnect from the cursor; a stopped, revoked or replaced
                // source answers the same on every later frame.
                Outcome::Resume { .. } | Outcome::Refused { .. } => return,
                // The lineage ended for the children too: the applier recorded
                // it, so wake their producers to send epoch_end now rather than
                // at their next heartbeat.
                Outcome::Rebootstrap { .. } | Outcome::Revoked { .. } | Outcome::Stopped { .. } => {
                    store.commit_wake.send_replace(());
                    return;
                }
                _ => {}
            }
        }
    }
}
