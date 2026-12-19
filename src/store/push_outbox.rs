//! Push delivery outbox: prepare under the writer, send without it, then
//! advance the cursor only if nothing moved in between.
//!
//! The delivery path is split into three phases so no network I/O ever runs
//! while the store lock is held:
//!
//! 1. [`prepare_deliveries`] (store locked, short): cut or resume one batch per
//!    subscription, persist it as a `push_deliveries` row and serialize the
//!    body. A batch's range is fixed when it is cut, so every retry resends
//!    the identical body under the same [`OutboundDelivery::delivery_id`].
//! 2. The caller sends each [`OutboundDelivery`] with the lock released.
//! 3. [`finish_delivery`] (store locked, short): inside a savepoint, check that
//!    the subscription generation (its registry id), the cursor and the outbox
//!    row are all unchanged. Only then does a success advance the cursor, or a
//!    failure schedule a retry with capped exponential backoff and jitter. A
//!    batch that exhausts [`RetryPolicy::max_attempts`] becomes `undelivered`:
//!    the row is kept as the durable record of the unacknowledged range and
//!    the cursor moves past it so the subscription is not stalled forever.

use rusqlite::{OptionalExtension, params};

use super::push::Subscription;
use super::release::{release, rollback_release};
use crate::error::Result;
use crate::store::Store;

/// Events per delivery at most; the remainder is the next batch.
pub const MAX_BATCH: usize = 500;

/// Retry bounds for one batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Attempts before the batch becomes `undelivered` (at least 1).
    pub max_attempts: u32,
    /// Delay before the second attempt; doubles on each further failure.
    pub base_delay_s: i64,
    /// Upper bound on any one delay.
    pub max_delay_s: i64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 8,
            base_delay_s: 2,
            max_delay_s: 300,
        }
    }
}

impl RetryPolicy {
    /// Delay after the `attempts`-th failure. `jitter` in `[0, 1)` picks a
    /// point in the upper half of the capped exponential delay, so receivers
    /// recovering together are not hit in lockstep.
    #[must_use]
    pub fn backoff_s(&self, attempts: u32, jitter: f64) -> i64 {
        let shift = attempts.saturating_sub(1).min(30);
        let full = self
            .base_delay_s
            .max(1)
            .saturating_mul(1_i64 << shift)
            .min(self.max_delay_s.max(1));
        let half = full / 2;
        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
        let spread = ((full - half) as f64 * jitter.clamp(0.0, 1.0)) as i64;
        (half + spread).max(1)
    }
}

/// One prepared request, sent with the store lock released.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundDelivery {
    /// The subscription's consumer id.
    pub consumer_id: String,
    /// The subscription generation the batch was cut for.
    pub sub_id: i64,
    /// Cursor when the batch was cut (exclusive lower bound).
    pub from_offset: i64,
    /// Last event offset in the batch (inclusive).
    pub to_offset: i64,
    /// Events in the body.
    pub events: usize,
    /// Webhook target.
    pub url: String,
    /// Stable across retries of this batch; receivers deduplicate on it.
    pub delivery_id: String,
    /// The exact JSON body, serialized once so it can be signed.
    pub body: String,
    /// 1 for the first attempt.
    pub attempt: u32,
}

/// The result of [`finish_delivery`].
#[derive(Debug, PartialEq, Eq)]
pub enum Delivery {
    /// 2xx-acknowledged `n` events; cursor advanced to `to`.
    Delivered { n: usize, to: i64 },
    /// Nothing matching pending, batch not due, or a retry still backing off.
    Nothing,
    /// The attempt failed; retried after `retry_in_s` seconds.
    Failed { retry_in_s: i64 },
    /// Attempts exhausted: the batch is recorded `undelivered` and skipped.
    Undelivered { from: i64, to: i64 },
    /// The subscription, cursor or outbox row changed while the request was
    /// in flight; nothing was written and the batch is re-prepared.
    Stale,
}

/// Phase 1. Must be called with the store lock held; does no network I/O.
///
/// # Errors
/// SQLite failures.
pub fn prepare_deliveries(store: &Store, now_epoch_s: i64) -> Result<Vec<OutboundDelivery>> {
    let mut out = Vec::new();
    for sub in store.subscription_list()? {
        if let Some(d) = prepare_one(store, &sub, now_epoch_s)? {
            out.push(d);
        }
    }
    Ok(out)
}

