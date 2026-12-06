//! A closed three-variable pattern, never a general masking/template language.
use crate::store::attested_write::Proposal;
use crate::{Result, writer_scope::denied};
use serde::{Deserialize, Serialize};

mod manifest;
mod normalize;
pub use manifest::{Fields, RequestPin};

pub const MARKER_ID: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Choose,
    Later,
    Comment,
}
impl Action {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Choose => "choose",
            Self::Later => "later",
            Self::Comment => "comment",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slots {
    pub operation_id: String,
    pub operation_prefix: String,
    pub action: String,
    pub choice: String,
    pub comment: String,
    pub decided: String,
    pub type_predicate: String,
    pub request: String,
    pub revision: String,
    pub decision_type: String,
    pub comment_type: String,
}

/// Positions refer to the base datum sequence AFTER the optional comment is
/// removed. No predicate, graph or undeclared IRI occurrence is variable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shape {
    pub action: Action,
    pub choice: Option<String>,
    pub prototype: Proposal,
    pub id_datum: usize,
    pub operation_subjects: Vec<usize>,
    pub decided_object: Option<usize>,
    pub absence_expect: usize,
    pub comment_index: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pattern {
    pub version: u32,
    pub slots: Slots,
    pub request: RequestPin,
    pub shapes: Vec<Shape>,
}

impl Pattern {
    pub fn validate(&self) -> Result<()> {
        use std::collections::BTreeSet;
        let predicates = [
            &self.slots.operation_id,
            &self.slots.action,
            &self.slots.choice,
            &self.slots.comment,
            &self.slots.decided,
            &self.slots.type_predicate,
            &self.slots.request,
            &self.slots.revision,
        ];
        let unique: BTreeSet<_> = predicates.iter().map(|p| p.as_str()).collect();
        if self.version != 1
            || unique.len() != 8
            || predicates
                .iter()
                .any(|p| p.len() > 2048 || oxrdf::NamedNode::new(p.as_str()).is_err())
            || self.slots.operation_prefix.len() > 1800
            || oxrdf::NamedNode::new(format!("{}{MARKER_ID}", self.slots.operation_prefix)).is_err()
            || self.shapes.is_empty()
            || self.shapes.len() > 10
            || self.slots.decision_type == self.slots.comment_type
            || [&self.slots.decision_type, &self.slots.comment_type]
                .iter()
                .any(|t| t.len() > 2048 || oxrdf::NamedNode::new(t.as_str()).is_err())
        {
            return Err(denied());
        }
        let snapshot = self.request.snapshot()?;
        let mut declared = BTreeSet::new();
        for shape in &self.shapes {
            if !snapshot.permits(shape.action, shape.choice.as_deref())
                || !declared.insert((shape.action, shape.choice.clone()))
            {
                return Err(denied());
            }
            normalize::normalize(self, shape, &shape.prototype, true)?;
        }
        // Every displayed action/choice is admitted; do not silently preselect
        // one human answer by leaving the other buttons without authority.
        let expected = snapshot.alternatives();
        if declared != expected || serde_json::to_vec(self).map_err(|_| denied())?.len() > 131072 {
            return Err(denied());
        }
        Ok(())
    }

    /// Domain-separated POLICY digest, never a native receipt/content hash.
    pub fn digest(&self) -> Result<String> {
        use sha2::{Digest, Sha256};
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|_| denied())?;
        let mut hash = Sha256::new();
        hash.update(b"quipu.attest-gateway/pattern/v1\0");
        hash.update(bytes);
        Ok(format!("{:x}", hash.finalize()))
    }

    /// Absolute expiry from the validated, pinned request manifest.
    pub fn expires_at(&self) -> Result<u64> {
        Ok(self.request.snapshot()?.expires_at)
    }

    pub fn unexpired(&self, now: u64) -> Result<()> {
        if now >= self.request.snapshot()?.expires_at {
            return Err(denied());
        }
        Ok(())
    }

    pub fn matches(&self, proposal: &Proposal, now: u64) -> Result<String> {
        self.validate()?;
        let snapshot = self.request.snapshot()?;
        if now >= snapshot.expires_at {
            return Err(denied());
        }
        let mut matched = None;
        for shape in &self.shapes {
            if let Ok((normalized, operation)) = normalize::normalize(self, shape, proposal, false)
            {
                let (prototype, _) = normalize::normalize(self, shape, &shape.prototype, true)?;
                if normalized == prototype {
                    if matched.is_some() {
                        return Err(denied());
                    }
                    matched = Some(operation);
                }
            }
        }
        matched.ok_or_else(denied)
    }
}

#[cfg(test)]
mod tests;
