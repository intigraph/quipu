//! Write admission: verify the owner inside the transaction before mutation.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::manifest::{Disposition, GrantMode, LocalSet, SetKind};
use super::{LocalEndpoint, LocalResponse, UNTYPED_ACTION};
use crate::graph_catalog::WriteRequest;

const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

/// How the trusted action table classifies one validated batch.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Class {
    Local,
    HomeRequired(Vec<String>),
    NotAllowed,
}

impl LocalEndpoint {
    /// `POST /knot` on the local profile: validate the complete mutation and
    /// commit it once through the selected set's own writer.
    ///
    /// Order: identity (401), exact target (400), authority (403
    /// `graph_not_authorized`, identical for hidden and unknown graphs),
    /// catalog route (409), then the set's kind. A relay member is never
    /// written (403 `read_only_graph`). A standalone set admits every
    /// validated class locally and never answers `home_required`. A bound
    /// mini admits only classes its action table declares `local`; a
    /// `home_required` class answers 403 with `target: "main"` and nothing is
    /// forwarded; an undeclared class answers 403 `action_not_allowed`.
    pub fn knot(&self, principal: Option<&str>, input: &Value) -> LocalResponse {
        self.knot_after_admission(principal, input, || {})
    }

    pub(super) fn knot_after_admission(
        &self,
        principal: Option<&str>,
        input: &Value,
        after_admission: impl FnOnce(),
    ) -> LocalResponse {
        let (principal, graph, set) = match self.admit_write(principal, input) {
            Ok(admitted) => admitted,
            Err(response) => return response,
        };
        let Some(turtle) = input.get("turtle").and_then(Value::as_str) else {
            return LocalResponse::refuse(400, "invalid_request", "missing 'turtle' parameter");
        };
        if set.kind == SetKind::BoundMini
            && let Some(refusal) = classify(set.actions.as_ref(), turtle).refusal()
        {
            return refusal;
        }
        after_admission();
        self.commit(principal, graph, set, |store| {
            crate::tool_knot(store, input)
        })
    }

    /// Identity (401), exact target (400), authority (403
    /// `graph_not_authorized`, identical for hidden and unknown graphs),
    /// catalog route (409) and the set's kind (403 `read_only_graph`), in
    /// that order and before any writer opens.
    pub(crate) fn admit_write<'a>(
        &'a self,
        principal: Option<&'a str>,
        input: &'a Value,
    ) -> Result<(&'a str, &'a str, &'a LocalSet), LocalResponse> {
        let Some(principal) = principal.filter(|p| self.manifest.knows(p)) else {
            return Err(LocalResponse::refuse(
                401,
                "local_identity_required",
                "missing or invalid local binding",
            ));
        };
        let graph = exact_target(input)?;
        let Some(mode) = self.grant(principal, graph) else {
            return Err(not_authorized());
        };
        let Some(set) = self.route_write(graph) else {
            return Err(LocalResponse::refuse(
                409,
                "unowned_graph",
                "authorized target lacks a route",
            ));
        };
        if set.kind == SetKind::Relay || mode != GrantMode::Write {
            return Err(LocalResponse::refuse(
                403,
                "read_only_graph",
                "this graph is read-only for this principal",
            ));
        }
        Ok((principal, graph, set))
    }

    /// Route one exact member through the graph-set catalog to its set.
    fn route_write(&self, graph: &str) -> Option<&LocalSet> {
        let set = self.manifest.set_of(graph)?;
        let selection = self
            .catalog
            .plan_batch(&[WriteRequest {
                graph: Some(graph),
                catalog_revision: self.manifest.generation,
                owner_generation: Some(self.manifest.generation),
                policy: &set.policy,
                signed: false,
                cross_graph_context: false,
            }])
            .ok()?;
        (selection.owner.file_id == set.id).then_some(set)
    }

    /// Commit once through the set's writer. Under the writer lock the
    /// grant is checked again, so a revocation that lands after admission
    /// commits nothing, and a standalone no-export pin is re-verified.
    pub(crate) fn commit(
        &self,
        principal: &str,
        graph: &str,
        set: &LocalSet,
        write: impl FnOnce(&mut crate::Store) -> crate::Result<Value>,
    ) -> LocalResponse {
        let Some(writer) = self.writers.get(&set.id) else {
            return LocalResponse::refuse(503, "owner_unavailable", "the set's writer is not open");
        };
        let mut store = writer.lock();
        // Pin the SQLite snapshot before invoking either tool. Its nested
        // savepoints cannot commit independently of this owner check.
        match store.ownership_transaction(|store| {
            super::open::verify_writer_path(store, set)?;
            super::open::verify_owner(store, set, "main")?;
            if !super::open::standalone_pinned(set, store) {
                return Ok(LocalResponse::refuse(
                    403,
                    "no_export",
                    "a no-export policy pin is missing",
                ));
            }
            if self.grant(principal, graph) != Some(GrantMode::Write) {
                return Ok(not_authorized());
            }
            let body = write(store)?;
            super::open::verify_writer_path(store, set)?;
            Ok(LocalResponse::ok(body))
        }) {
            Ok(response) => response,
            Err(e @ (crate::Error::InvalidValue(_) | crate::Error::ValidationFailed { .. })) => {
                LocalResponse::refuse(400, "invalid_request", &e.to_string())
            }
            Err(e @ crate::Error::PolicyDenied(_)) => {
                LocalResponse::refuse(403, "policy_denied", &e.to_string())
            }
            Err(_) => LocalResponse::refuse(
                503,
                "owner_unavailable",
                "the owner could not complete the write",
            ),
        }
    }
}

