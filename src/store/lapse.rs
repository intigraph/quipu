//! Time expiry: `entity.lapsed` events for declared deadlines.
//!
//! A writer declares when an entity goes stale by asserting one ROOT fact,
//! `<entity> quipu:expiresAt "2026-12-19T22:00:00Z"^^xsd:dateTime`. Progress
//! is recorded the usual way: replace that fact with a later instant. When the
//! instant in a CURRENT `expiresAt` fact passes, [`Store::emit_lapses`]
//! appends one `entity.lapsed` event to the ROOT event log. Push
//! subscriptions and `/events` consumers receive it like any other event, so a
//! reactor hears "this went stale" without polling the source system or
//! re-running a staleness query.
//!
//! Each lapse fires once per asserting fact. `lapse_marks` records the fact
//! that fired (its tx, entity IRI and encoded value), in the same savepoint as
//! the event, so a repeated sweep, a restart, or event-log retention never
//! repeats an alert. The sweep's SELECT anti-joins those marks, so a pass reads
//! and decodes only facts that have not fired yet; its cost does not grow with
//! deadlines that fired and were never replaced. A deadline refreshed before it passes closes the old fact, so it
//! never fires; a refreshed deadline that later passes fires again, because it
//! is a new fact.
//!
//! The value must be an RFC 3339 instant with an offset (a plain string or an
//! `xsd:dateTime` literal). A value that does not parse never fires and is
//! counted in [`LapseSweep::unparseable`] instead of being guessed at.
//! Only ROOT facts are swept; named-graph and overlay facts are not.

use rusqlite::params;
use serde_json::json;

use crate::error::Result;
use crate::types::Value;

use super::Store;
use super::release::{release, rollback_release};

/// The predicate that declares an entity's expiry instant.
pub const EXPIRES_AT: &str = "https://quipu.dev/ontology/expiresAt";

/// The event type a passed expiry emits.
pub const LAPSE_EVENT: &str = "entity.lapsed";

/// What one sweep did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LapseSweep {
    /// `entity.lapsed` events appended by this sweep.
    pub emitted: usize,
    /// Current `expiresAt` values that are not RFC 3339 instants.
    pub unparseable: usize,
}

/// A current `expiresAt` fact whose instant has passed.
struct Due {
    e: i64,
    bytes: Vec<u8>,
    lexical: String,
    tx: i64,
}

impl Store {
    /// Emit `entity.lapsed` for every current ROOT `expiresAt` fact whose
    /// instant is at or before `now` (RFC 3339) and has not fired yet. At most
    /// `limit` events are appended; a sweep that returns `limit` may have more
    /// to emit on the next call. Selection, marks and events share one
    /// savepoint so a concurrent refresh cannot leave a stale lapse.
    ///
    /// # Errors
    /// [`crate::Error::InvalidValue`] when `now` is not an RFC 3339 instant;
    /// ownership refusals and SQLite failures otherwise.
    pub fn emit_lapses(&self, now: &str, limit: usize) -> Result<LapseSweep> {
        let Some(now_secs) = crate::time::epoch_of_rfc3339(now) else {
            return Err(crate::Error::InvalidValue(format!(
                "lapse sweep time is not RFC 3339: {now}"
            )));
        };
        let Some(attr) = self.lookup(EXPIRES_AT)? else {
            return Ok(LapseSweep::default());
        };
        if limit == 0 {
            return Ok(LapseSweep::default());
        }
        self.ensure_ownership_writable()?;
        self.conn.execute_batch("SAVEPOINT quipu_lapse")?;
        let result = self
            .sweep_lapses(attr, now_secs, now, limit)
            .and_then(|sweep| {
                release(&self.conn, "quipu_lapse")?;
                Ok(sweep)
            });
        // A failed outer RELEASE can leave the savepoint open.
        if result.is_err() && !self.conn.is_autocommit() {
            let _ = rollback_release(&self.conn, "quipu_lapse");
        }
        result
    }

    fn sweep_lapses(
        &self,
        attr: i64,
        now_secs: i64,
        now: &str,
        limit: usize,
    ) -> Result<LapseSweep> {
        let mut sweep = LapseSweep::default();
        let mut due = Vec::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT f.e, f.v, f.tx FROM facts f \
                 WHERE f.a = ?1 AND f.g = 0 AND f.op = 1 AND f.valid_to IS NULL \
                 AND NOT EXISTS (SELECT 1 FROM lapse_marks m \
                     WHERE m.fact_tx = f.tx AND m.fact_v = f.v \
                     AND m.entity = (SELECT t.iri FROM terms t WHERE t.id = f.e)) \
                 ORDER BY f.tx, f.e",
            )?;
            let rows = stmt.query_map(params![attr], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (e, bytes, tx) = row?;
                let (Value::Str(lexical) | Value::Typed { lexical, .. }) =
                    Value::from_bytes(&bytes)?
                else {
                    sweep.unparseable += 1;
                    continue;
                };
                match crate::time::epoch_of_rfc3339(&lexical) {
                    Some(at) if at <= now_secs => due.push(Due {
                        e,
                        bytes,
                        lexical,
                        tx,
                    }),
                    Some(_) => {}
                    None => sweep.unparseable += 1,
                }
            }
        }
        if !due.is_empty() {
            sweep.emitted = self.append_lapses(&due, now, limit)?;
        }
        Ok(sweep)
    }

    fn append_lapses(&self, due: &[Due], now: &str, limit: usize) -> Result<usize> {
        let tx = self.latest_tx_id()?;
        let mut emitted = 0;
        for d in due {
            if emitted == limit {
                break;
            }
            let (expires_at, fact_tx) = (&d.lexical, d.tx);
            let entity = self.resolve(d.e)?;
            let marked = self.conn.execute(
                "INSERT OR IGNORE INTO lapse_marks \
                 (entity, expires_at, fact_tx, fact_v, event_offset) \
                 VALUES (?1, ?2, ?3, ?4, 0)",
                params![entity, expires_at, fact_tx, d.bytes],
            )?;
            if marked == 0 {
                continue;
            }
            // Minted once, inside the savepoint that writes the event, so
            // every replay of this event carries the same id.
            let event_id = super::open::new_urn_uuid("lapse event id")?;
            let payload = json!({
                "event_id": event_id.trim_start_matches("urn:uuid:"),
                "predicate": EXPIRES_AT,
                "expires_at": expires_at,
                "fact_tx": fact_tx,
            });
            self.conn.execute(
                "INSERT INTO events (type, ts, subject, group_id, tx_id, payload) \
                 VALUES (?1, ?2, ?3, NULL, ?4, ?5)",
                params![LAPSE_EVENT, now, entity, tx, payload.to_string()],
            )?;
            let offset = self.conn.last_insert_rowid();
            self.conn.execute(
                "UPDATE lapse_marks SET event_offset = ?4 \
                 WHERE fact_tx = ?1 AND entity = ?2 AND fact_v = ?3",
                params![fact_tx, entity, d.bytes, offset],
            )?;
            emitted += 1;
        }
        Ok(emitted)
    }
}

#[cfg(test)]
#[path = "lapse_tests.rs"]
mod tests;
