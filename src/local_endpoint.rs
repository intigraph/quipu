//! One local endpoint over a shared read relay and per-lead writable minis
//! (docs/design/local-endpoint.md).
//!
//! A validated [`LocalManifest`] names every local graph set: at most one
//! `relay` (read-only, replicated by a separate applier), any number of
//! `bound_mini` sets (a lead's work and draft graphs) and `standalone` sets
//! (no-export private graphs with no home). Membership is admitted through the
//! [`GraphSetCatalog`](crate::graph_catalog::GraphSetCatalog) checks: exact
//! non-ROOT IRIs, one physical owner per member, one writer per file.
//!
//! The endpoint chooses the store; a caller chooses only a dataset and an
//! operation. Every refusal precedes mutation and carries a stable `reason`.
//! A successful local write means the mini committed it. Only a home receipt
//! proves publication, and this endpoint never contacts home: it stores no
//! bearer and forwards no request body, even on `home_required`.
//!
//! Reads for one principal open a composition that attaches only the sets
//! that principal holds a grant on, so another tenant's files are never
//! opened on that principal's behalf.

use serde_json::{Value, json};

mod compose;
mod episode;
mod fence;
mod lag;
#[cfg(all(feature = "server", unix))]
pub mod listen;
mod manifest;
mod open;
mod provenance;
mod read;
mod row_graphs;
#[cfg(all(feature = "server", unix))]
pub mod serve;
mod shapes;
mod state;
mod write;

pub use lag::RelayLagMetric;
pub use manifest::{Disposition, GrantMode, LocalGrant, LocalManifest, LocalSet, SetKind};
pub use open::LocalEndpoint;

/// The reserved action key for a batch subject that carries no `rdf:type`.
pub const UNTYPED_ACTION: &str = "untyped";

/// A transport-neutral endpoint answer: status, JSON body and headers.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalResponse {
    /// HTTP status code.
    pub status: u16,
    /// JSON body. A refusal carries `error` and a stable `reason`.
    pub body: Value,
    /// Response headers, such as relay coverage evidence.
    pub headers: Vec<(String, String)>,
}

impl LocalResponse {
    pub(crate) fn ok(body: Value) -> Self {
        Self {
            status: 200,
            body,
            headers: Vec::new(),
        }
    }

    /// A typed refusal. Knot client errors also carry `reason_code`.
    pub(crate) fn refuse(status: u16, reason: &str, error: &str) -> Self {
        Self {
            status,
            body: json!({"error": error, "reason": reason, "reason_code": reason}),
            headers: Vec::new(),
        }
    }

    pub(crate) fn with(mut self, field: &str, value: Value) -> Self {
        self.body[field] = value;
        self
    }

    /// The stable refusal reason, if this is a refusal.
    #[must_use]
    pub fn reason(&self) -> Option<&str> {
        self.body.get("reason").and_then(Value::as_str)
    }

    /// The value of one response header.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[cfg(test)]
mod tests;
