//! Start a new follower from a verified backup of its source, instead of
//! from transaction 0.
//!
//! A follower that starts from nothing replays the whole change feed. A source
//! can hold an old retraction whose valid-time close cannot be recovered; the
//! feed refuses that transaction on purpose, so such a source can never be
//! followed from transaction 0. A backup already holds that history as the
//! source holds it. This module fills a new store from the backup, records the
//! backup's last transaction as the cursor, and lets [`crate::follow`]
//! continue there.
//!
//! - **Explicit.** Nothing starts from a backup unless the operator names the
//!   backup and its receipt.
//! - **Checked before use.** The backup's SHA-256, integrity check, store id,
//!   log epoch and last transaction must equal the receipt, and the live source
//!   must be the same store and epoch and must serve the feed from that
//!   transaction. A value that is missing refuses.
//! - **The cursor comes from the backup.** There is no way to state another.
//! - **History only, by allow-list.** The follower is a new store with its own
//!   store id and epoch. [`CARRIED`] tables are copied into it and nothing
//!   else, so no grant, credential, nonce, enrolment, ownership marker or lease
//!   can arrive. The store then takes writes from the applier only
//!   (`store::replica_guard`).
//! - **All or nothing.** The store is built in a private directory beside the
//!   target and published with one rename that never replaces a file. A killed
//!   start leaves that directory and no target. The next start names it and
//!   refuses.
//!
//! What the feed does not carry, a follower does not hold: shapes, stored
//! queries, datasets, vectors and event logs would stay at the backup's
//! transaction while the facts move on, so they are left out, as they are in a
//! follower that started from nothing.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use sha2::{Digest, Sha256};

use crate::applier::{Applier, Source};
use crate::error::{Error, Result};
use crate::follow::Feed;
use crate::store::{Store, immutable_uri, open_file_immutable};

/// The receipt format this build reads.
pub const RECEIPT_SCHEMA: &str = "quipu-backup-receipt/v1";
/// A receipt is a few short fields; a larger file is something else.
const RECEIPT_MAX_BYTES: u64 = 1 << 20;

/// Every table copied from the backup: the committed history the change feed
/// is made of. Both table catalogues class each one as replicated content.
const CARRIED: &[&str] = &[
    "terms",
    "transactions",
    "transaction_declarations",
    "graphs",
    "graph_creators",
    "facts",
];

/// A mini-store's local binding of its own transactions, added on demand. It
/// is not history, so a backup that has the column loses only that.
const LOCAL_COLUMNS: &[(&str, &str)] = &[("transactions", "mini_declarations_digest")];

/// Why a start did not happen.
#[derive(Debug)]
pub enum StartError {
    /// The backup, its receipt, the source or the target does not allow it.
    Refused(String),
    /// The source could not be asked. Nothing was built.
    Source(std::io::Error),
    /// A local failure while building the new store.
    Store(Error),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(reason) => write!(f, "refused: {reason}"),
            Self::Source(error) => write!(f, "source unavailable: {error}"),
            Self::Store(error) => write!(f, "local store error: {error}"),
        }
    }
}

impl std::error::Error for StartError {}

impl From<Error> for StartError {
    fn from(error: Error) -> Self {
        Self::Store(error)
    }
}

impl From<rusqlite::Error> for StartError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

type Outcome<T> = std::result::Result<T, StartError>;

fn refuse<T>(reason: impl Into<String>) -> Outcome<T> {
    Err(StartError::Refused(reason.into()))
}

fn local(what: &str, error: impl std::fmt::Display) -> StartError {
    StartError::Store(Error::Store(format!("{what}: {error}")))
}

/// A follower that was started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    /// The source it follows.
    pub source: Source,
    /// The backup's last transaction, where the feed continues.
    pub source_tx: i64,
    /// Graphs the backup registers but keeps in other files (frozen or
    /// attached packs). No follower holds them.
    pub graphs_elsewhere: Vec<String>,
}

