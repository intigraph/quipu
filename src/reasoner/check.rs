//! Which rules of a document the evaluator can run, and why not the others.
//!
//! [`parse_rules`](super::parse_rules) stops at the first bad rule. A server
//! must do better in both directions: refuse a bad rule BEFORE it is stored,
//! naming every fault, and keep the good rules running beside a bad one that
//! was stored before this check existed.

use std::collections::BTreeSet;

use super::ast::{BodyAtom, Rule, Term};
use super::parse::{ParsedRule, RuleSet, parse_each_rule};
use super::stratify::stratify;
use super::{ReasonerError, Result};
use crate::store::Store;

/// A rule the evaluator will not run.
#[derive(Debug)]
pub struct Rejected {
    /// The rule's id, or its subject IRI when it has none.
    pub id: String,
    /// Why.
    pub error: ReasonerError,
}

/// The fault, always naming the rule.
impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.error {
            // The one error about several rules, so it names none of them.
            error @ ReasonerError::UnstratifiableCycle { .. } => {
                write!(f, "rule {:?}: {error}", self.id)
            }
            error => error.fmt(f),
        }
    }
}

impl Rejected {
    /// The form the REST responses use.
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({"rule": self.id, "error": self.to_string()})
    }
}

/// A rules document, split into what runs and what does not.
#[derive(Debug)]
pub struct Checked {
    /// The rules that run, together stratifiable.
    pub ruleset: RuleSet,
    /// The rules that do not, by id.
    pub rejected: Vec<Rejected>,
}

/// Split the rules of a Turtle document into usable and rejected ones.
///
/// Prefixes resolve as in [`parse_rules`](super::parse_rules). A rule that
/// negates what a rejected rule should have derived is rejected with it: over
/// an incomplete predicate it would derive too much.
///
/// # Errors
///
/// Only when the document itself is not Turtle.
pub fn check_rules(turtle: &str, fallback_prefix: Option<&str>) -> Result<Checked> {
    let (default_prefix, parsed) = parse_each_rule(turtle, fallback_prefix)?;
    let mut ruleset = RuleSet::empty(default_prefix);
    let mut rejected = Vec::new();
    // Predicates some rejected rule should have contributed to.
    let mut incomplete = BTreeSet::new();
    for ParsedRule { id, head, rule } in parsed {
        match rule.and_then(|rule| check_shape(&rule).map(|()| rule)) {
            Ok(rule) => ruleset.rules.push(rule),
            Err(error) => {
                incomplete.extend(head);
                rejected.push(Rejected { id, error });
            }
        }
    }
    loop {
        while let Some((idx, predicate)) = reads_incomplete(&ruleset, &mut incomplete) {
            let rule = ruleset.rules.remove(idx);
            incomplete.insert(rule.head.predicate);
            rejected.push(Rejected {
                error: ReasonerError::Unsupported {
                    id: rule.id.clone(),
                    feature: format!("negation of <{predicate}>, which a rejected rule derives"),
                },
                id: rule.id,
            });
        }
        let Err(ReasonerError::UnstratifiableCycle { predicates }) = stratify(&ruleset) else {
            break;
        };
        let in_cycle = |rule: &Rule| {
            predicates.contains(&rule.head.predicate)
                && rule
                    .body
                    .iter()
                    .any(|b| predicates.contains(&b.atom().predicate))
        };
        let (cyclic, rest) = std::mem::take(&mut ruleset.rules)
            .into_iter()
            .partition::<Vec<_>, _>(in_cycle);
        ruleset.rules = rest;
        for rule in cyclic {
            incomplete.insert(rule.head.predicate);
            rejected.push(Rejected {
                id: rule.id,
                error: ReasonerError::UnstratifiableCycle {
                    predicates: predicates.clone(),
                },
            });
        }
    }
    rejected.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(Checked { ruleset, rejected })
}

/// The first rule negating an incomplete predicate, after spreading
/// incompleteness through the positive bodies.
fn reads_incomplete(
    ruleset: &RuleSet,
    incomplete: &mut BTreeSet<String>,
) -> Option<(usize, String)> {
    if incomplete.is_empty() {
        return None;
    }
    loop {
        let before = incomplete.len();
        for rule in &ruleset.rules {
            if rule
                .positive_body_predicates()
                .iter()
                .any(|p| incomplete.contains(*p))
            {
                incomplete.insert(rule.head.predicate.clone());
            }
        }
        if incomplete.len() == before {
            break;
        }
    }
    ruleset.rules.iter().enumerate().find_map(|(idx, rule)| {
        rule.negated_body_predicates()
            .into_iter()
            .find(|p| incomplete.contains(*p))
            .map(|p| (idx, p.to_owned()))
    })
}

