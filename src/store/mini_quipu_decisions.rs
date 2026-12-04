//! Portable graph-qualified decisions. Only ours/theirs; no new merge policy.
use super::{MergePreview, MergeRequest};
use crate::{Result, Store, store::forks_merge::ForkResolutions};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// One portable choice on an exact graph/subject/predicate conflict.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableDecision {
    /// Absolute graph IRI.
    pub graph: String,
    /// Absolute subject IRI (blank node decisions are not portable).
    pub subject: String,
    /// Absolute predicate IRI.
    pub predicate: String,
    /// Ours or theirs; never an arbitrary value or timestamp rule.
    pub choice: Choice,
}

/// Selected side of a conflicting slot.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    /// Keep home's values.
    Ours,
    /// Use the mini's values.
    Theirs,
}

/// Version 1 portable decision document, bound to the exact preview.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionFile {
    /// Must equal 1.
    pub version: u32,
    /// Digest returned by preview before any decisions.
    pub plan_digest: String,
    /// Claimed reviewer, recorded as provenance rather than write authority.
    pub reviewer: String,
    /// Unique graph-qualified conflict slots to resolve.
    pub decisions: Vec<PortableDecision>,
}

pub(super) fn invalid(message: &str) -> crate::Error {
    crate::mini_quipu_refusal::Refusal::InvalidDecision.error(message)
}

impl DecisionFile {
    /// Validate syntax and derive a deterministic digest independent of row order.
    /// Receipt lookup needs only this document, not the mini file or current plan.
    pub fn digest(&self) -> Result<String> {
        let hex = self.plan_digest.strip_prefix("sha256:").unwrap_or("");
        if self.version != 1
            || self.reviewer.trim().is_empty()
            || self.reviewer.chars().any(char::is_control)
            || hex.len() != 64
            || !hex.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(invalid("invalid portable decisions header"));
        }
        let mut rows = BTreeMap::new();
        for row in &self.decisions {
            for iri in [&row.graph, &row.subject, &row.predicate] {
                oxrdf::NamedNode::new(iri.as_str())
                    .map_err(|_| invalid("decision requires absolute IRIs"))?;
            }
            if rows
                .insert((&row.graph, &row.subject, &row.predicate), row.choice)
                .is_some()
            {
                return Err(invalid("duplicate portable decision slot"));
            }
        }
        let ordered: Vec<_> = rows.into_iter().collect();
        let bytes = serde_json::to_vec(&(self.version, &self.plan_digest, &self.reviewer, ordered))
            .map_err(|e| crate::Error::Serialization(e.to_string()))?;
        Ok(crate::share::sha256(&bytes))
    }

    pub(super) fn validate_plan(&self, preview: &MergePreview) -> Result<()> {
        self.digest()?;
        if self.plan_digest != preview.plan_digest {
            return Err(invalid("stale plan_digest; nothing was written"));
        }
        let conflicts: BTreeSet<_> = preview
            .conflicts
            .iter()
            .map(|c| {
                (
                    c.graph.as_str(),
                    c.record.subject.as_str(),
                    c.record.predicate.as_str(),
                )
            })
            .collect();
        for row in &self.decisions {
            let subject = format!("<{}>", row.subject);
            if !conflicts.contains(&(row.graph.as_str(), subject.as_str(), row.predicate.as_str()))
            {
                return Err(invalid(
                    "decision names a slot that is not in conflict; nothing was written",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn resolutions(
        &self,
        home: &Store,
        mini: &Store,
        graph: &str,
    ) -> Result<ForkResolutions> {
        let mut out = ForkResolutions::new();
        for row in self.decisions.iter().filter(|r| r.graph == graph) {
            let e = home.intern(&row.subject)?;
            let a = home.intern(&row.predicate)?;
            let source = match row.choice {
                Choice::Ours => home,
                Choice::Theirs => mini,
            };
            let g = super::plan::graph_of(source, graph)?
                .ok_or_else(|| invalid("missing decision graph"))?;
            let mut values = Vec::new();
            if let (Some(se), Some(sa)) =
                (source.lookup(&row.subject)?, source.lookup(&row.predicate)?)
            {
                for fact in source.entity_facts_in_graph(se, g)? {
                    if fact.attribute == sa {
                        values.push(super::plan::carried(home, source, fact, false)?.value);
                    }
                }
            }
            out.insert((e, a), values);
        }
        Ok(out)
    }
}

pub(super) fn check_request(req: &MergeRequest<'_>, file: &DecisionFile) -> Result<()> {
    if req.decided.is_some() {
        return Err(invalid("cannot combine native and portable decisions"));
    }
    file.digest().map(|_| ())
}
