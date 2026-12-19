//! Single-graph conditional additions. Only the server constructs retractions.
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{CAPABILITY, WriteGrant, WriteOperation, check_capability, denied};
use crate::store::{Datum, conditional::ExpectedValue};
use crate::{Error, Op, Result, Store, Value};

/// Owner-selected bounds for conditional additions on one graph.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CasScope {
    /// Absolute IRI prefix that the parent subject must extend.
    pub subject_prefix: String,
    /// Predicates callers may add to the parent or its empty child.
    pub predicates: BTreeSet<String>,
    /// Server-managed integer incremented on success.
    pub revision_predicate: String,
    /// Server-managed modification timestamp.
    pub modified_predicate: String,
}

fn iri(s: &str) -> bool {
    s.len() <= 2048 && oxrdf::NamedNode::new(s).is_ok()
}

impl CasScope {
    fn valid(&self) -> bool {
        iri(&self.subject_prefix)
            && iri(&self.revision_predicate)
            && iri(&self.modified_predicate)
            && self.revision_predicate != self.modified_predicate
            && (1..=64).contains(&self.predicates.len())
            && self.predicates.iter().all(|p| iri(p))
            && !self.predicates.contains(&self.revision_predicate)
            && !self.predicates.contains(&self.modified_predicate)
    }

    fn covers(&self, request: &Request) -> bool {
        request.subject.starts_with(&self.subject_prefix)
            && request.subject.len() > self.subject_prefix.len()
            && request
                .additions
                .iter()
                .all(|a| self.predicates.contains(&a.predicate))
    }
}

pub(super) fn validate(grant: &WriteGrant) -> Result<()> {
    match (
        &grant.cas_scope,
        grant.operations.contains(&WriteOperation::Cas),
    ) {
        (Some(scope), true) if grant.operations.len() == 1 && scope.valid() => Ok(()),
        (None, false) => Ok(()),
        _ => Err(denied()),
    }
}

