//! Per-principal composition and relay coverage evidence.
//!
//! A principal's reads run on a private, empty composition file that attaches,
//! read-only, exactly the sets holding a member that principal is granted.
//! Another tenant's file is never attached on its behalf, so a probe for B's
//! graph as A meets the same refusal as a graph that does not exist.
use rusqlite::OptionalExtension;
use sha2::{Digest, Sha256};

use super::manifest::{LocalSet, SetKind};
use super::{LocalEndpoint, LocalResponse};
use crate::store::attach::{self, Attachment};
use crate::{Error, Result, Store};

/// Relay coverage observed on the very snapshot a read evaluates.
#[derive(Debug, Default)]
pub(crate) struct Evidence {
    pub(crate) cursor: Option<i64>,
    pub(crate) time: Option<String>,
}

impl Evidence {
    /// Read the relay's signed coverage cursor from `schema` on `store`'s
    /// current read transaction. A cursor for another upstream is unproved.
    pub(crate) fn read(store: &Store, schema: &str, relay: &LocalSet) -> Result<Self> {
        attach::validate_alias(schema).or_else(
            |e| {
                if schema == "main" { Ok(()) } else { Err(e) }
            },
        )?;
        let present: bool = store.conn.query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM {schema}.sqlite_master \
                 WHERE type='table' AND name='replica_coverage')"
            ),
            [],
            |r| r.get(0),
        )?;
        if !present {
            return Ok(Self::default());
        }
        let cursor: Option<i64> = store
            .conn
            .query_row(
                &format!(
                    "SELECT watermark FROM {schema}.replica_coverage WHERE id=1 AND store_id=?1 AND log_epoch=?2"
                ),
                [relay.upstream_store_id.as_deref(), relay.upstream_log_epoch.as_deref()],
                |r| r.get(0),
            )
            .optional()?;
        let time = match cursor {
            Some(watermark) => store
                .conn
                .query_row(
                    &format!(
                        "SELECT timestamp FROM {schema}.replica_coverage_time WHERE watermark=?1"
                    ),
                    [watermark],
                    |r| r.get(0),
                )
                .optional()
                .ok()
                .flatten(),
            None => None,
        };
        Ok(Self { cursor, time })
    }

    /// The replica contract headers. This process holds no freshness proof,
    /// so the staleness bound is the literal `unknown`.
    pub(crate) fn attach(&self, mut response: LocalResponse) -> LocalResponse {
        let unknown = || "unknown".to_owned();
        response.headers.push((
            "x-quipu-replica-source-tx".into(),
            self.cursor.map_or_else(unknown, |c| c.to_string()),
        ));
        response.headers.push((
            "x-quipu-replica-source-time".into(),
            self.time.clone().unwrap_or_else(unknown),
        ));
        response
            .headers
            .push(("x-quipu-relay-staleness-ms".into(), unknown()));
        response
    }

    /// 409 when the cursor is absent or below the requested minimum.
    pub(crate) fn check_minimum(&self, minimum: Option<i64>) -> Option<LocalResponse> {
        let min = minimum?;
        if self.cursor.is_some_and(|c| c >= min) {
            return None;
        }
        Some(not_covered(self.cursor))
    }
}

pub(crate) fn not_covered(cursor: Option<i64>) -> LocalResponse {
    LocalResponse::refuse(
        409,
        "min_source_tx_not_covered",
        "relay coverage does not reach the requested source transaction",
    )
    .with(
        "source_tx",
        cursor.map_or_else(|| "unknown".into(), serde_json::Value::from),
    )
}

/// Parse `X-Quipu-Min-Source-Tx` values: none, or exactly one decimal.
pub(crate) fn minimum(values: &[&str]) -> std::result::Result<Option<i64>, LocalResponse> {
    let invalid = || {
        LocalResponse::refuse(
            400,
            "invalid_min_source_tx",
            "X-Quipu-Min-Source-Tx must be one decimal transaction number",
        )
    };
    match values {
        [] => Ok(None),
        [text] if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) => {
            text.parse().map(Some).map_err(|_| invalid())
        }
        _ => Err(invalid()),
    }
}

impl LocalEndpoint {
    /// The relay set, if this host has one.
    pub(crate) fn relay(&self) -> Option<&LocalSet> {
        self.manifest.sets.iter().find(|s| s.kind == SetKind::Relay)
    }