/// What a backup is, stated by its receipt and then read from the file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Identity {
    source: Source,
    latest_tx: i64,
}

struct Receipt {
    sha256: String,
    identity: Identity,
}

fn read_receipt(path: &Path) -> Outcome<Receipt> {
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

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn present(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn staging_of(target: &Path) -> PathBuf {
    beside(target, ".follow-start")
}

/// The directory an unfinished start left for `target`, or that a start still
/// running uses. `None` once the target exists: a target is published whole.
#[must_use]
pub fn interrupted(target: &str) -> Option<PathBuf> {
    let target = Path::new(target);
    let staging = staging_of(target);
    (!present(target) && present(&staging)).then_some(staging)
}

/// Refuse a target that is anything but absent.
fn require_new_target(target: &Path) -> Outcome<()> {
    let named = target.display();
    if present(target) {
        let follows = target
            .to_str()
            .and_then(|path| Store::open_immutable(path).ok())
            .and_then(|store| crate::applier::map::position(&store).ok().flatten());
        return match follows {
            Some((source, tx, _)) => refuse(format!(
                "{named} already follows {} at transaction {tx}; run follow without \
                 --from-backup to continue it",
                source.store_id
            )),
            None => refuse(format!(
                "{named} already exists; a start from a backup needs a new path"
            )),
        };
    }
    for suffix in [
        "-wal",
        "-shm",
        "-journal",
        ".ownership.json",
        ".ownership.retired",
    ] {
        let sidecar = beside(target, suffix);
        if present(&sidecar) {
            return refuse(format!(
                "{} belongs to an earlier store at this path; move it away or use a new path",
                sidecar.display()
            ));
        }
    }
    if let Some(staging) = target.to_str().and_then(interrupted) {
        return refuse(format!(
            "an earlier start for this path was interrupted or is still running: {} exists. \
             Nothing was published. If no start is running, remove that directory and start again",
            staging.display()
        ));
    }
    Ok(())
}

/// What must stay the same while the backup is hashed and copied.
#[derive(PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    inode: (u64, u64, i64, i64),
}

fn stamp(backup: &Path) -> Outcome<Stamp> {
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

fn file_sha256(path: &Path) -> std::io::Result<String> {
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
fn check_source(feed: &mut impl Feed, backup: &Identity) -> Outcome<()> {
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
fn inspect(backup: &str) -> Outcome<Identity> {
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

/// The private build directory. Dropping it removes it, so only a killed
/// process leaves one behind.
struct Staging(PathBuf);

impl Staging {
    fn create(target: &Path) -> Outcome<Self> {
        let path = staging_of(target);
        let mut builder = fs::DirBuilder::new();
        // The copy holds the whole history: private from creation.
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        // Exclusive: of two starts for one target, the second stops here.
        match builder.create(&path) {
            Ok(()) => Ok(Self(path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => refuse(format!(
                "another start for this path is running: {} exists",
                path.display()
            )),
            Err(e) => Err(local(&format!("cannot create {}", path.display()), e)),
        }
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// `(name, sql)` of each schema object of `kind` on a carried table.
fn objects(conn: &Connection, kind: &str) -> Result<Vec<(String, String)>> {
    let tables = CARRIED.join("','");
    Ok(conn
        .prepare(&format!(
            "SELECT name, sql FROM main.sqlite_master \
             WHERE type = ?1 AND sql IS NOT NULL AND tbl_name IN ('{tables}') ORDER BY name"
        ))?
        .query_map([kind], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

fn columns(conn: &Connection, schema: &str, table: &str) -> Result<Vec<String>> {
    Ok(conn
        .prepare("SELECT name FROM pragma_table_info(?1, ?2) ORDER BY name")?
        .query_map([table, schema], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// The columns to copy. Both files must have the same ones: a column this
/// build does not know, or one the backup lacks, would change the history.
fn shared_columns(conn: &Connection, table: &str) -> Outcome<Vec<String>> {
    let ours = columns(conn, "main", table)?;
    let theirs: Vec<String> = columns(conn, "backup", table)?
        .into_iter()
        .filter(|column| !LOCAL_COLUMNS.contains(&(table, column.as_str())))
        .collect();
    if ours != theirs {
        return refuse(format!(
            "the backup's {table} table has columns {theirs:?}, this build has {ours:?}. \
             Start with the Quipu version that wrote the backup"
        ));
    }
    Ok(ours)
}

/// Fill the new, empty store behind `conn` with the backup's history. `conn`
/// must be the file's only connection.
fn copy_history(
    conn: &Connection,
    backup: &str,
    during: &mut dyn FnMut(Stage),
) -> Outcome<Vec<String>> {
    // Nobody can open this file before it is published, and an interrupted
    // build is thrown away: no log is needed. It is synced before publishing.
    conn.execute_batch(
        "PRAGMA journal_mode=DELETE; PRAGMA synchronous=OFF; PRAGMA foreign_keys=OFF; \
         PRAGMA cache_size=-262144;",
    )?;
    conn.execute("ATTACH DATABASE ?1 AS backup", [immutable_uri(backup)])?;
    let tx = conn.unchecked_transaction()?;
    // Row triggers derive or guard state for one new write at a time. The next
    // open installs them again and rebuilds what they derive (`build` checks).
    for (name, _) in objects(conn, "trigger")? {
        conn.execute_batch(&format!("DROP TRIGGER main.\"{name}\""))?;
    }
    let indexes = objects(conn, "index")?;
    for (name, _) in &indexes {
        conn.execute_batch(&format!("DROP INDEX main.\"{name}\""))?;
    }
    for table in CARRIED {
        conn.execute(&format!("DELETE FROM main.{table}"), [])?;
        let columns = shared_columns(conn, table)?
            .iter()
            .map(|c| format!("\"{c}\""))
            .collect::<Vec<_>>()
            .join(", ");
        // The write order inside a transaction is the row id of `facts`; every
        // other carried table is keyed by its row id already.
        let (columns, filter) = match *table {
            "facts" => (format!("rowid, {columns}"), ""),
            // Their facts are in another file, which a follower does not have.
            "graphs" => (
                columns,
                "WHERE source IS NULL AND COALESCE(lifecycle, '') != 'frozen'",
            ),
            "graph_creators" => (columns, "WHERE g IN (SELECT g FROM main.graphs)"),
            _ => (columns, ""),
        };
        conn.execute(
            &format!(
                "INSERT INTO main.{table} ({columns}) \
                 SELECT {columns} FROM backup.{table} {filter} ORDER BY rowid"
            ),
            [],
        )?;
        during(Stage::Copying);
    }
    for (_, sql) in &indexes {
        conn.execute_batch(sql)?;
    }
    for table in CARRIED {
        if conn
            .prepare(&format!("PRAGMA main.foreign_key_check({table})"))?
            .exists([])?
        {
            return refuse(format!(
                "the backup's {table} table refers to rows it does not carry"
            ));
        }
    }
    let elsewhere = conn
        .prepare(
            "SELECT t.iri FROM backup.graphs g JOIN backup.terms t ON t.id = g.g \
             WHERE g.g NOT IN (SELECT g FROM main.graphs) ORDER BY t.iri",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    tx.commit()?;
    conn.execute_batch("DETACH DATABASE backup")?;
    Ok(elsewhere)
}

/// Build the complete follower at `staged`.
fn build(
    staged: &str,
    backup: &str,
    identity: &Identity,
    sha256: &str,
    during: &mut dyn FnMut(Stage),
) -> Outcome<Vec<String>> {
    let space: i64 = open_file_immutable(backup)?.query_row(
        "SELECT space FROM term_spaces WHERE local = 1",
        [],
        |r| r.get(0),
    )?;
    // A new store: its own store id, epoch and empty authority tables.
    drop(Store::create_in_space(staged, space)?);
    let conn = Connection::open(staged)?;
    let triggers = objects(&conn, "trigger")?;
    let elsewhere = copy_history(&conn, backup, during)?;
    drop(conn);
    let store = Store::open(staged)?;
    if objects(&store.conn, "trigger")? != triggers {
        return Err(local(
            "the new store",
            "opening it did not install its triggers again",
        ));
    }
    Applier::begin_from_backup(&store, &identity.source, identity.latest_tx, sha256)?;
    Ok(elsewhere)
}

/// Points a test can stop at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// One carried table is copied and not committed.
    Copying,
    /// The follower is complete and not published.
    Built,
}

fn sync(path: &Path) -> Outcome<()> {
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|e| local(&format!("cannot sync {}", path.display()), e))
}

/// Create the follower `target` from `backup`, checked against `receipt` and
/// against the live source behind `feed`. [`crate::follow::Follower`] then
/// continues it from [`Started::source_tx`].
///
/// # Errors
/// [`StartError`]. `target` does not exist afterwards unless it did before,
/// and then it is unchanged. The one exception says so in its text: the
/// complete follower is published and only its directory did not sync.
pub fn start(
    target: &str,
    backup: &str,
    receipt: &str,
    feed: &mut impl Feed,
) -> std::result::Result<Started, StartError> {
    start_observed(target, backup, receipt, feed, &mut |_| {})
}

fn start_observed(
    target: &str,
    backup: &str,
    receipt: &str,
    feed: &mut impl Feed,
    during: &mut dyn FnMut(Stage),
) -> std::result::Result<Started, StartError> {
    let target = std::path::absolute(target).map_err(|e| local("invalid target path", e))?;
    require_new_target(&target)?;
    let receipt = read_receipt(Path::new(receipt))?;
    let before = stamp(Path::new(backup))?;
    // Cheap, and it holds for the backup too once that equals its receipt.
    check_source(feed, &receipt.identity)?;

    let staging = Staging::create(&target)?;
    let sha256 = file_sha256(Path::new(backup)).map_err(|e| local("cannot read the backup", e))?;
    if sha256 != receipt.sha256 {
        return refuse(format!(
            "the backup's SHA-256 is {sha256}, the receipt states {}",
            receipt.sha256
        ));
    }
    let identity = inspect(backup)?;
    if identity != receipt.identity {
        return refuse(format!(
            "the backup is store {} epoch {} at transaction {}, the receipt states store {} \
             epoch {} at transaction {}",
            identity.source.store_id,
            identity.source.log_epoch,
            identity.latest_tx,
            receipt.identity.source.store_id,
            receipt.identity.source.log_epoch,
            receipt.identity.latest_tx,
        ));
    }
    let staged = staging.0.join("follower.db");
    let path = staged
        .to_str()
        .ok_or_else(|| local("invalid target path", "it is not UTF-8"))?;
    let graphs_elsewhere = build(path, backup, &identity, &sha256, during)?;
    if stamp(Path::new(backup))? != before {
        return refuse("the backup changed while it was read");
    }
    if fs::metadata(beside(&staged, "-wal")).is_ok_and(|m| m.len() > 0) {
        return Err(local("the new store", "its log was not written back"));
    }
    sync(&staged)?;
    during(Stage::Built);
    // The one step that makes the follower exist. It never replaces a file.
    tempfile::TempPath::try_from_path(&staged)
        .map_err(|e| local("cannot publish", e))?
        .persist_noclobber(&target)
        .map_err(|e| local("cannot publish", e))?;
    if let Some(parent) = target.parent() {
        // Published already: a failure here says so and leaves it in place.
        File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(|e| {
                local(
                    "the follower is published, but its directory did not sync",
                    e,
                )
            })?;
    }
    Ok(Started {
        source: identity.source,
        source_tx: identity.latest_tx,
        graphs_elsewhere,
    })
}

#[cfg(test)]
#[path = "follow_start_tests.rs"]
mod tests;
