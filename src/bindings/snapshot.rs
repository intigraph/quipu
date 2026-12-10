//! Locally retained SQLite replica images, never upstream bootstrap authority.
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{Engine, Store};
use crate::error::{Error, Result};

/// Hard allocation ceiling; callers must also supply their own smaller limit.
pub const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;
const CONTRACT: &str = "quipu-replica-snapshot/v1";
const SCOPE_DDL: &str = "CREATE TABLE IF NOT EXISTS binding_replica_scope (id INTEGER PRIMARY KEY CHECK(id=1), scope TEXT NOT NULL)";

/// One synchronous observation: persist both fields together, or neither.
pub struct ReplicaSnapshot {
    /// The engine's SQLite image, not a second fact or cursor representation.
    pub bytes: Vec<u8>,
    /// Lossless JSON text. Do not round native integers through JS Number.
    pub receipt: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    store_id: String,
    log_epoch: String,
    scope: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    contract: String,
    engine_version: String,
    sqlite_schema_format: u32,
    sqlite_user_version: u32,
    identity: Identity,
    #[serde(deserialize_with = "required_watermark")]
    source_tx: Option<i64>,
    #[serde(deserialize_with = "required_watermark")]
    coverage: Option<i64>,
    byte_length: usize,
    sha256: String,
}

fn required_watermark<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<i64>, D::Error> {
    Option::<i64>::deserialize(d)
}

fn refused(message: &str) -> Error {
    Error::PolicyDenied(format!("replica snapshot: {message}"))
}

fn limit(length: usize, maximum: usize) -> Result<()> {
    if maximum == 0 || maximum > MAX_SNAPSHOT_BYTES || length > maximum {
        return Err(refused("explicit byte limit exceeded or invalid"));
    }
    Ok(())
}

fn header_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    bytes
        .get(offset..offset + 4)
        .and_then(|v| v.try_into().ok())
        .map(u32::from_be_bytes)
        .ok_or_else(|| refused("truncated SQLite header"))
}

fn identity(text: &str) -> Result<Identity> {
    if text.len() > 4096 {
        return Err(refused("expected identity too large"));
    }
    let id: Identity =
        serde_json::from_str(text).map_err(|_| refused("invalid expected identity"))?;
    if [&id.store_id, &id.log_epoch, &id.scope]
        .iter()
        .any(|s| s.is_empty() || s.len() > 1024)
    {
        return Err(refused("empty or oversized source/scope identity"));
    }
    Ok(id)
}

