//! The check at every ask that a param's value is still only a value in the
//! query that runs.
//!
//! # How
//!
//! - **Meant.** The template is filled with harmless markers and parsed. Then
//!   the real values are put into the PARSED query, as data. No text of theirs
//!   passes a parser, so this is what the question means.
//! - **Run.** The template is filled with the real values and parsed by
//!   [`parse_query`], the same function that every evaluator calls on the text.
//!
//! Only if both are the same query does the text run. Otherwise, or if one of
//! them cannot be made, the ask is refused. So no step that reads the text has
//! to be understood or predicted here: whatever it does to the values, its
//! result is compared.
//!
//! The rules of [`super::string_faults`] and the other checks at load only tell
//! an author early that a template would be refused for some values.
//!
//! # Why the parsed query of the first step is not run instead
//!
//! It looks simpler, but everything behind an ask takes a text: evaluation,
//! planning for graphs in other files, the substring index, usage records and
//! the `sparql` field of the answer. Each parses it again. A second way in for
//! parsed queries would either change all of them or turn the parsed query into
//! text, which is again a step that writes values as syntax. And nobody would
//! see that the shown text and the query that ran are different.
use std::collections::BTreeMap;

use spargebra::Query;
use spargebra::algebra::QueryDataset;

use super::canonical::{Values, canonical};
use super::columns::sort_stars;
use crate::error::{Error, Result};
use crate::sparql_structure::{on_deep_stack, parse_query};

/// The value of one param of an ask.
#[derive(Debug)]
pub(crate) struct Value {
    /// As it is written into the query text.
    pub(crate) rendered: String,
    /// What the query has to see.
    pub(crate) data: String,
    pub(crate) kind: crate::mcp::named_query::ParamKind,
}

/// A query text that is checked to be what the question means.
pub(crate) struct Bound {
    pub(crate) text: String,
    pub(crate) intended: Intended,
}

/// What a question means for the values of one ask.
pub(crate) struct Intended {
    question: String,
    /// The template filled with markers.
    marked: String,
    values: Values,
}

const DIFFERS: &str = "a parameter value would change the query itself, not only a value in it. \
                       Nothing was run. Write the template so that each parameter stands alone \
                       inside one string or <...>, or send another value";
const TEMPLATE: &str = "its template does not parse with ordinary parameter values, so it cannot \
                        be checked that a value stays a value. Nothing was run. Correct the \
                        template and load it again";
const VALUES: &str = "with these parameter values it is not a valid SPARQL query. Nothing was run. \
                      Check that each value fits the place where the template uses it: LIMIT and \
                      OFFSET take no negative number, and <...> takes only a valid IRI";

/// Fill `template` and check the result. The ONLY way from a stored or a
/// built-in question to a text that runs.
pub(crate) fn bind(
    question: &str,
    template: &str,
    values: &BTreeMap<&str, Value>,
) -> Result<Bound> {
    let rendered = values.iter().map(|(n, v)| (*n, v.rendered.clone()));
    let text = super::fill(template, &rendered.collect());
    let intended = Intended::of(question, template, values)?;
    intended.check(&text)?;
    Ok(Bound { text, intended })
}

impl Intended {
    fn of(question: &str, template: &str, values: &BTreeMap<&str, Value>) -> Result<Self> {
        use crate::mcp::named_query::ParamKind;
        let mut markers = BTreeMap::new();
        let mut data = Values::new();
        let mut next = 0;
        for (name, value) in values {
            let marker = loop {
                let marker = marker(matches!(value.kind, ParamKind::Int), next);
                next += 1;
                let Some(marker) = marker else {
                    return Err(refused(question, "it has too many parameters"));
                };
                if !template.contains(&marker) {
                    break marker;
                }
            };
            // Absolute, as a whole IRI must be.
            let marker = match value.kind {
                ParamKind::Iri => format!("urn:{marker}"),
                _ => marker,
            };
            data.insert(marker.clone(), value.data.clone());
            markers.insert(*name, marker);
        }
        Ok(Self {
            question: question.to_string(),
            marked: super::fill(template, &markers),
            values: data,
        })
    }

    /// Refuse `text` unless it is the query that is meant.
    fn check(&self, text: &str) -> Result<()> {
        if self.values.is_empty() {
            return Ok(()); // The fixed text of the template and nothing else.
        }
        on_deep_stack(|| self.compare(self.meant(&self.marked)?, text))?
    }

    /// [`Self::check`] for a text made from the parsed query, after its dataset
    /// was replaced by `dataset`. The marked query goes the same way.
    pub(crate) fn check_rewritten(&self, text: &str, dataset: Option<&QueryDataset>) -> Result<()> {
        if self.values.is_empty() {
            return Ok(());
        }
        on_deep_stack(|| {
            let mut marked = self.meant(&self.marked)?;
            *dataset_mut(&mut marked) = dataset.cloned();
            self.compare(self.meant(&marked.to_string())?, text)
        })?
    }

    /// The query of a text with markers, its columns in the order of the values.
    fn meant(&self, marked: &str) -> Result<Query> {
        let mut meant = self.parse(marked, TEMPLATE)?;
        let parse = |text: &str| self.parse(text, TEMPLATE).ok();
        sort_stars(&mut meant, marked, &self.values, parse);
        Ok(meant)
    }

    fn compare(&self, meant: Query, text: &str) -> Result<()> {
        let run = self.parse(text, VALUES)?;
        // `None` is a query that cannot be compared: never equal, not even to
        // another one.
        let same = canonical(meant, &self.values, &self.marked)
            .zip(canonical(run, &Values::new(), ""))
            .is_some_and(|(meant, run)| meant == run);
        same.then_some(())
            .ok_or_else(|| refused(&self.question, DIFFERS))
    }

    /// The parser's own message could quote a value, so it is not passed on.
    fn parse(&self, text: &str, or: &str) -> Result<Query> {
        parse_query(crate::sparql::sparql_parser(), text)
            .map_err(|limit| refused(&self.question, &limit.to_string()))?
            .map_err(|_| refused(&self.question, or))
    }
}

fn refused(question: &str, why: &str) -> Error {
    Error::InvalidValue(format!("named query '{question}' is refused: {why}."))
}

/// The dataset clause of a query of any form.
pub(crate) fn dataset_mut(query: &mut Query) -> &mut Option<QueryDataset> {
    let (Query::Select { dataset, .. }
    | Query::Construct { dataset, .. }
    | Query::Describe { dataset, .. }
    | Query::Ask { dataset, .. }) = query;
    dataset
}

/// The lengths and the first characters of the markers of an `iri`, a `text`
/// and an `int`.
pub(super) const MARKER_LENGTHS: [usize; 3] = [12, 8, 5];
pub(super) const MARKER_STARTS: [char; 3] = ['u', 'q', '7'];

/// The `n`th marker: a number, or letters that are legal in a string, an IRI, a
/// name and a language tag.
///
/// Each has its first character only at the start. So a marker never begins
/// inside another one, and none is found across the border between a marker and
/// the text beside it. A value may well hold a marker: values are not searched.
fn marker(number: bool, mut n: usize) -> Option<String> {
    let (first, others, len): (_, &[u8], _) = if number {
        ('7', b"012345689", 4)
    } else {
        ('q', b"xzjvkwabcdefghilmnoprstuy", 7)
    };
    let mut marker = String::from(first);
    for _ in 0..len {
        marker.push(others[n % others.len()].into());
        n /= others.len();
    }
    (n == 0).then_some(marker)
}
