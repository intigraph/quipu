//! Cutover transition validation over the canonical lifecycle journal.
use super::*;
pub(crate) use crate::store::set_lifecycle::journal::{Binding, Journal, Record, Step};

pub(super) fn open(path: &Path, binding: &Binding, execute: bool) -> Result<Journal> {
    let mut journal = Journal::existing(path, binding, execute)?;
    let records = std::mem::take(&mut journal.records);
    for record in records {
        if record.set_id != binding.set_id {
            return Err(refused("coordinator set binding differs"));
        }
        journal.check(&record)?;
        journal.records.push(record);
    }
    Ok(journal)
}

impl Journal {
    pub(super) fn last(&self, set: &str, graph: &str) -> Option<&Record> {
        self.records
            .iter()
            .rev()
            .find(|r| r.set_id == set && r.member_graph_iri == graph)
    }
    fn check(&self, record: &Record) -> Result<()> {
        let previous = self.last(&record.set_id, &record.member_graph_iri);
        let legal = match previous {
            None => record.step == Step::Admitted,
            Some(old) => {
                old.owner_file_epoch == record.owner_file_epoch
                    && matches!(
                        (old.step, record.step),
                        (Step::Admitted, Step::Fenced)
                            | (Step::Fenced, Step::Forwarded)
                            | (Step::Forwarded, Step::Published)
                            | (Step::Published, Step::Reconciling)
                            | (Step::Reconciling, Step::Reversed)
                            | (Step::Reversed, Step::Retired)
                    )
                    && (old.step == Step::Admitted
                        || old.legacy_current_digest == record.legacy_current_digest)
            }
        };
        if !legal
            || record.set_id.is_empty()
            || record.owner_file_epoch.is_empty()
            || record.tx_id < 0
            || record.ts.is_empty()
            || record.member_graph_iri == crate::schema::ROOT_GRAPH_IRI
            || oxrdf::NamedNode::new(&record.member_graph_iri).is_err()
            || (record.step == Step::Admitted && record.legacy_current_digest.is_some())
            || (record.step != Step::Admitted
                && (record
                    .legacy_current_digest
                    .as_ref()
                    .is_none_or(|d| d.len() != 64)
                    || !record
                        .legacy_current_digest
                        .as_deref()
                        .unwrap_or_default()
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit())))
        {
            return Err(refused("invalid coordinator transition or member record"));
        }
        Ok(())
    }
}