impl Class {
    /// The refusal for a class that is not admitted locally.
    pub(crate) fn refusal(self) -> Option<LocalResponse> {
        match self {
            Self::Local => None,
            Self::HomeRequired(classes) => Some(
                LocalResponse::refuse(
                    403,
                    "home_required",
                    "this action requires home; send it to home as a separate request",
                )
                .with("target", json!("main"))
                .with("classes", json!(classes)),
            ),
            Self::NotAllowed => Some(LocalResponse::refuse(
                403,
                "action_not_allowed",
                "an operation class is not declared local for this set",
            )),
        }
    }
}

pub(super) fn not_authorized() -> LocalResponse {
    LocalResponse::refuse(403, "graph_not_authorized", "graph is not authorized")
}

/// Require one exact `graph` string. A missing target, a `graphs` list or a
/// non-string or padded spelling is refused before any writer opens.
fn exact_target(input: &Value) -> Result<&str, LocalResponse> {
    if input.get("graphs").is_some() {
        return Err(LocalResponse::refuse(
            400,
            "ambiguous_target",
            "a local write takes exactly one 'graph'",
        ));
    }
    match input.get("graph") {
        None | Some(Value::Null) => Err(LocalResponse::refuse(
            400,
            "graph_required",
            "a local write requires an explicit 'graph'",
        )),
        Some(Value::String(g)) if !g.is_empty() && g.trim() == g => Ok(g),
        Some(_) => Err(LocalResponse::refuse(
            400,
            "ambiguous_target",
            "'graph' must be one exact IRI",
        )),
    }
}

/// Classify the whole batch by the `rdf:type` of every subject. A subject
/// with no type uses [`UNTYPED_ACTION`]. Any `home_required` class sends the
/// batch home; any undeclared class, or a payload this parser cannot read
/// completely, is not allowed.
fn classify(actions: Option<&BTreeMap<String, Disposition>>, turtle: &str) -> Class {
    let Some(actions) = actions else {
        return Class::NotAllowed;
    };
    let Ok(parser) = oxttl::TurtleParser::new().with_base_iri("http://example.org/") else {
        return Class::NotAllowed;
    };
    let mut subjects = BTreeSet::new();
    let mut typed = BTreeSet::new();
    let mut classes = BTreeSet::new();
    for triple in parser.for_reader(turtle.as_bytes()) {
        let Ok(triple) = triple else {
            return Class::NotAllowed;
        };
        let subject = triple.subject.to_string();
        if triple.predicate.as_str() == RDF_TYPE {
            let oxrdf::Term::NamedNode(class) = triple.object else {
                return Class::NotAllowed;
            };
            classes.insert(class.into_string());
            typed.insert(subject.clone());
        }
        subjects.insert(subject);
    }
    if subjects.iter().any(|s| !typed.contains(s)) {
        classes.insert(UNTYPED_ACTION.to_owned());
    }
    decide(actions, classes)
}

/// Decide a batch from its complete class set. Any `home_required` class
/// sends it home; an empty set or any undeclared class is not allowed.
pub(crate) fn decide(actions: &BTreeMap<String, Disposition>, classes: BTreeSet<String>) -> Class {
    let mut home = Vec::new();
    let mut allowed = !classes.is_empty();
    for class in classes {
        match actions.get(&class) {
            Some(Disposition::Local) => {}
            Some(Disposition::HomeRequired) => home.push(class),
            None => allowed = false,
        }
    }
    if !home.is_empty() {
        Class::HomeRequired(home)
    } else if allowed {
        Class::Local
    } else {
        Class::NotAllowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(entries: &[(&str, Disposition)]) -> BTreeMap<String, Disposition> {
        entries.iter().map(|(k, v)| ((*k).into(), *v)).collect()
    }

    #[test]
    fn classification_is_closed_and_home_wins() {
        let t = table(&[
            ("urn:x:Note", Disposition::Local),
            ("urn:x:Directive", Disposition::HomeRequired),
        ]);
        let note = "<urn:a> a <urn:x:Note> .";
        let directive = "<urn:a> a <urn:x:Note> . <urn:b> a <urn:x:Directive> .";
        let unknown = "<urn:a> a <urn:x:Other> .";
        let untyped = "<urn:a> <urn:x:p> 1 .";
        assert_eq!(classify(Some(&t), note), Class::Local);
        assert_eq!(
            classify(Some(&t), directive),
            Class::HomeRequired(vec!["urn:x:Directive".into()])
        );
        assert_eq!(classify(Some(&t), unknown), Class::NotAllowed);
        assert_eq!(classify(Some(&t), untyped), Class::NotAllowed);
        assert_eq!(classify(Some(&t), "not turtle <"), Class::NotAllowed);
        assert_eq!(classify(None, note), Class::NotAllowed);
        let with_untyped = table(&[(UNTYPED_ACTION, Disposition::Local)]);
        assert_eq!(classify(Some(&with_untyped), untyped), Class::Local);
    }
}
