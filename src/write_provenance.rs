//! Who and where a write came from, as a CLASS, never as text (aegis-7zp4rc).
//!
//! Writers declare structured provenance in five headers: `X-Quipu-Agent`,
//! `-Harness`, `-Model`, `-Session` and `-Host`. The values are unbounded, so
//! they are never metric labels. What the metric counts is how COMPLETE the
//! declaration was, per committed write transaction and per normalized client:
//!
//! - `complete`: agent, harness and host, plus session and model when the
//!   harness is an agent harness (`claude` or `codex`);
//! - `absent`: none of the five headers;
//! - `partial`: anything in between.
//!
//! A write whose attestation VERIFIED takes agent and session from the key
//! binding instead ([`RequestProvenance::with_verified_identity`]): signed
//! clients omit those headers on purpose, and a header never earns that credit.
//!
//! The request middleware classifies the headers once; this module carries the
//! result to the commit, the same way `write_kind` carries the code path. A
//! refused or rolled-back request commits nothing and so counts nothing.

use std::cell::RefCell;
use std::sync::Arc;

/// The provenance headers, in the order the missing-field metric reports them.
pub const FIELDS: [&str; 5] = ["agent", "harness", "host", "session", "model"];

/// Harnesses that run an agent session, for which session and model are
/// required for a declaration to be complete.
const AGENT_HARNESSES: [&str; 2] = ["claude", "codex"];

/// How complete one request's provenance declaration was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Completeness {
    Complete,
    Partial,
    Absent,
}

impl Completeness {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
            Self::Absent => "absent",
        }
    }
}

/// One request's write provenance: the labels it is counted under, its class,
/// and which REQUIRED fields it lacked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestProvenance {
    /// The normalized client label (bounded by `metrics::normalize_client`).
    pub client: String,
    /// The route template (bounded by the router).
    pub endpoint: String,
    pub completeness: Completeness,
    /// Required fields the request did not declare, as names from `FIELDS`.
    pub missing: Vec<&'static str>,
    /// Bounded caller declarations. Never authenticated identity or metric labels.
    pub declarations: std::collections::BTreeMap<String, String>,
}

/// The header contract's longest value, in characters (all ASCII, so bytes).
pub const MAX_DECLARED_LEN: usize = 128;

/// A header value counts as declared when it meets the header contract:
/// printable ASCII, at most [`MAX_DECLARED_LEN`] characters, with at least one
/// non-space character. A blank, oversized or non-ASCII value is the same as
/// no header: it is neither counted as declared nor stored. Readers still
/// accept the 1024-byte rows written before this cap (aegis-7tt P1).
fn declared(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        v.len() <= MAX_DECLARED_LEN
            && v.bytes().all(|b| (0x20..=0x7e).contains(&b))
            && v.bytes().any(|b| b != b' ')
    })
}

impl RequestProvenance {
    /// Classify one request from its five header values, given in `FIELDS`
    /// order: agent, harness, host, session, model.
    #[must_use]
    pub fn classify(client: &str, endpoint: &str, values: [Option<&str>; 5]) -> Self {
        let present = values.map(declared);
        let agent_harness = values[1]
            .map(str::trim)
            .is_some_and(|h| AGENT_HARNESSES.contains(&h.to_ascii_lowercase().as_str()));
        let required = if agent_harness { 5 } else { 3 };
        let missing: Vec<&'static str> = FIELDS[..required]
            .iter()
            .zip(present)
            .filter(|(_, p)| !p)
            .map(|(f, _)| *f)
            .collect();
        let completeness = if !present.iter().any(|p| *p) {
            Completeness::Absent
        } else if missing.is_empty() {
            Completeness::Complete
        } else {
            Completeness::Partial
        };
        Self {
            client: client.to_string(),
            endpoint: endpoint.to_string(),
            completeness,
            missing,
            declarations: FIELDS
                .into_iter()
                .zip(values)
                .filter_map(|(key, value)| {
                    value
                        .filter(|v| declared(Some(v)))
                        .map(|v| (key.to_string(), v.to_string()))
                })
                .collect(),
        }
    }

    /// This classification once the request's attestation has VERIFIED: the
    /// key binding supplies the agent and the session, so neither counts as
    /// missing whatever the headers said (aegis-7zp4rc.2).
    ///
    /// Signed writers deliberately omit `X-Quipu-Agent`/`-Session`, because
    /// a header must not assert identity on a signed request; the verified
    /// binding is the stronger source. Only the attestation middleware calls
    /// this, after verification, so a header alone can never earn the credit.
    /// Harness, host and (for agent harnesses) model stay as declared.
    #[must_use]
    pub fn with_verified_identity(&self) -> Self {
        let missing: Vec<&'static str> = self
            .missing
            .iter()
            .copied()
            .filter(|f| !matches!(*f, "agent" | "session"))
            .collect();
        let completeness = if missing.is_empty() {
            Completeness::Complete
        } else {
            Completeness::Partial
        };
        Self {
            client: self.client.clone(),
            endpoint: self.endpoint.clone(),
            completeness,
            missing,
            declarations: self.declarations.clone(),
        }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Arc<RequestProvenance>>> = const { RefCell::new(None) };
}

/// Run `f` with `provenance` as this thread's request provenance, restoring
/// the previous one. `None` keeps whatever the thread already had.
pub fn scoped<R>(provenance: Option<Arc<RequestProvenance>>, f: impl FnOnce() -> R) -> R {
    let previous = CURRENT.with(|c| {
        let mut slot = c.borrow_mut();
        let previous = slot.clone();
        if provenance.is_some() {
            *slot = provenance;
        }
        previous
    });
    struct Restore(Option<Arc<RequestProvenance>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let value = self.0.take();
            CURRENT.with(|c| *c.borrow_mut() = value);
        }
    }
    let _restore = Restore(previous);
    f()
}

/// The scoped provenance on this thread, if any (to carry it across a thread
/// hop, and to count it at commit).
#[must_use]
pub fn current() -> Option<Arc<RequestProvenance>> {
    CURRENT.with(|c| c.borrow().clone())
}

#[cfg(test)]
#[path = "write_provenance_tests.rs"]
mod tests;

/// Retain declared provenance inside the fact transaction's savepoint.
pub(crate) fn record(conn: &rusqlite::Connection, tx: i64) -> crate::Result<()> {
    if let Some(provenance) = current() {
        conn.execute(
            "INSERT INTO transaction_declarations (tx, declarations) VALUES (?1, ?2)",
            rusqlite::params![
                tx,
                serde_json::to_string(&provenance.declarations)
                    .map_err(|e| crate::Error::Serialization(e.to_string()))?
            ],
        )?;
    }
    #[cfg(unix)]
    crate::mini_declaration_binding::record(conn, tx)?;
    Ok(())
}

impl crate::Store {
    /// Historical missing declarations remain unknown; never infer a host from actor.
    pub fn transaction_declarations(
        &self,
        tx: i64,
    ) -> crate::Result<Option<std::collections::BTreeMap<String, String>>> {
        use rusqlite::OptionalExtension;
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_master WHERE type='table' AND name='transaction_declarations')",
            [], |row| row.get(0),
        )?;
        if !exists {
            return Ok(None);
        }
        let value: Option<String> = self
            .conn
            .query_row(
                "SELECT declarations FROM main.transaction_declarations WHERE tx=?1",
                [tx],
                |row| row.get(0),
            )
            .optional()?;
        value
            .map(|text| {
                serde_json::from_str(&text).map_err(|e| crate::Error::Serialization(e.to_string()))
            })
            .transpose()
    }
}