/// Is this a rule shape the evaluator supports? Facts do not matter here: a
/// constant the store has never seen is not a fault of the rule.
///
/// # Errors
///
/// [`ReasonerError::Unsupported`], naming the rule and the fault.
pub fn check_shape(rule: &Rule) -> Result<()> {
    let unsupported = |feature: &str| {
        Err(ReasonerError::Unsupported {
            id: rule.id.clone(),
            feature: feature.to_owned(),
        })
    };
    let literal = |term: &Term| matches!(term, Term::Str(_));
    if rule.head.args.len() != 2 {
        return unsupported("non-binary head atom");
    }
    if rule.body.iter().any(|b| b.atom().args.len() != 2) {
        return unsupported("non-binary body atom");
    }
    if !rule.body.iter().any(BodyAtom::is_positive) {
        return unsupported("body needs at least one positive atom");
    }
    if rule.body.iter().any(|b| b.atom().args.iter().any(literal)) {
        return unsupported("string constant in body atom");
    }
    if rule.head.args.iter().any(literal) {
        return unsupported("string constant in head atom");
    }
    let bound = rule.body_vars();
    if rule
        .body
        .iter()
        .filter(|b| !b.is_positive())
        .any(|b| b.atom().vars().any(|v| !bound.contains(&v)))
    {
        return unsupported("unsafe negation: variable not bound by a positive atom");
    }
    if rule.head.vars().any(|v| !bound.contains(&v)) {
        return unsupported("head variable not bound by a positive body atom");
    }
    Ok(())
}

impl Store {
    /// The rules in the stored shape sets, checked.
    ///
    /// # Errors
    ///
    /// When the shapes table cannot be read or its sets do not join into one
    /// Turtle document.
    pub fn stored_rules(&self) -> Result<Checked> {
        let turtle = self.get_combined_shapes()?.unwrap_or_default();
        check_rules(&turtle, Some(self.base_ns()))
    }

    /// Intern the constants of the rules' heads. A derivation can only be
    /// written about known terms, and a rule may well be the first to name the
    /// class or status it assigns.
    ///
    /// # Errors
    ///
    /// When the store cannot be written.
    pub fn intern_rule_heads(&self, ruleset: &RuleSet) -> crate::Result<()> {
        for rule in &ruleset.rules {
            for term in &rule.head.args {
                if let Term::Iri(iri) = term {
                    self.intern(iri)?;
                }
            }
        }
        Ok(())
    }

    /// Refuse a shape set whose rules would not run, before it is stored.
    ///
    /// The set is judged as it would stand: beside the other stored sets and
    /// in place of its own previous version. A rule that was already unusable
    /// in another set does not block it; one that this set breaks does.
    ///
    /// # Errors
    ///
    /// [`crate::Error::InvalidValue`] naming every rule at fault.
    pub(crate) fn refuse_unusable_rules(&self, name: &str, turtle: &str) -> crate::Result<()> {
        let prefix = Some(self.base_ns());
        let invalid = |e: ReasonerError| crate::Error::InvalidValue(e.to_string());
        let (_, own) = parse_each_rule(turtle, prefix).map_err(invalid)?;
        // The other sets, and where this one sorts among them.
        let mut sets = self.list_shapes()?;
        sets.retain(|(stored, ..)| stored != name);
        let join = |sets: &[(String, String, String)]| {
            Self::combine_shapes(sets).map(Option::unwrap_or_default)
        };
        let before = check_rules(&join(&sets)?, prefix);
        let at = sets.partition_point(|(stored, ..)| stored.as_str() < name);
        sets.insert(at, (name.to_owned(), turtle.to_owned(), String::new()));
        let (before, after) = match before {
            Ok(before) => (before.rejected, check_rules(&join(&sets)?, prefix)),
            // The stored sets do not join into one document, so judge this one
            // alone rather than blame it for them.
            Err(_) => (Vec::new(), check_rules(turtle, prefix)),
        };
        let faults: Vec<String> = after
            .map_err(invalid)?
            .rejected
            .iter()
            .filter(|bad| {
                own.iter().any(|rule| rule.id == bad.id)
                    || before.iter().all(|known| known.id != bad.id)
            })
            .map(ToString::to_string)
            .collect();
        if faults.is_empty() {
            return Ok(());
        }
        Err(crate::Error::InvalidValue(format!(
            "shape set {name:?} was not stored: {}",
            faults.join("; ")
        )))
    }
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
