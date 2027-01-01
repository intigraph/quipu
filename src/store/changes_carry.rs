//! What the feed says when one of several owners of a value lets it go.
//!
//! The store keeps a claim per owner; a mirror fed by the change feed keeps one
//! row per value. A retraction scoped to one source closes only that source's
//! claims, and the retraction row it leaves reads as the end of the value. A
//! mirror that believed it lost a value the store still shows, without an
//! error. So the feed derives, for a transaction that ended claims:
//!
//! - **The claim that still holds the value**, as an assert right after the
//!   retract, marked `carried`. It is the one that starts earliest, so a mirror
//!   shows the value over the same valid time as the store.
//! - **The retract of a claim ended and asserted again in one transaction.**
//!   Its row was replaced by the assert (one row per value and transaction).
//!   A replica stores a carried pair exactly so, and may serve it onwards.
//!
//! Both are read as of that transaction, so its records do not change later.
//! The same holds for a co-owner promoted into `facts` under its own, older
//! transaction (`claim_owners.rs`): [`Store::served_rows`] leaves the promoted
//! row out of the transaction that was served without it.
use rusqlite::{OptionalExtension, params};

use super::Store;
use crate::error::Result;
use crate::store::claim_owners::starts_no_earlier;
use crate::types::Value;

/// `facts` rows that belong to the feed of their transaction.
const SERVED: &str = " AND NOT (op = 1 AND EXISTS (SELECT 1 FROM claim_owners c \
     WHERE c.e = facts.e AND c.a = facts.a AND c.v = facts.v AND c.g = facts.g \
     AND c.tx = facts.tx AND c.retracted_tx > c.tx))";

/// Claims on one value that are open after transaction `?5`, as the store held
/// them then: not a co-owner that moved into `facts` later, or as history only.
const HOLDERS: &str = "SELECT f.v, f.valid_from FROM facts f \
     WHERE f.e = ?1 AND f.a = ?2 AND f.v = ?3 AND f.g = ?4 AND f.op = 1 AND f.tx < ?5 \
     AND (f.valid_to IS NULL OR f.retracted_tx > ?5)";
const NOT_YET_MOVED: &str = " AND NOT EXISTS (SELECT 1 FROM claim_owners c \
     WHERE c.e = f.e AND c.a = f.a AND c.v = f.v AND c.g = f.g AND c.tx = f.tx \
     AND c.retracted_tx > c.tx AND (c.valid_to IS NOT NULL OR c.retracted_tx > ?5))";

/// One claim a record states.
#[derive(Clone)]
pub(super) struct Claim {
    pub bytes: Vec<u8>,
    pub valid_from: String,
    pub valid_to: Option<String>,
    pub op: i32,
    /// Held before this transaction, and stated again because another ended.
    pub carried: bool,
}

impl Store {
    /// The conjunct that keeps [`SERVED`] rows; empty for an older file opened
    /// read-only, which has no co-owners.
    pub(super) fn served_rows(&self) -> Result<&'static str> {
        Ok(if self.has_claim_owners()? { SERVED } else { "" })
    }

    /// Whether `tx` ended any claim. Most transactions do not, and their rows
    /// are their records.
    pub(super) fn ends_claims(&self, tx: i64) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM facts WHERE retracted_tx = ?1)",
            params![tx],
            |r| r.get(0),
        )?)
    }

    /// The claims `row`, a row of `tx` in slot `(e, a, g)`, is served as.
    pub(super) fn with_carried(
        &self,
        tx: i64,
        slot: (i64, i64, i64),
        row: Claim,
    ) -> Result<Vec<Claim>> {
        let retract = row.op == 0;
        if !retract && !(row.op == 1 && self.ended_in(tx, slot, &row.bytes)?) {
            return Ok(vec![row]);
        }
        let holder = self.holder_after(tx, slot, &row.bytes)?;
        if retract {
            return Ok(std::iter::once(row).chain(holder).collect());
        }
        let ended = Claim {
            valid_to: None,
            op: 0,
            ..row.clone()
        };
        // The row itself is enough when it is open and starts before the holder.
        let holder = holder.filter(|h| {
            row.valid_to.is_some() || starts_no_earlier(&h.valid_from, &row.valid_from)
        });
        Ok(std::iter::once(ended).chain(holder).chain([row]).collect())
    }

    /// The variable string bytes of every record [`Store::with_carried`] adds
    /// to `row`, beyond the ones `row`'s own record has.
    pub(super) fn carried_lens(
        &self,
        tx: i64,
        slot: (i64, i64, i64),
        row: Claim,
    ) -> Result<Vec<u64>> {
        let claims = self.with_carried(tx, slot, row)?;
        if claims.len() < 2 {
            return Ok(Vec::new());
        }
        let (e, a, g) = slot;
        claims
            .iter()
            .map(|c| {
                let close = match c.op {
                    0 => self.retracted_valid_at(tx, e, a, &c.bytes, g)?.len(),
                    _ => c.valid_to.as_ref().map_or(0, String::len),
                };
                Ok((c.bytes.len() + c.valid_from.len() + close) as u64)
            })
            .collect()
    }

    fn ended_in(&self, tx: i64, (e, a, g): (i64, i64, i64), bytes: &[u8]) -> Result<bool> {
        Ok(self
            .prepare_cached(
                "SELECT 1 FROM facts WHERE e = ?1 AND a = ?2 AND v = ?3 AND g = ?4 \
                 AND op = 1 AND tx < ?5 AND +retracted_tx = ?5 LIMIT 1",
            )?
            .exists(params![e, a, bytes, g, tx])?)
    }

    /// The earliest-starting claim that still holds the value after `tx`.
    fn holder_after(
        &self,
        tx: i64,
        (e, a, g): (i64, i64, i64),
        bytes: &[u8],
    ) -> Result<Option<Claim>> {
        let moved = if self.has_claim_owners()? {
            NOT_YET_MOVED
        } else {
            ""
        };
        let mut stmt = self.prepare_cached(&format!("{HOLDERS}{moved} ORDER BY f.tx"))?;
        let mut first: Option<Claim> = None;
        for alias in self.literal_aliases(&Value::from_bytes(bytes)?, false)? {
            let mut rows = stmt.query(params![e, a, alias, g, tx])?;
            while let Some(r) = rows.next()? {
                let valid_from: String = r.get(1)?;
                if first
                    .as_ref()
                    .is_none_or(|f| !starts_no_earlier(&f.valid_from, &valid_from))
                {
                    first = Some(Claim {
                        bytes: r.get(0)?,
                        valid_from,
                        valid_to: None,
                        op: 1,
                        carried: true,
                    });
                }
            }
        }
        Ok(first)
    }

    /// Recover the actual close, including historical fork promotions whose
    /// audit row did not carry it. Never substitute the commit timestamp.
    pub(super) fn retracted_valid_at(
        &self,
        tx: i64,
        e: i64,
        a: i64,
        v: &[u8],
        g: i64,
    ) -> Result<String> {
        let closes: Option<(Option<String>, i64)> = self
            .conn
            .query_row(
                "SELECT MIN(valid_to), COUNT(DISTINCT valid_to) + (COUNT(*) != COUNT(valid_to)) \
                 FROM facts WHERE op=1 AND retracted_tx=?1 AND e=?2 AND a=?3 AND v=?4 AND g=?5",
                params![tx, e, a, v, g],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match closes {
            Some((Some(close), 1)) => Ok(close),
            _ => Err(crate::Error::InvalidValue(format!(
                "retraction in tx {tx} has no unambiguous valid-time close"
            ))),
        }
    }
}