    /// A read-only composition over exactly `principal`'s sets. Registration
    /// of the attached graphs into the private composition file is refreshed
    /// first, so relay graphs that arrive after activation become readable.
    pub(crate) fn composed_reader(
        &self,
        principal: &str,
        before_snapshot: impl FnOnce(),
    ) -> Result<Store> {
        let sets = self.principal_sets(principal);
        let verify = |store: &Store| {
            sets.iter()
                .try_for_each(|set| super::open::verify_owner(store, set, &set.alias()))
        };
        let mounts: Vec<Attachment> = sets
            .iter()
            .map(|s| Attachment::read_only(&s.alias(), &s.path.to_string_lossy()))
            .collect();
        let path = self.composition_path(principal);
        let file = path
            .to_str()
            .ok_or_else(|| Error::Store("invalid composition path".into()))?;
        {
            let mut writers = self.compositions.lock();
            let exists = super::state::existing(&path)?;
            let writer = match writers.entry(principal.to_owned()) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let writer = if exists {
                        Store::open(file)?
                    } else {
                        Store::create_in_space(file, self.composition_space())?
                    };
                    // This connection only registers graphs and interns shared terms.
                    attach::attach_all(&writer.conn, &mounts)?;
                    entry.insert(writer)
                }
            };
            #[cfg(unix)]
            if !Store::main_file_unchanged(&writer.conn) {
                return Err(Error::Store("composition file moved".into()));
            }
            let tx = writer.conn.unchecked_transaction()?;
            verify(writer)?;
            attach::verify_attached_schema(&writer.conn, &mounts, writer.local_term_space()?)?;
            attach::register_attached_graphs(&writer.conn, &mounts)?;
            share_vocabulary(writer, &mounts)?;
            tx.commit()?;
        }
        before_snapshot();
        if !super::state::existing(&path)? {
            return Err(Error::Store("composition file missing".into()));
        }
        Store::open_checked_reader(file, &mounts, |reader| {
            // Keep this request's snapshot through alias construction and query
            // evaluation. Dropping the private reader ends the read transaction.
            reader.conn.execute_batch("BEGIN DEFERRED")?;
            verify(reader)?;
            // Owners may have advanced since the writer committed. Check the
            // same snapshots that will supply aliases, coverage and facts.
            for sql in missing_shared_terms(&mounts) {
                if reader.conn.prepare(&sql)?.exists([])? {
                    return Err(Error::Store("composition vocabulary is stale".into()));
                }
            }
            Ok(())
        })
    }

    /// One private composition file per principal and generation. The name is
    /// a digest, never derived from a graph IRI or a caller-chosen path.
    pub(super) fn composition_path(&self, principal: &str) -> std::path::PathBuf {
        let digest = hex::encode(Sha256::digest(principal.as_bytes()));
        self.manifest.state_dir.join(format!(
            "compose-{}-g{}.db",
            &digest[..16],
            self.manifest.generation
        ))
    }

    /// A term space no owner file on this host uses.
    fn composition_space(&self) -> i64 {
        self.spaces.values().max().map_or(1, |m| m + 1)
    }
}

/// Intern, in the composition's own file, every IRI that two attached files
/// share. Term aliases resolve toward `main`, so this canonical id is what
/// lets a join meet one entity across a relay fact and a draft fact. The set
/// is bounded by the vocabulary the attached files have in common.
fn share_vocabulary(writer: &Store, mounts: &[Attachment]) -> Result<()> {
    for sql in missing_shared_terms(mounts) {
        let shared: Vec<String> = writer
            .conn
            .prepare(&sql)?
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        for iri in shared {
            writer.intern(&iri)?;
        }
    }
    Ok(())
}

fn missing_shared_terms(mounts: &[Attachment]) -> impl Iterator<Item = String> {
    mounts.iter().enumerate().flat_map(move |(i, left)| {
        mounts[i + 1..].iter().map(move |right| {
            format!(
                "SELECT l.iri FROM {}.terms l JOIN {}.terms r ON r.iri = l.iri \
                 WHERE NOT EXISTS (SELECT 1 FROM main.terms m WHERE m.iri = l.iri)",
                left.alias, right.alias
            )
        })
    })
}

pub(crate) fn unavailable(reason: &str, error: &Error) -> LocalResponse {
    LocalResponse::refuse(503, reason, &error.to_string())
}
