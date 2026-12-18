//! A maintained project summary over one projection: several group-by
//! dimensions, named filtered counts and an optional certificate, all answered
//! from one read snapshot.
//!
//! A board client (Seeds `info` / `stats`) needs counts by status, type,
//! priority and assignee plus a "ready" count. Asking `/projections` once per
//! dimension costs one round trip each, and each answer can come from a
//! different snapshot, so the client cannot prove the dimensions agree with one
//! another. This answers all of them from one snapshot with one `tx`, so every
//! dimension's groups sum to the same `total` when untruncated.
//!
//! MAINTAINED, NOT CACHED. Every count is an index read over the projection
//! table, which the writing transaction itself keeps current (see the parent
//! module). The answer states that freshness: `freshness.as_of_tx` is the
//! newest committed transaction the snapshot saw, so there is no staleness
//! window to report. Nothing here is stored between calls.
//!
//! BOUNDED. At most [`SUMMARY_MAX_DIMENSIONS`] dimensions and
//! [`SUMMARY_MAX_COUNTS`] named counts, each dimension capped at `max_groups`
//! groups (default 1000) with an explicit `truncated` flag. A named count is a
//! `where` over declared columns, so "ready" is whatever the caller's
//! projection can express (for example `status = open` and an absent
//! `blocked_by` column); a relation the projection does not carry cannot be
//! counted here, and that is the caller's declaration to make, not a guess.

use serde_json::{Map, Value as JsonValue, json};

use super::*;

/// Most dimensions one summary may group by.
pub const SUMMARY_MAX_DIMENSIONS: usize = 8;
/// Most named counts one summary may answer.
pub const SUMMARY_MAX_COUNTS: usize = 8;

/// One named count: its name and its own `where` filters.
pub type SummaryCount<'a> = (&'a str, Vec<(&'a str, &'a [JsonValue])>);

/// What one summary answers. Every part shares `graph` and the base `filters`.
#[derive(Debug, Clone, Default)]
pub struct ProjectionSummary<'a> {
    /// One graph IRI; empty is ROOT.
    pub graph: &'a str,
    /// Base `where` filters applied to the total, every dimension and every
    /// named count.
    pub filters: &'a [(&'a str, &'a [JsonValue])],
    /// Column names (or `"key"`) to group by, each answered separately.
    pub dimensions: &'a [&'a str],
    /// Named counts: each name's own `where`, added to the base filters. A
    /// column may not appear in both, so a count never silently narrows to an
    /// empty intersection.
    pub counts: &'a [SummaryCount<'a>],
    /// Group cap per dimension; 0 is the aggregate default (1000).
    pub max_groups: usize,
    /// Certify the projection against a class, over the whole `graph`.
    pub certificate: Option<ProjectionCertificate<'a>>,
}

fn count_name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn validate_summary(q: &ProjectionSummary<'_>) -> Result<()> {
    let bad = |m: String| Err(Error::InvalidValue(format!("summary {m}")));
    if q.dimensions.len() > SUMMARY_MAX_DIMENSIONS {
        return bad(format!("takes at most {SUMMARY_MAX_DIMENSIONS} dimensions"));
    }
    if q.counts.len() > SUMMARY_MAX_COUNTS {
        return bad(format!("takes at most {SUMMARY_MAX_COUNTS} counts"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for d in q.dimensions {
        if !seen.insert(*d) {
            return bad(format!("dimension {d:?} listed twice"));
        }
    }
    let mut names = std::collections::BTreeSet::new();
    for (name, filters) in q.counts {
        if !count_name_ok(name) {
            return bad(format!(
                "count name {name:?} must be lowercase letters, digits and _"
            ));
        }
        if !names.insert(*name) {
            return bad(format!("count {name:?} listed twice"));
        }
        if filters.is_empty() {
            return bad(format!(
                "count {name:?} needs a where; the unfiltered count is total"
            ));
        }
        for (c, _) in filters {
            if q.filters.iter().any(|(b, _)| b == c) {
                return bad(format!(
                    "count {name:?} filters {c:?}, which the base where already filters"
                ));
            }
        }
    }
    if q.dimensions.is_empty() && q.counts.is_empty() {
        return bad("needs at least one dimension or count".into());
    }
    Ok(())
}

impl Store {
    /// A project summary: `total`, one group list per dimension, named
    /// counts, the optional certificate and the freshness statement, all from
    /// one read snapshot. See the module docs for the contract.
    pub fn summarize_projection(
        &self,
        def: &ProjectionConfig,
        q: &ProjectionSummary<'_>,
    ) -> Result<JsonValue> {
        validate_summary(q)?;
        let read = if self.conn.is_autocommit() {
            Some(self.conn.unchecked_transaction()?)
        } else {
            None
        };
        let answer = self.summarize_in_snapshot(def, q)?;
        if let Some(read) = read {
            read.commit()?;
        }
        Ok(answer)
    }

    fn summarize_in_snapshot(
        &self,
        def: &ProjectionConfig,
        q: &ProjectionSummary<'_>,
    ) -> Result<JsonValue> {
        let base = |group_by: &'_ [GroupBy<'_>], filters: &'_ [(&'_ str, &'_ [JsonValue])]| {
            let q = ProjectionAggregate {
                graph: q.graph,
                filters,
                group_by,
                max_groups: q.max_groups,
                ..Default::default()
            };
            self.aggregate_projection_in_snapshot(def, &q)
        };
        // The ungrouped aggregate first: it refuses an uninstalled or stale
        // definition before anything else is read.
        let whole = base(&[], q.filters)?;
        let total = whole["total"].clone();
        let mut dimensions = Map::new();
        for d in q.dimensions {
            let a = base(&[GroupBy::Column(d)], q.filters)?;
            dimensions.insert(
                (*d).to_string(),
                json!({"groups": a["groups"], "truncated": a["truncated"]}),
            );
        }
        let mut counts = Map::new();
        for (name, extra) in q.counts {
            let mut filters: Vec<(&str, &[JsonValue])> = q.filters.to_vec();
            filters.extend(extra.iter().copied());
            let a = base(&[], &filters)?;
            counts.insert((*name).to_string(), a["total"].clone());
        }
        let tx = self.latest_tx_id()?;
        let as_of: Option<String> = self
            .conn
            .query_row(
                "SELECT timestamp FROM transactions WHERE id = ?",
                [tx],
                |r| r.get(0),
            )
            .ok();
        let mut answer = json!({
            "name": def.name,
            "graph": q.graph,
            "total": total,
            "dimensions": dimensions,
            "counts": counts,
            "multi_valued_rows": whole["multi_valued_rows"],
            "tx": tx,
            "freshness": {
                "maintained": "in-write-transaction",
                "snapshot": "single",
                "as_of_tx": tx,
                "as_of": as_of,
                "cached": false,
            },
        });
        if let Some(cert) = &q.certificate {
            answer["certificate"] = self.certify_in_snapshot(def, q.graph, cert)?;
        }
        Ok(answer)
    }
}
