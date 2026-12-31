//! What must hold before a follower starts from a backup: the receipt, the
//! backup file and the live source each state the same store, log epoch and
//! last transaction. A missing value refuses.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use super::{Outcome, StartError, beside, refuse};
use crate::applier::Source;
use crate::follow::Feed;
use crate::store::Store;

/// The receipt format this build reads.
pub const RECEIPT_SCHEMA: &str = "quipu-backup-receipt/v1";
/// A receipt is a few short fields; a larger file is something else.
const RECEIPT_MAX_BYTES: u64 = 1 << 20;

/// What a backup is, stated by its receipt and then read from the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Identity {
    pub(super) source: Source,
    pub(super) latest_tx: i64,
}

pub(super) struct Receipt {
    pub(super) sha256: String,
    pub(super) identity: Identity,
}

pub(super) fn read_receipt(path: &Path) -> Outcome<Receipt> {
    let named = path.display();
    let mut text = String::new();
    let read = File::open(path)
        .and_then(|file| file.take(RECEIPT_MAX_BYTES + 1).read_to_string(&mut text));
    match read {
        Err(error) => return refuse(format!("cannot read the receipt {named}: {error}")),
        Ok(n) if n as u64 > RECEIPT_MAX_BYTES => {
            return refuse(format!("{named} is too large to be a backup receipt"));
        }
        Ok(_) => {}
    }
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return refuse(format!("the receipt {named} is not JSON"));
    };
    let field = |name: &str| match json[name].as_str().map(str::trim) {
        Some(value) if !value.is_empty() => Ok(value.to_string()),
        _ => refuse(format!("the receipt does not state {name}")),
    };
    let schema = field("schema")?;
    if schema != RECEIPT_SCHEMA {
        return refuse(format!("the receipt is {schema:?}, not {RECEIPT_SCHEMA:?}"));
    }
    let integrity = field("integrity_check")?;
    if integrity != "ok" {
        return refuse(format!(
            "the receipt says the backup's integrity check was {integrity:?}, not \"ok\""
        ));
    }
    let sha256 = field("sha256")?.to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return refuse("the receipt's sha256 is not 64 hexadecimal digits");
    }
    let Some(latest_tx) = json["latest_tx"].as_i64() else {
        return refuse("the receipt does not state latest_tx as an integer");
    };
    Ok(Receipt {
        sha256,
        identity: Identity {
            source: Source {
                store_id: field("store_id")?,
                log_epoch: field("log_epoch")?,
            },
            latest_tx,
        },
    })
}

/// What must stay the same while the backup is hashed and copied.
#[derive(PartialEq, Eq)]
pub(super) struct Stamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    inode: (u64, u64, i64, i64),
}

pub(super) fn stamp(backup: &Path) -> Outcome<Stamp> {
    let named = backup.display();
    let meta = match fs::metadata(backup) {
        Ok(meta) if meta.is_file() => meta,
        Ok(_) => return refuse(format!("the backup {named} is not a regular file")),
        Err(error) => return refuse(format!("cannot read the backup {named}: {error}")),
    };
    // The hash covers one file. Pages in a log beside it would be lost.
    for suffix in ["-wal", "-journal"] {
        let log = beside(backup, suffix);
        if fs::metadata(&log).is_ok_and(|m| m.len() > 0) {
            return refuse(format!(
                "{} holds pages the backup file lacks; take the backup as one file",
                log.display()
            ));
        }
    }
    Ok(Stamp {
        len: meta.len(),
        modified: meta.modified().ok(),
        #[cfg(unix)]
        inode: {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
        },
    })
}

pub(super) fn file_sha256(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 20];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            return Ok(hex::encode(hasher.finalize()));
        }
        hasher.update(&buffer[..n]);
    }
}

/// Ask the live source for the first page after the backup. It must be the
/// receipt's store and epoch, must be at least as far, and must serve that page.
pub(super) fn check_source(feed: &mut impl Feed, backup: &Identity) -> Outcome<()> {
    let tx = backup.latest_tx;
    let body = match feed.page(tx, 1) {
        Ok(body) => body,
        Err(error) => {
            return match crate::follow::refusal(&error) {
                Some(reason) => refuse(format!(
                    "the source does not serve its change feed from transaction {tx}: {reason}"
                )),
                None => Err(StartError::Source(error)),
            };
        }
    };
    let page: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    let (Some(store_id), Some(log_epoch), Some(watermark)) = (
        page["source"]["store_id"].as_str(),
        page["source"]["log_epoch"].as_str(),
        page["watermark_tx"].as_i64(),
    ) else {
        return refuse("the source does not state its store id, log epoch and watermark");
    };
    if store_id != backup.source.store_id {
        return refuse(format!(
            "the backup is of store {}, the source is store {store_id}",
            backup.source.store_id
        ));
    }
    if log_epoch != backup.source.log_epoch {
        return refuse(format!(
            "the backup is of log epoch {}, the source is at {log_epoch}: its history was \
             restored or removed since. Take a new backup",
            backup.source.log_epoch
        ));
    }
    if watermark < tx {
        return refuse(format!(
            "the backup ends at transaction {tx}, the source is only at {watermark}"
        ));
    }
    Ok(())
}

/// Read the backup's own identity, after its integrity check.
pub(super) fn inspect(backup: &str) -> Outcome<Identity> {
    let unreadable =
        |error: &dyn std::fmt::Display| format!("the backup is not a readable store: {error}");
    let store =
        Store::open_immutable(backup).map_err(|error| StartError::Refused(unreadable(&error)))?;
    let read = || -> rusqlite::Result<std::result::Result<Identity, String>> {
        let conn = &store.conn;
        let integrity: String = conn.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
        if integrity != "ok" {
            return Ok(Err(format!(
                "the backup fails its integrity check: {integrity}"
            )));
        }
        let follower: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master \
             WHERE type='table' AND name='replica_progress')",
            [],
            |r| r.get(0),
        )?;
        if follower {
            return Ok(Err(
                "the backup is of a follower; take it from the source itself".into(),
            ));
        }
        let latest_tx: i64 =
            conn.query_row("SELECT COALESCE(MAX(id), 0) FROM transactions", [], |r| {
                r.get(0)
            })?;
        let beyond: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM facts WHERE tx > ?1 OR retracted_tx > ?1)",
            [latest_tx],
            |r| r.get(0),
        )?;
        if latest_tx < 1 || beyond {
            return Ok(Err(
                "the backup's transaction log is empty or ends before its facts".into(),
            ));
        }
        Ok(Ok(Identity {
            source: Source {
                store_id: conn
                    .query_row("SELECT store_id FROM store_identity", [], |r| r.get(0))?,
                log_epoch: conn.query_row("SELECT epoch FROM log_epoch", [], |r| r.get(0))?,
            },
            latest_tx,
        }))
    };
    match read() {
        Ok(Ok(identity)) => Ok(identity),
        Ok(Err(reason)) => refuse(reason),
        Err(error) => refuse(unreadable(&error)),
    }
}
