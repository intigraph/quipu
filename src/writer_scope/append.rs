//! Predicate-scoped, append-only writes (`comment_append`). A producer that
//! may only add a comment and a label to work items gets exactly that, not
//! a whole-graph `knot` grant that could also edit or close any item.
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{CAPABILITY, WriteGrant, WriteOperation, denied, is_scoped_request};
use crate::store::Datum;
use crate::{Result, Store};

/// Owner-enrolled append selectors, in addition to the graph instance.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppendScope {
    /// Every written subject IRI must start with, and be longer than, this.
    pub subject_prefix: String,
    /// Every written predicate IRI must be one of these exactly.
    pub predicates: BTreeSet<String>,
}

pub(super) fn validate(grant: &WriteGrant) -> Result<()> {
    if !grant.operations.contains(&WriteOperation::CommentAppend) {
        return if grant.append_scope.is_some() {
            Err(denied())
        } else {
            Ok(())
        };
    }
    let scope = grant.append_scope.as_ref().ok_or_else(denied)?;
    let iri = |text: &str| text.len() <= 2048 && oxrdf::NamedNode::new(text).is_ok();
    if grant.operations.len() != 1
        || !iri(&scope.subject_prefix)
        || scope.predicates.is_empty()
        || scope.predicates.len() > 64
        || !scope.predicates.iter().all(|p| iri(p))
    {
        return Err(denied());
    }
    Ok(())
}

/// Whether the installed capability limits `graph` to append-scoped writes.
pub(crate) fn restricted(graph: i64) -> bool {
    is_scoped_request()
        && CAPABILITY.with(|slot| {
            slot.borrow()
                .as_ref()
                .is_some_and(|cap| cap.append_scopes.contains_key(&graph))
        })
}

fn admitted(store: &Store, scope: &AppendScope, datum: &Datum) -> Result<bool> {
    if datum.op != crate::types::Op::Assert || datum.valid_to.is_some() {
        return Ok(false);
    }
    let subject = store.resolve(datum.entity)?;
    let predicate = store.resolve(datum.attribute)?;
    Ok(subject.len() > scope.subject_prefix.len()
        && subject.starts_with(&scope.subject_prefix)
        && scope.predicates.contains(&predicate))
}

/// The data-level gate for a write to `graph`. On an append-scoped graph,
/// every datum must be a plain assertion of an allowed predicate on a
/// subject under the prefix; anything else refuses the whole write. Other
/// graphs fall through to the ordinary capability check.
pub(crate) fn check_append(store: &Store, graph: i64, datums: &[Datum]) -> Result<()> {
    if super::cas::restricted() {
        return super::cas::check_batch(store, graph, datums);
    }
    if restricted(graph) {
        let scopes = CAPABILITY.with(|slot| {
            slot.borrow()
                .as_ref()
                .and_then(|cap| cap.append_scopes.get(&graph).cloned())
                .ok_or_else(denied)
        })?;
        // One enrolled scope must cover the entire batch.
        'scope: for scope in &scopes {
            for datum in datums {
                if !admitted(store, scope, datum)? {
                    continue 'scope;
                }
            }
            if !datums.is_empty() {
                return super::check_capability(store, graph);
            }
        }
        return Err(denied());
    }
    super::check_capability(store, graph)
}
