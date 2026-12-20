//! `POST /episode` through the same admission as `/knot`.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::manifest::{Disposition, SetKind};
use super::write::{Class, decide};
use super::{LocalEndpoint, LocalResponse, UNTYPED_ACTION};

impl LocalEndpoint {
    /// `POST /episode` on the local profile. The episode's `graph` is the
    /// exact target, and admission is the `/knot` order: identity, target,
    /// authority, route and kind, all before any writer opens. A standalone
    /// set commits every validated class. On a bound mini the class of every
    /// node's type, expanded in the writer's namespace, must be declared
    /// `local`; a governed class answers 403 `home_required` with
    /// `target: "main"` and nothing is forwarded.
    pub fn episode(&self, principal: Option<&str>, input: &Value) -> LocalResponse {
        let (principal, graph, set) = match self.admit_write(principal, input) {
            Ok(admitted) => admitted,
            Err(response) => return response,
        };
        if set.kind == SetKind::BoundMini {
            let Some(writer) = self.writers.get(&set.id) else {
                return LocalResponse::refuse(
                    503,
                    "owner_unavailable",
                    "the set's writer is not open",
                );
            };
            let base_ns = writer.lock().base_ns().to_owned();
            if let Some(refusal) = classify(set.actions.as_ref(), input, &base_ns).refusal() {
                return refusal;
            }
        }
        self.commit(principal, graph, set, |store| {
            crate::tool_episode(store, input)
        })
    }
}

/// Classify an episode by every node's type IRI. A node without a type uses
/// [`UNTYPED_ACTION`]; an episode this parser cannot read is not allowed.
fn classify(
    actions: Option<&BTreeMap<String, Disposition>>,
    input: &Value,
    base_ns: &str,
) -> Class {
    let Some(actions) = actions else {
        return Class::NotAllowed;
    };
    let Ok(episode) = serde_json::from_value::<crate::episode::Episode>(input.clone()) else {
        return Class::NotAllowed;
    };
    let classes: BTreeSet<String> = episode
        .nodes
        .iter()
        .map(|node| {
            match node
                .node_type
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                Some(t) => crate::episode::node_type_iri(t, base_ns),
                None => UNTYPED_ACTION.to_owned(),
            }
        })
        .collect();
    decide(actions, classes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn episode_classes_expand_in_the_writer_namespace() {
        let table: BTreeMap<String, Disposition> = [
            ("urn:x:Note".to_owned(), Disposition::Local),
            ("urn:x:Directive".to_owned(), Disposition::HomeRequired),
        ]
        .into();
        let ep = |types: &[&str]| {
            json!({"name": "e", "graph": "urn:g",
                   "nodes": types.iter().enumerate()
                       .map(|(i, t)| json!({"name": format!("n{i}"), "type": t}))
                       .collect::<Vec<_>>()})
        };
        assert_eq!(
            classify(Some(&table), &ep(&["Note"]), "urn:x:"),
            Class::Local
        );
        assert_eq!(
            classify(Some(&table), &ep(&["Note", "Directive"]), "urn:x:"),
            Class::HomeRequired(vec!["urn:x:Directive".into()])
        );
        assert_eq!(
            classify(Some(&table), &ep(&["Other"]), "urn:x:"),
            Class::NotAllowed
        );
        assert_eq!(
            classify(Some(&table), &ep(&[]), "urn:x:"),
            Class::NotAllowed
        );
        assert_eq!(
            classify(Some(&table), &json!({"nodes": 3}), "urn:x:"),
            Class::NotAllowed
        );
        assert_eq!(classify(None, &ep(&["Note"]), "urn:x:"), Class::NotAllowed);
    }
}