// Read BOTH persisted anchors, including coverage-only empty scopes. Never
// silently discard a coverage row from a different source, as a loader may.
fn anchors(store: &Store, id: &Identity) -> Result<(Option<i64>, Option<i64>)> {
    let row = |table: &str, column: &str| -> Result<Option<i64>> {
        let query = format!("SELECT store_id, log_epoch, {column} FROM {table} WHERE id=1");
        let v: Option<(String, String, i64)> = store
            .conn
            .query_row(&query, [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?;
        match v {
            Some((source, epoch, tx))
                if source == id.store_id && epoch == id.log_epoch && tx >= 0 =>
            {
                Ok(Some(tx))
            }
            Some(_) => Err(refused("persisted source/epoch/cursor mismatch")),
            None => Ok(None),
        }
    };
    let applied = row("replica_progress", "source_tx")?;
    let coverage = row("replica_coverage", "watermark")?;
    if applied.is_none() && coverage.is_none() {
        return Err(refused("no established replica anchor"));
    }
    Ok((applied, coverage))
}

impl Engine {
    /// Export an established read-only replica at a committed boundary.
    /// `expected` is strict JSON `{store_id,log_epoch,scope}` supplied by the
    /// retaining consumer. Scope is a local retention binding, NOT a verified
    /// stream pin or source admission. First export records it in this SQLite
    /// store; subsequent exports cannot relabel that image's scope.
    pub fn replica_export_snapshot(
        &mut self,
        expected: &str,
        maximum: usize,
    ) -> Result<ReplicaSnapshot> {
        limit(0, maximum)?;
        let id = identity(expected)?;
        let applier = self
            .replica
            .as_ref()
            .ok_or_else(|| refused("not a read-only replica"))?;
        if !applier.snapshot_ready(&self.store) {
            return Err(refused("not at a committed replica boundary"));
        }
        let (source_tx, coverage) = anchors(&self.store, &id)?;
        // Roll back the initial retention binding on every export failure,
        // including image allocation, limits and receipt encoding. The image
        // includes this transaction's scope; publish it only after commit.
        let transaction = self.store.conn.unchecked_transaction()?;
        self.store.conn.execute_batch(SCOPE_DDL)?;
        let scope: Option<String> = self
            .store
            .conn
            .query_row(
                "SELECT scope FROM binding_replica_scope WHERE id=1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if scope.as_ref().is_some_and(|s| *s != id.scope) {
            return Err(refused("retained scope cannot be relabelled"));
        }
        self.store.conn.execute(
            "INSERT OR IGNORE INTO binding_replica_scope (id,scope) VALUES (1,?1)",
            [&id.scope],
        )?;
        // Check before sqlite3_serialize allocates/copies the entire image.
        let pages: i64 = self
            .store
            .conn
            .query_row("PRAGMA page_count", [], |r| r.get(0))?;
        let page_size: i64 = self
            .store
            .conn
            .query_row("PRAGMA page_size", [], |r| r.get(0))?;
        limit(
            pages
                .checked_mul(page_size)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| refused("image size overflow"))?,
            maximum,
        )?;
        let bytes = self.store.serialize_db()?;
        limit(bytes.len(), maximum)?;
        let receipt = Receipt {
            contract: CONTRACT.into(),
            engine_version: crate::VERSION.into(),
            sqlite_schema_format: header_u32(&bytes, 44)?,
            sqlite_user_version: header_u32(&bytes, 60)?,
            identity: id,
            source_tx,
            coverage,
            byte_length: bytes.len(),
            sha256: format!("{:x}", Sha256::digest(&bytes)),
        };
        let snapshot = ReplicaSnapshot {
            bytes,
            receipt: serde_json::to_string(&receipt)
                .map_err(|_| refused("cannot encode receipt"))?,
        };
        transaction.commit()?;
        Ok(snapshot)
    }

    /// Reopen locally retained engine output. This does not authenticate bytes
    /// supplied by another principal and cannot import upstream trust. Source,
    /// epoch and scope must be expected independently of the retained receipt.
    /// Freshness, stream trust and outstanding challenges are reset by the
    /// same `Applier::open` used on ordinary engine replicas.
    pub fn replica_open_snapshot(
        bytes: &[u8],
        receipt: &str,
        expected: &str,
        maximum: usize,
    ) -> Result<Self> {
        limit(bytes.len(), maximum)?;
        if receipt.len() > 8192 {
            return Err(refused("receipt too large"));
        }
        let id = identity(expected)?;
        let receipt: Receipt =
            serde_json::from_str(receipt).map_err(|_| refused("invalid receipt"))?;
        if receipt.contract != CONTRACT
            || receipt.engine_version != crate::VERSION
            || receipt.identity != id
            || receipt.byte_length != bytes.len()
            || receipt.sha256 != format!("{:x}", Sha256::digest(bytes))
        {
            return Err(refused(
                "receipt/identity/image mismatch or unsupported version",
            ));
        }
        // Refuse malformed/truncated images before deserialize/init. SQLite
        // page count must describe exactly this complete serialized image.
        if bytes.len() < 100 || &bytes[..16] != b"SQLite format 3\0" {
            return Err(refused("not a SQLite image"));
        }
        let raw = u16::from_be_bytes([bytes[16], bytes[17]]);
        let size = if raw == 1 { 65536 } else { usize::from(raw) };
        let pages = u32::from_be_bytes(bytes[28..32].try_into().expect("header checked")) as usize;
        if !(512..=65536).contains(&size)
            || !size.is_power_of_two()
            || pages.checked_mul(size) != Some(bytes.len())
        {
            return Err(refused("invalid or truncated SQLite image"));
        }
        if receipt.sqlite_schema_format != 4
            || receipt.sqlite_user_version != 0
            || header_u32(bytes, 44)? != receipt.sqlite_schema_format
            || header_u32(bytes, 60)? != receipt.sqlite_user_version
        {
            return Err(refused("unsupported SQLite schema identity"));
        }
        let store = Store::open_from_bytes(bytes)?;
        let (source_tx, coverage) = anchors(&store, &id)?;
        let scope: String = store.conn.query_row(
            "SELECT scope FROM binding_replica_scope WHERE id=1",
            [],
            |r| r.get(0),
        )?;
        if scope != id.scope || source_tx != receipt.source_tx || coverage != receipt.coverage {
            return Err(refused("persisted receipt/scope mismatch"));
        }
        let applier = crate::applier::Applier::open(&store)?;
        if !applier.snapshot_ready(&store) {
            return Err(refused("not a supported replica"));
        }
        let mut engine = Self::governed(store, "memory");
        engine.replica = Some(applier);
        Ok(engine)
    }
}

#[cfg(test)]
mod tests;
