//! Store-wide shape history, authenticated as part of one coverage point.
use crate::{Result, Store};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Serialize, Deserialize)]
struct Row {
    name: String,
    turtle: String,
    loaded_at: String,
    valid_from: String,
    valid_to: Option<String>,
    tx: Option<i64>,
}

/// Bound allocation before loading any Turtle. Each serialized row also
/// needs at least 64 bytes for keys and punctuation.
#[cfg(any(test, not(target_arch = "wasm32")))]
fn oversized(store: &Store) -> Result<bool> {
    let bytes: i64 = store.conn.query_row(
        "SELECT coalesce(sum(64 + length(CAST(name AS BLOB)) + length(CAST(turtle AS BLOB))
         + length(CAST(loaded_at AS BLOB)) + length(CAST(valid_from AS BLOB))
         + coalesce(length(CAST(valid_to AS BLOB)),0)),0) FROM shapes",
        [],
        |row| row.get(0),
    )?;
    Ok(!usize::try_from(bytes).is_ok_and(crate::feed_parts::fits_frame_len))
}

/// Memo key for the shape revision: row count and highest rowid (as the
/// prefix memo uses), plus this connection's write counter and SQLite's
/// counter of commits by other connections. Any write to the table moves at
/// least one of them, so a stale revision is never reused. Fact writes also
/// move the counters and only cost a recomputation.
type MemoKey = (i64, i64, i64, u64);