/// Conditional additions submitted to `POST /cas`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Named graph used to select the owner and authorization policy.
    pub graph: String,
    subject: String,
    expected_revision: i64,
    absent_subject: String,
    additions: Vec<Addition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Addition {
    subject: String,
    predicate: String,
    value: Object,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Object {
    String(String),
    Integer(i64),
    Iri(String),
    DateTime(String),
}

const DATE_TIME: &str = "http://www.w3.org/2001/XMLSchema#dateTime";

fn date_time(lexical: String) -> Value {
    Value::Typed {
        lexical,
        datatype: DATE_TIME.into(),
    }
}

impl Object {
    fn resolve(&self, store: &Store) -> Result<Value> {
        Ok(match self {
            Self::String(s) => Value::Str(s.clone()),
            Self::Integer(i) => Value::Int(*i),
            Self::Iri(s) if iri(s) => Value::Ref(store.intern(s)?),
            Self::DateTime(s) if crate::time::epoch_of_rfc3339(s).is_some() => date_time(s.clone()),
            _ => return Err(denied()),
        })
    }
}

/// Metadata returned after a successful conditional write.
#[derive(Debug, Serialize)]
pub struct Receipt {
    /// Transaction ID local to the owning store.
    pub tx: i64,
    /// Parent revision after the increment.
    pub revision: i64,
    /// Timestamp stored on the parent.
    pub modified: String,
}

/// Installed only for one graph under BEGIN IMMEDIATE. An update grant
/// alone never chooses metadata predicates. Its policy comes from config.
#[derive(Default)]
pub(crate) struct Authority {
    scopes: Vec<CasScope>,
    update: bool,
    batch: Option<Vec<Datum>>,
}

impl Authority {
    pub(crate) fn include(&mut self, scope: Option<CasScope>) {
        match scope {
            Some(scope) => self.scopes.push(scope),
            None => self.update = true,
        }
    }

    fn select(&self, request: &Request, policy: Option<&CasScope>) -> Result<CasScope> {
        let mut matches = self
            .scopes
            .iter()
            .chain(policy.filter(|_| self.update))
            .filter(|s| s.valid() && s.covers(request));
        let scope = matches.next().ok_or_else(denied)?;
        if matches.any(|s| s != scope) {
            return Err(denied());
        }
        Ok(scope.clone())
    }
}

pub(crate) fn restricted() -> bool {
    CAPABILITY.with(|slot| slot.borrow().as_ref().is_some_and(|c| c.cas.is_some()))
}

fn authority<T>(work: impl FnOnce(&mut Authority) -> Result<T>) -> Result<T> {
    CAPABILITY.with(|slot| {
        let mut slot = slot.borrow_mut();
        work(
            slot.as_mut()
                .and_then(|cap| cap.cas.as_mut())
                .ok_or_else(denied)?,
        )
    })
}

/// Consume the exact, server-built batch once. No other mutation within
/// the enclosing capability can reuse this authorization.
pub(crate) fn check_batch(store: &Store, graph: i64, datums: &[Datum]) -> Result<()> {
    check_capability(store, graph)?;
    let batch = authority(|a| a.batch.take().ok_or_else(denied))?;
    if batch.len() != datums.len()
        || !batch.iter().zip(datums).all(|(a, b)| {
            a.entity == b.entity
                && a.attribute == b.attribute
                && a.value == b.value
                && a.op == b.op
                && a.valid_from == b.valid_from
                && a.valid_to == b.valid_to
        })
    {
        return Err(denied());
    }
    Ok(())
}

impl Store {
    /// Apply a CAS using the owner policy for update writers, if configured.
    pub fn compare_and_append(
        &mut self,
        request: &Request,
        policy: Option<&CasScope>,
    ) -> Result<Receipt> {
        self.with_writer_scope(
            WriteOperation::Cas,
            &BTreeSet::from([request.graph.clone()]),
            |store| store.apply_cas(request, policy),
        )
    }

    fn apply_cas(&mut self, request: &Request, policy: Option<&CasScope>) -> Result<Receipt> {
        let scope = authority(|a| a.select(request, policy))?;
        let graph = self
            .registered_graph_id(&request.graph)?
            .ok_or_else(denied)?;
        check_capability(self, graph)?;
        if !iri(&request.subject)
            || !iri(&request.absent_subject)
            || !request
                .absent_subject
                .strip_prefix(&request.subject)
                .is_some_and(|suffix| suffix.starts_with('/') && suffix.len() > 1)
            || !(1..=256).contains(&request.additions.len())
            || !request
                .additions
                .iter()
                .any(|a| a.subject == request.absent_subject)
            || request
                .additions
                .iter()
                .any(|a| a.subject != request.subject && a.subject != request.absent_subject)
            || request.expected_revision < 0
        {
            return Err(denied());
        }
        let revision = request
            .expected_revision
            .checked_add(1)
            .ok_or_else(denied)?;
        let entity = self.intern(&request.subject)?;
        let slot = self.intern(&request.absent_subject)?;
        let rev = self.intern(&scope.revision_predicate)?;
        let modified = self.intern(&scope.modified_predicate)?;
        if self.entity_in_graph(slot, graph)? {
            return Err(Error::ConditionalWriteConflict);
        }
        let facts = self.entity_facts_in_graph(entity, graph)?;
        let mut prior = facts.iter().filter(|f| f.attribute == modified);
        let old = prior.next().map(|f| f.value.clone());
        if prior.next().is_some() {
            return Err(Error::ConditionalWriteConflict);
        }
        let expected = [
            ExpectedValue {
                entity,
                attribute: rev,
                value: Some(Value::Int(request.expected_revision)),
            },
            ExpectedValue {
                entity,
                attribute: modified,
                value: old.clone(),
            },
        ];
        let now = crate::time::now_iso();
        let mut datums = Vec::with_capacity(request.additions.len() + 4);
        let mut push = |entity, attribute, value, op| {
            datums.push(Datum {
                entity,
                attribute,
                value,
                op,
                valid_from: now.clone(),
                valid_to: None,
            });
        };
        push(
            entity,
            rev,
            Value::Int(request.expected_revision),
            Op::Retract,
        );
        push(entity, rev, Value::Int(revision), Op::Assert);
        let timestamp = date_time(now.clone());
        if old.as_ref() != Some(&timestamp) {
            if let Some(value) = old {
                push(entity, modified, value, Op::Retract);
            }
            push(entity, modified, timestamp, Op::Assert);
        }
        for addition in &request.additions {
            let subject = if addition.subject == request.subject {
                entity
            } else {
                slot
            };
            push(
                subject,
                self.intern(&addition.predicate)?,
                addition.value.resolve(self)?,
                Op::Assert,
            );
        }
        authority(|a| {
            a.batch = Some(datums.clone());
            Ok(())
        })?;
        let tx = self.transact_to_graph_if(&datums, &now, None, Some("cas"), graph, &expected)?;
        Ok(Receipt {
            tx,
            revision,
            modified: now,
        })
    }
}
