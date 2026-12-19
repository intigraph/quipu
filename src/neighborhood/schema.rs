//! Resolve the owner-authorized request inside the planner's pinned read.
use super::{Request, Result, Store, invalid};
use crate::owl::schema_closure::{Closure, Direction::*, Rules, State::*, Version, expand};
use std::collections::BTreeSet;

impl Request {
    pub(super) fn versions(&self, store: &Store) -> Result<Vec<Version>> {
        let rows = match &self.valid_at {
            Some(at) => store.list_ontologies_as_of(&crate::store::AsOf {
                tx: None,
                valid_at: Some(at.clone()),
            })?,
            None => store.list_ontologies()?,
        };
        // The owner-only route grants registry access. Narrow it to the exact
        // requested names before parsing, including when all rules are off.
        let mut missing: BTreeSet<_> = self.ontology.names.iter().collect();
        let mut versions = Vec::new();
        for (name, turtle, loaded_at) in rows {
            if !self.ontology.names.contains(&name) {
                continue;
            }
            if !missing.remove(&name) {
                return Err(invalid("ambiguous ontology version"));
            }
            crate::time::check_request_deadline()?;
            versions.push(
                Version::parse(name, &turtle, loaded_at)
                    .map_err(|_| invalid("invalid ontology Turtle"))?,
            );
        }
        if !missing.is_empty() {
            return Err(invalid("ontology version unavailable"));
        }
        Ok(versions)
    }

    pub(super) fn expand<'a>(&'a self, versions: &'a [Version]) -> Result<Closure<'a>> {
        let vocab = &self.ontology;
        let walk = &self.neighborhood;
        let directions = match walk.direction.as_str() {
            "in" => &[In][..],
            "out" => &[Out][..],
            "both" => &[In, Out][..],
            _ => return Err(invalid("invalid direction")),
        };
        let classes = vocab.types.iter().map(|iri| Class(iri));
        let predicates = walk
            .via
            .iter()
            .flat_map(|iri| directions.iter().map(move |&dir| Predicate(iri, dir)));
        let assertions: Vec<_> = versions.iter().flat_map(Version::assertions).collect();
        crate::time::check_request_deadline()?;
        expand(
            classes.chain(predicates),
            &assertions,
            Rules {
                subclasses: vocab.include_subclasses,
                subproperties: vocab.include_subproperties,
                inverses: vocab.include_inverse_properties,
            },
        )
        .map_err(|_| invalid("schema state limit exceeded"))
    }
}