fn cursor_id(consumer_id: &str) -> String {
    format!("sub:{consumer_id}")
}

fn prepare_one(store: &Store, sub: &Subscription, now: i64) -> Result<Option<OutboundDelivery>> {
    let since = store.consumer_committed(&cursor_id(&sub.consumer_id))?;
    let pending = store
        .conn
        .query_row(
            "SELECT delivery_id, sub_id, from_offset, to_offset, attempts, next_attempt_at \
             FROM push_deliveries WHERE consumer_id = ?1 AND state = 'pending'",
            [&sub.consumer_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, u32>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            },
        )
        .optional()?;
    let (to, attempts) = match pending {
        Some((_, sub_id, from, to, attempts, next_at)) if sub_id == sub.id && from == since => {
            if next_at > now {
                return Ok(None);
            }
            (to, attempts)
        }
        Some((id, ..)) => {
            // Recreated subscription or a cursor moved by the replay knob:
            // the old batch no longer describes what is owed.
            store
                .conn
                .execute("DELETE FROM push_deliveries WHERE delivery_id = ?1", [id])?;
            return prepare_one(store, sub, now);
        }
        None => {
            let events = store.events_after(since, MAX_BATCH, sub.types.as_deref(), None)?;
            let Some(last) = events.last() else {
                return Ok(None);
            };
            if sub.mode == "batch" && events.len() < sub.batch_size && !aged_out(sub, &events, now)
            {
                return Ok(None);
            }
            (last.offset, 0)
        }
    };
    let events: Vec<_> = store
        .events_after(since, MAX_BATCH, sub.types.as_deref(), None)?
        .into_iter()
        .filter(|e| e.offset <= to)
        .collect();
    if events.is_empty() {
        // Retention removed the range before it was acknowledged; there is
        // nothing left to send for it.
        store.conn.execute(
            "DELETE FROM push_deliveries WHERE consumer_id = ?1 AND state = 'pending'",
            [&sub.consumer_id],
        )?;
        return Ok(None);
    }
    let delivery_id = format!("d-{}-{since}-{to}", sub.id);
    store.conn.execute(
        "INSERT INTO push_deliveries \
         (delivery_id, consumer_id, sub_id, from_offset, to_offset, state, attempts, \
          next_attempt_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6, ?7, ?8) \
         ON CONFLICT(delivery_id) DO UPDATE SET state = 'pending', \
             attempts = excluded.attempts, next_attempt_at = excluded.next_attempt_at, \
             updated_at = excluded.updated_at",
        params![
            delivery_id,
            sub.consumer_id,
            sub.id,
            since,
            to,
            attempts,
            now,
            crate::time::now_iso()
        ],
    )?;
    let body = serde_json::json!({
        "subscription": sub.consumer_id,
        "delivery_id": delivery_id,
        "events": events.iter().map(super::events::EventRow::to_json).collect::<Vec<_>>(),
    })
    .to_string();
    Ok(Some(OutboundDelivery {
        consumer_id: sub.consumer_id.clone(),
        sub_id: sub.id,
        from_offset: since,
        to_offset: to,
        events: events.len(),
        url: sub.webhook_url.clone(),
        delivery_id,
        body,
        attempt: attempts + 1,
    }))
}

fn aged_out(sub: &Subscription, events: &[super::events::EventRow], now: i64) -> bool {
    events
        .first()
        .and_then(|e| super::push::ts_epoch(&e.ts))
        .is_some_and(|t| now - t >= sub.batch_window_s)
}

/// Phase 3. Must be called with the store lock held; `outcome` is the result
/// of sending `d` with the lock released (`Err` carries a short reason that
/// is stored on the row, so it must never contain secret material).
///
/// # Errors
/// SQLite failures; the savepoint is rolled back and nothing is written.
pub fn finish_delivery(
    store: &Store,
    d: &OutboundDelivery,
    outcome: std::result::Result<(), String>,
    now_epoch_s: i64,
    policy: &RetryPolicy,
    jitter: f64,
) -> Result<Delivery> {
    store.conn.execute_batch("SAVEPOINT quipu_push_finish")?;
    match finish_in(store, d, outcome, now_epoch_s, policy, jitter) {
        Ok(r) => {
            release(&store.conn, "quipu_push_finish")?;
            Ok(r)
        }
        Err(e) => {
            let _ = rollback_release(&store.conn, "quipu_push_finish");
            Err(e)
        }
    }
}

