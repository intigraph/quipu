//! Store-wide shape history, authenticated as part of one coverage point.
use crate::{Result, Store, signing::SigningIdentity};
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
pub(crate) fn oversized(store: &Store) -> Result<bool> {
    let bytes: i64 = store.conn.query_row(
        "SELECT coalesce(sum(64 + length(CAST(name AS BLOB)) + length(CAST(turtle AS BLOB))
         + length(CAST(loaded_at AS BLOB)) + length(CAST(valid_from AS BLOB))
         + coalesce(length(CAST(valid_to AS BLOB)),0)),0) FROM shapes",
        [],
        |row| row.get(0),
    )?;
    Ok(!usize::try_from(bytes).is_ok_and(crate::feed_parts::fits_frame_len))
}

pub(crate) struct Snapshot {
    rows: Vec<Row>,
    pub revision: String,
}

impl Snapshot {
    pub fn read(store: &Store) -> Result<Self> {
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

pub(crate) fn attach(
    data: &mut Value,
    key: &SigningIdentity,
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
        store.conn.execute("DELETE FROM shapes", [])?;
        let mut insert = store.conn.prepare(
            "INSERT INTO shapes(name,turtle,loaded_at,valid_from,valid_to,tx) VALUES(?1,?2,?3,?4,?5,?6)",
        )?;
        for r in snapshot.rows {
            insert.execute(rusqlite::params![
                r.name,
                r.turtle,
                r.loaded_at,
                r.valid_from,
                r.valid_to,
                r.tx
            ])?;
        }
        store.prefix_cache.replace(None);
    } else if held != Some(&frame.revision) {
        return Ok(None);
    }
    Ok((Snapshot::read(store)?.revision == frame.revision).then_some(frame.revision))
}