fn memo_key(store: &Store) -> Result<MemoKey> {
    let (count, max_rowid) = store.conn.query_row(
        "SELECT COUNT(*), COALESCE(MAX(rowid), 0) FROM shapes",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let version = store
        .conn
        .query_row("PRAGMA data_version", [], |row| row.get(0))?;
    Ok((count, max_rowid, version, store.conn.total_changes()))
}

fn memoized(store: &Store) -> Result<Option<String>> {
    let key = memo_key(store)?;
    Ok(match &*store.shapes_revision.borrow() {
        Some((held, revision)) if *held == key => Some(revision.clone()),
        _ => None,
    })
}

/// The current table's revision, recomputed only when the table may have
/// changed since the last read on this connection.
pub(crate) fn revision(store: &Store) -> Result<String> {
    match memoized(store)? {
        Some(revision) => Ok(revision),
        None => Ok(Snapshot::read(store)?.revision),
    }
}

/// What a complete source poll must attach.
#[cfg(any(test, not(target_arch = "wasm32")))]
pub(crate) enum Change {
    /// The follower already holds this revision.
    Same,
    /// The history cannot fit in one frame.
    Oversized,
    /// A new full table.
    New(Snapshot),
}

/// Compare the current table with the revision this session already sent.
/// A memo hit costs two aggregate reads and loads no Turtle.
#[cfg(any(test, not(target_arch = "wasm32")))]
pub(crate) fn changed(store: &Store, held: Option<&str>) -> Result<Change> {
    if held.is_some() && memoized(store)?.as_deref() == held {
        return Ok(Change::Same);
    }
    if oversized(store)? {
        return Ok(Change::Oversized);
    }
    let snapshot = Snapshot::read(store)?;
    Ok(if held == Some(snapshot.revision.as_str()) {
        Change::Same
    } else {
        Change::New(snapshot)
    })
}

pub(crate) struct Snapshot {
    rows: Vec<Row>,
    pub revision: String,
}

impl Snapshot {
    /// Read and hash the whole table. Outside a write transaction, the
    /// revision is memoized for [`revision`] when the table did not move
    /// during the read.
    pub fn read(store: &Store) -> Result<Self> {
        let before = memo_key(store)?;
        let snapshot = Self::load(store)?;
        if before == memo_key(store)?
            && store.conn.transaction_state(Some(rusqlite::MAIN_DB))?
                != rusqlite::TransactionState::Write
        {
            store
                .shapes_revision
                .replace(Some((before, snapshot.revision.clone())));
        }
        Ok(snapshot)
    }

    fn load(store: &Store) -> Result<Self> {
        let mut statement = store.conn.prepare(
            "SELECT name,turtle,loaded_at,valid_from,valid_to,tx FROM shapes ORDER BY rowid",
        )?;
        let rows = statement
            .query_map([], |r| {
                Ok(Row {
                    name: r.get(0)?,
                    turtle: r.get(1)?,
                    loaded_at: r.get(2)?,
                    valid_from: r.get(3)?,
                    valid_to: r.get(4)?,
                    tx: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Self::new(rows))
    }

    fn new(rows: Vec<Row>) -> Self {
        #[cfg(test)]
        HASHED.with(|n| n.set(n.get() + 1));
        let mut hash = Sha256::new();
        hash.update(b"quipu.shapes/v1\0");
        hash.update(serde_json::to_vec(&rows).expect("shape rows serialize"));
        Self {
            rows,
            revision: hex::encode(hash.finalize()),
        }
    }
}

fn message(coverage_signature: &str, revision: &str) -> Vec<u8> {
    format!("quipu.shapes/v1\0{coverage_signature}\0{revision}").into_bytes()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    revision: String,
    signature: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    rows: Option<Vec<Row>>,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn attach(
    data: &mut Value,
    key: &crate::signing::SigningIdentity,
    revision: &str,
    snapshot: Option<Snapshot>,
) {
    let signature = key.sign(&message(
        data["signature"].as_str().unwrap_or_default(),
        revision,
    ));
    data["shapes_v1"] = serde_json::json!(Frame {
        revision: revision.into(),
        signature,
        rows: snapshot.map(|s| s.rows),
    });
}

/// The rowids to install `rows` under. Readers identify a history by its row
/// count and highest rowid (see `crate::compact::shared`), and an install is
/// the only write that replaces rows. A table that continues the held one keeps
/// the held rowids, so readers replay only what was added. Every other row
/// goes above all rowids in use, so a different history has a new identity.
fn rowids(store: &Store, rows: &[Row]) -> Result<Vec<i64>> {
    let mut statement = store
        .conn
        .prepare("SELECT rowid, turtle FROM shapes ORDER BY rowid")?;
    let held = statement
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let continues = held.len() <= rows.len()
        && held
            .iter()
            .zip(rows)
            .all(|((_, turtle), row)| *turtle == row.turtle);
    let used = held.last().map_or(0, |(rowid, _)| *rowid);
    let next = used.max(store.prefix_memo.highest_rowid(store)) + 1;
    let kept = held.iter().map(|(rowid, _)| *rowid);
    Ok(kept
        .filter(|_| continues)
        .chain(next..)
        .take(rows.len())
        .collect())
}

/// Run inside the coverage transaction. A reference is valid only after
/// receiving a complete table in this session, even for the empty table.
pub(crate) fn install(
    store: &Store,
    data: &Value,
    key: &str,
    held: Option<&str>,
) -> Result<Option<String>> {
    let Ok(frame) = serde_json::from_value::<Frame>(data["shapes_v1"].clone()) else {
        return Ok(None);
    };
    let bytes = message(
        data["signature"].as_str().unwrap_or_default(),
        &frame.revision,
    );
    if !crate::signing::verify_hex(key, &bytes, &frame.signature) {
        return Ok(None);
    }
    if let Some(rows) = frame.rows {
        let snapshot = Snapshot::new(rows);
        if snapshot.revision != frame.revision {
            return Ok(None);
        }
        let rowids = rowids(store, &snapshot.rows)?;
        store.conn.execute("DELETE FROM shapes", [])?;
        let mut insert = store.conn.prepare(
            "INSERT INTO shapes(rowid,name,turtle,loaded_at,valid_from,valid_to,tx) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        )?;
        for (rowid, r) in rowids.into_iter().zip(snapshot.rows) {
            insert.execute(rusqlite::params![
                rowid,
                r.name,
                r.turtle,
                r.loaded_at,
                r.valid_from,
                r.valid_to,
                r.tx
            ])?;
        }
        store.shapes_revision.replace(None);
    } else if held != Some(&frame.revision) {
        return Ok(None);
    }
    Ok((Snapshot::load(store)?.revision == frame.revision).then_some(frame.revision))
}

#[cfg(test)]
thread_local! {
    static HASHED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[path = "replicate_shapes_tests.rs"]
mod tests;