fn finish_in(
    store: &Store,
    d: &OutboundDelivery,
    outcome: std::result::Result<(), String>,
    now: i64,
    policy: &RetryPolicy,
    jitter: f64,
) -> Result<Delivery> {
    let generation: Option<i64> = store
        .conn
        .query_row(
            "SELECT id FROM subscriptions WHERE consumer_id = ?1",
            [&d.consumer_id],
            |r| r.get(0),
        )
        .optional()?;
    let row_attempts: Option<u32> = store
        .conn
        .query_row(
            "SELECT attempts FROM push_deliveries WHERE delivery_id = ?1 AND state = 'pending'",
            [&d.delivery_id],
            |r| r.get(0),
        )
        .optional()?;
    let cursor = cursor_id(&d.consumer_id);
    if generation != Some(d.sub_id)
        || store.consumer_committed(&cursor)? != d.from_offset
        || row_attempts != Some(d.attempt - 1)
    {
        return Ok(Delivery::Stale);
    }
    let now_iso = crate::time::now_iso();
    match outcome {
        Ok(()) => {
            store.commit_consumer(&cursor, d.to_offset, &now_iso)?;
            store.conn.execute(
                "DELETE FROM push_deliveries WHERE delivery_id = ?1",
                [&d.delivery_id],
            )?;
            Ok(Delivery::Delivered {
                n: d.events,
                to: d.to_offset,
            })
        }
        Err(reason) if d.attempt >= policy.max_attempts.max(1) => {
            store.conn.execute(
                "UPDATE push_deliveries SET state = 'undelivered', attempts = ?2, \
                 last_error = ?3, updated_at = ?4 WHERE delivery_id = ?1",
                params![d.delivery_id, d.attempt, reason, now_iso],
            )?;
            store.commit_consumer(&cursor, d.to_offset, &now_iso)?;
            Ok(Delivery::Undelivered {
                from: d.from_offset,
                to: d.to_offset,
            })
        }
        Err(reason) => {
            let retry_in_s = policy.backoff_s(d.attempt, jitter);
            store.conn.execute(
                "UPDATE push_deliveries SET attempts = ?2, next_attempt_at = ?3, \
                 last_error = ?4, updated_at = ?5 WHERE delivery_id = ?1",
                params![d.delivery_id, d.attempt, now + retry_in_s, reason, now_iso],
            )?;
            Ok(Delivery::Failed { retry_in_s })
        }
    }
}

/// A batch whose attempts were exhausted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndeliveredBatch {
    /// Stable id the receiver would have seen.
    pub delivery_id: String,
    /// Subscription consumer id.
    pub consumer_id: String,
    /// Exclusive lower bound of the unacknowledged range.
    pub from_offset: i64,
    /// Inclusive upper bound.
    pub to_offset: i64,
    /// Attempts made.
    pub attempts: u32,
    /// Last failure reason.
    pub last_error: Option<String>,
}

impl Store {
    /// Batches recorded `undelivered`, oldest range first. Replaying one is
    /// the existing cursor knob: commit `sub:<consumer_id>` back to
    /// `from_offset`, and the same delivery id is retried from attempt one.
    ///
    /// # Errors
    /// SQLite failures.
    pub fn push_undelivered(&self) -> Result<Vec<UndeliveredBatch>> {
        let mut stmt = self.conn.prepare(
            "SELECT delivery_id, consumer_id, from_offset, to_offset, attempts, last_error \
             FROM push_deliveries WHERE state = 'undelivered' ORDER BY consumer_id, from_offset",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(UndeliveredBatch {
                delivery_id: r.get(0)?,
                consumer_id: r.get(1)?,
                from_offset: r.get(2)?,
                to_offset: r.get(3)?,
                attempts: r.get(4)?,
                last_error: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }
}

#[cfg(test)]
#[path = "push_outbox_tests.rs"]
mod tests;
