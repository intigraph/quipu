//! Push delivery worker. The store lock is held only to prepare batches and
//! to record results (`quipu::store::push_outbox`); every POST runs on its own
//! blocking task with the lock released, so a slow or hanging receiver delays
//! only its own subscription, never a writer.
use std::sync::Arc;
use std::time::Duration;

use quipu::push_signing::{self, SigningKey};
use quipu::store::push::{Delivery, OutboundDelivery, RetryPolicy};

use super::super::SharedStore;

const TICK: Duration = Duration::from_secs(2);

/// Sends one prepared delivery. `Err` is a short reason stored on the outbox
/// row; it must never contain key material.
pub(super) type Poster = Arc<dyn Fn(&OutboundDelivery) -> Result<(), String> + Send + Sync>;

/// Build the worker from config. A configured key that cannot be loaded
/// fails closed: nothing is sent unsigned when signing was asked for.
pub(super) fn spawn(store: &SharedStore, events: &quipu::config::EventsConfig) {
    let key = match &events.push_signing_key_file {
        None => None,
        Some(path) => match SigningKey::from_file(path) {
            Ok(k) => Some(Arc::new(k)),
            Err(e) => {
                eprintln!("push: delivery worker NOT started: {e}");
                return;
            }
        },
    };
    let timeout = Duration::from_secs(events.push_timeout_s.max(1));
    let policy = RetryPolicy {
        max_attempts: events.push_max_attempts.max(1),
        ..RetryPolicy::default()
    };
    let poster: Poster = Arc::new(move |d| http_post(d, key.as_deref(), timeout));
    let store = store.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(TICK).await;
            tick(&store, &poster, &policy).await;
        }
    });
}

/// One pass: prepare (locked), send all batches concurrently (unlocked),
/// then record each result (locked). Returns the recorded outcomes.
pub(super) async fn tick(
    store: &SharedStore,
    poster: &Poster,
    policy: &RetryPolicy,
) -> Vec<(String, Delivery)> {
    let prep_store = store.clone();
    let prepared = tokio::task::spawn_blocking(move || {
        let guard = prep_store.lock();
        quipu::store::push::prepare_deliveries(&guard, now_epoch())
    })
    .await;
    let prepared = match prepared {
        Ok(Ok(p)) => p,
        Ok(Err(e)) => {
            eprintln!("push: prepare failed: {e}");
            return Vec::new();
        }
        Err(e) => {
            eprintln!("push: prepare task failed: {e}");
            return Vec::new();
        }
    };
    let sends = prepared.into_iter().map(|d| {
        let poster = poster.clone();
        tokio::task::spawn_blocking(move || {
            let outcome = poster(&d);
            (d, outcome)
        })
    });
    let mut results = Vec::new();
    for send in sends.collect::<Vec<_>>() {
        match send.await {
            Ok(r) => results.push(r),
            Err(e) => eprintln!("push: send task failed: {e}"),
        }
    }
    let finish_store = store.clone();
    let policy = *policy;
    tokio::task::spawn_blocking(move || {
        let guard = finish_store.lock();
        let mut out = Vec::new();
        for (d, outcome) in results {
            match quipu::store::push::finish_delivery(
                &guard,
                &d,
                outcome,
                now_epoch(),
                &policy,
                jitter(),
            ) {
                Ok(r) => {
                    report(&d, &r);
                    out.push((d.consumer_id, r));
                }
                Err(e) => eprintln!("push: recording '{}' failed: {e}", d.consumer_id),
            }
        }
        out
    })
    .await
    .unwrap_or_default()
}

fn report(d: &OutboundDelivery, r: &Delivery) {
    let m = quipu::metrics::metrics();
    match r {
        Delivery::Delivered { .. } => m.observe_push_delivery("delivered"),
        Delivery::Failed { retry_in_s } => {
            m.observe_push_delivery("failed");
            eprintln!(
                "push: delivery {} to '{}' failed (attempt {}); retry in {retry_in_s}s",
                d.delivery_id, d.consumer_id, d.attempt
            );
        }
        Delivery::Undelivered { from, to } => {
            m.observe_push_delivery("undelivered");
            eprintln!(
                "push: ALERT delivery {} to '{}' UNDELIVERED after {} attempts; \
                 offsets ({from}, {to}] skipped and recorded in push_deliveries",
                d.delivery_id, d.consumer_id, d.attempt
            );
        }
        Delivery::Stale => m.observe_push_delivery("stale"),
        Delivery::Nothing => {}
    }
}

fn now_epoch() -> i64 {
    i64::try_from(quipu::time::epoch_secs()).unwrap_or(i64::MAX)
}

/// Uniform in `[0, 1)`, from the OS generator; 0.5 if it is unavailable.
fn jitter() -> f64 {
    use ring::rand::SecureRandom as _;
    let mut b = [0_u8; 4];
    if ring::rand::SystemRandom::new().fill(&mut b).is_err() {
        return 0.5;
    }
    f64::from(u32::from_le_bytes(b)) / (f64::from(u32::MAX) + 1.0)
}

/// The real transport: one POST with a per-attempt timeout, signed when a
/// key is configured. Only a 2xx response acknowledges.
pub(super) fn http_post(
    d: &OutboundDelivery,
    key: Option<&SigningKey>,
    timeout: Duration,
) -> Result<(), String> {
    let ts = now_epoch();
    let mut req = ureq::post(&d.url)
        .timeout(timeout)
        .set("Content-Type", "application/json")
        .set(push_signing::DELIVERY_ID_HEADER, &d.delivery_id)
        .set(push_signing::TIMESTAMP_HEADER, &ts.to_string());
    if let Some(key) = key {
        req = req.set(
            push_signing::SIGNATURE_HEADER,
            &key.sign(&d.delivery_id, ts, &d.body),
        );
    }
    match req.send_string(&d.body) {
        Ok(r) if (200..300).contains(&r.status()) => Ok(()),
        Ok(r) => Err(format!("HTTP {}", r.status())),
        Err(ureq::Error::Status(code, _)) => Err(format!("HTTP {code}")),
        Err(ureq::Error::Transport(t)) => Err(format!("transport: {}", t.kind())),
    }
}

#[cfg(test)]
#[path = "push_worker_tests.rs"]
mod tests;
