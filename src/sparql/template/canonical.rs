//! A parsed query in the form in which two of them can be compared, with the
//! values of its params put in as data.
//!
//! The walk reaches every place of a [`Query`] that can hold a part of a value:
//! IRIs, literals, names, counts and separators. Everything else is structure
//! and stays as it is. A node that this build does not know is never equal.
use std::collections::{BTreeMap, HashMap};

use oxrdf::vocab::xsd;
use oxrdf::{BlankNode, Literal, NamedNode, Variable};
use spargebra::Query;
use spargebra::algebra::{
    AggregateExpression, AggregateFunction, Expression, Function, GraphPattern, OrderExpression,
    PropertyPathExpression, QueryDataset,
};
use spargebra::term::{GroundTerm, NamedNodePattern, TermPattern, TriplePattern};

/// The marker that stands for a param in a parsed query, and the value to put
/// in its place.
pub(super) type Values = BTreeMap<String, String>;

/// `query` with every marker replaced by its value, and with what the parser
/// writes differently for the same query made equal:
///
/// - It names blank nodes, aggregates and unnamed `GROUP BY` terms at random.
///   They are numbered in the order of their first use. No marker is looked for
///   in such a name: its digits can look like one. `marked` is the text with the
///   markers, and a name that the author wrote stands in it.
/// - It sorts the columns of `DESCRIBE *` by name, also random ones. Their order
///   has no meaning there, so they take the order of the query inside.
/// - It keeps one of two equal aggregates, and two can become equal through
///   their values.
/// - It reads `-5` in an expression as minus applied to `5`, but the value is
///   one number.
/// - It resolves `.` and `..` in an IRI and writes a language tag in lower case.
///
/// `None`: a value does not fit its place, or the query holds a node that this
/// build does not know.
pub(super) fn canonical(mut query: Query, values: &Values, marked: &str) -> Option<Query> {
    super::columns::order_described(&mut query);
    let mut walk = Walk {
        values,
        marked,
        resolve: Box::new(|iri| NamedNode::new(iri).ok()),
        variables: HashMap::new(),
        named: 0,
        blanks: HashMap::new(),
        fits: true,
    };
    walk.query(&mut query);
    walk.fits.then_some(query)
}

type Resolve = Box<dyn Fn(&str) -> Option<NamedNode>>;

struct Walk<'a> {
    values: &'a Values,
    marked: &'a str,
    /// What the parser makes of the text between `<` and `>`.
    resolve: Resolve,
    /// The number given to each random name.
    variables: HashMap<Variable, Variable>,
    named: usize,
    blanks: HashMap<BlankNode, BlankNode>,
    fits: bool,
}

/// `text` with its markers replaced, in one pass: a value is never searched for
/// markers. `None` if it holds none.
pub(super) fn filled(values: &Values, text: &str) -> Option<String> {
    if values.is_empty() {
        return None;
    }
    let mut out = String::new();
    let (mut at, mut copied) = (0, 0);
    while let Some(next) = text[at..].find(super::intended::MARKER_STARTS) {
        at += next;
        let marker = super::intended::MARKER_LENGTHS.iter().find_map(|len| {
            let (marker, value) = values.get_key_value(text.get(at..at + len)?)?;
            Some((marker.len(), value))
        });
        if let Some((len, value)) = marker {
            out.push_str(&text[copied..at]);
            out.push_str(value);
            at += len;
            copied = at;
        } else {
            at += 1;
        }
    }
    (copied > 0).then(|| out + &text[copied..])
}

impl Walk<'_> {
    fn filled(&self, text: &str) -> Option<String> {
        filled(self.values, text)
    }

    /// [`Self::filled`] for the name of a variable or a blank node, which the
    /// parser may have made up.
    fn filled_name(&self, name: &str) -> Option<String> {
        let filled = self.filled(name)?;
        let written = !is_random(name) || self.marked.contains(name);
        written.then_some(filled)
    }

    fn fits<T>(&mut self, value: Option<T>) -> Option<T> {
        self.fits &= value.is_some();
        value
    }

    fn query(&mut self, query: &mut Query) {
        let (Query::Select { base_iri, .. }
        | Query::Construct { base_iri, .. }
        | Query::Describe { base_iri, .. }
        | Query::Ask { base_iri, .. }) = query;
        if let Some(base) = base_iri {
            if let Some(filled) = self.filled(base.as_str())
                && let Some(filled) = self.fits(base.resolve(&filled).ok())
            {
                *base = filled;
            }
            let base = base.clone();
            self.resolve = Box::new(move |iri| base.resolve(iri).ok().map(NamedNode::from));
        }
        if let Query::Construct { template, .. } = query {
            template.iter_mut().for_each(|t| self.triple(t));
        }
        let (Query::Select {
            dataset, pattern, ..
        }
        | Query::Construct {
            dataset, pattern, ..
        }
        | Query::Describe {
            dataset, pattern, ..
        }
        | Query::Ask {
            dataset, pattern, ..
        }) = query;
        if let Some(QueryDataset { default, named }) = dataset {
            default.iter_mut().for_each(|iri| self.iri(iri));
            named.iter_mut().flatten().for_each(|iri| self.iri(iri));
        }
        self.pattern(pattern);
    }

    fn pattern(&mut self, pattern: &mut GraphPattern) {
        match pattern {
            GraphPattern::Bgp { patterns } => patterns.iter_mut().for_each(|t| self.triple(t)),
            GraphPattern::Path {
                subject,
                path,
                object,
            } => {
                self.term(subject);
                self.path(path);
                self.term(object);
            }
            GraphPattern::Join { left, right }
            | GraphPattern::Union { left, right }
            | GraphPattern::Minus { left, right } => {
                self.pattern(left);
                self.pattern(right);
            }
            #[cfg(feature = "shacl")]
            GraphPattern::Lateral { left, right } => {
                self.pattern(left);
                self.pattern(right);
            }
            GraphPattern::LeftJoin {
                left,
                right,
                expression,
            } => {
                self.pattern(left);
                self.pattern(right);
                expression.iter_mut().for_each(|e| self.expression(e));
            }
            GraphPattern::Filter { expr, inner } => {
                self.pattern(inner);
                self.expression(expr);
            }
            GraphPattern::Graph { name, inner } | GraphPattern::Service { name, inner, .. } => {
                self.name(name);
                self.pattern(inner);
            }
            GraphPattern::Extend {
                inner,
                variable,
                expression,
            } => {
                self.pattern(inner);
                self.variable(variable);
                self.expression(expression);
            }
            GraphPattern::Values {
                variables,
                bindings,
            } => {
                variables.iter_mut().for_each(|v| self.variable(v));
                let terms = bindings.iter_mut().flatten().flatten();
                terms.for_each(|term| self.ground(term));
            }
            GraphPattern::OrderBy { inner, expression } => {
                self.pattern(inner);
                for OrderExpression::Asc(e) | OrderExpression::Desc(e) in expression {
                    self.expression(e);
                }
            }
            GraphPattern::Project { inner, variables } => {
                self.pattern(inner);
                variables.iter_mut().for_each(|v| self.variable(v));
            }
            GraphPattern::Distinct { inner } | GraphPattern::Reduced { inner } => {
                self.pattern(inner);
            }
            GraphPattern::Slice {
                inner,
                start,
                length,
            } => {
                self.pattern(inner);
                self.count(start);
                length.iter_mut().for_each(|n| self.count(n));
            }
            GraphPattern::Group {
                inner,
                variables,
                aggregates,
            } => {
                self.pattern(inner);
                variables.iter_mut().for_each(|v| self.variable(v));
                self.aggregates(aggregates);
            }
            #[allow(unreachable_patterns)]
            _ => self.fits = false,
        }
    }

    /// Keep the first of equal aggregates, as the parser does, and let the names
    /// of the others stand for it.
    fn aggregates(&mut self, aggregates: &mut Vec<(Variable, AggregateExpression)>) {
        let mut kept: Vec<(Variable, AggregateExpression)> = Vec::new();
        for (mut variable, mut aggregate) in aggregates.drain(..) {
            if let AggregateExpression::FunctionCall { name, expr, .. } = &mut aggregate {
                self.expression(expr);
                match name {
                    AggregateFunction::GroupConcat {
                        separator: Some(separator),
                    } => {
                        if let Some(filled) = self.filled(separator) {
                            *separator = filled;
                        }
                    }
                    AggregateFunction::Custom(name) => self.iri(name),
                    _ => {}
                }
            }
            if let Some((first, _)) = kept.iter().find(|(_, other)| *other == aggregate) {
                self.variables.insert(variable, first.clone());
            } else {
                self.variable(&mut variable);
                kept.push((variable, aggregate));
            }
        }
        *aggregates = kept;
    }

    fn expression(&mut self, expression: &mut Expression) {
        match expression {
            Expression::NamedNode(iri) => self.iri(iri),
            Expression::Literal(literal) => self.literal(literal),
            Expression::Variable(variable) | Expression::Bound(variable) => self.variable(variable),
            Expression::Or(a, b)
            | Expression::And(a, b)
            | Expression::Equal(a, b)
            | Expression::SameTerm(a, b)
            | Expression::Greater(a, b)
            | Expression::GreaterOrEqual(a, b)
            | Expression::Less(a, b)
            | Expression::LessOrEqual(a, b)
            | Expression::Add(a, b)
            | Expression::Subtract(a, b)
            | Expression::Multiply(a, b)
            | Expression::Divide(a, b) => {
                self.expression(a);
                self.expression(b);
            }
            Expression::In(a, list) => {
                self.expression(a);
                list.iter_mut().for_each(|e| self.expression(e));
            }
            Expression::UnaryPlus(a) | Expression::Not(a) => self.expression(a),
            Expression::UnaryMinus(a) => {
                self.expression(a);
                if let Expression::Literal(number) = &**a
                    && let Some(negative) = negative(number)
                {
                    *expression = Expression::Literal(negative);
                }
            }
            Expression::Exists(pattern) => self.pattern(pattern),
            Expression::If(a, b, c) => {
                self.expression(a);
                self.expression(b);
                self.expression(c);
            }
            Expression::Coalesce(list) => list.iter_mut().for_each(|e| self.expression(e)),
            Expression::FunctionCall(function, list) => {
                if let Function::Custom(name) = function {
                    self.iri(name);
                }
                list.iter_mut().for_each(|e| self.expression(e));
            }
        }
    }

    fn path(&mut self, path: &mut PropertyPathExpression) {
        match path {
            PropertyPathExpression::NamedNode(iri) => self.iri(iri),
            PropertyPathExpression::Reverse(a)
            | PropertyPathExpression::ZeroOrMore(a)
            | PropertyPathExpression::OneOrMore(a)
            | PropertyPathExpression::ZeroOrOne(a) => self.path(a),
            PropertyPathExpression::Sequence(a, b) | PropertyPathExpression::Alternative(a, b) => {
                self.path(a);
                self.path(b);
            }
            PropertyPathExpression::NegatedPropertySet(iris) => {
                iris.iter_mut().for_each(|iri| self.iri(iri));
            }
        }
    }

    fn triple(&mut self, triple: &mut TriplePattern) {
        self.term(&mut triple.subject);
        self.name(&mut triple.predicate);
        self.term(&mut triple.object);
    }

    fn term(&mut self, term: &mut TermPattern) {
        match term {
            TermPattern::NamedNode(iri) => self.iri(iri),
            TermPattern::BlankNode(blank) => self.blank(blank),
            TermPattern::Literal(literal) => self.literal(literal),
            TermPattern::Variable(variable) => self.variable(variable),
            #[cfg(feature = "shacl")]
            TermPattern::Triple(triple) => self.triple(triple),
            #[allow(unreachable_patterns)]
            _ => self.fits = false,
        }
    }

    fn ground(&mut self, term: &mut GroundTerm) {
        match term {
            GroundTerm::NamedNode(iri) => self.iri(iri),
            GroundTerm::Literal(literal) => self.literal(literal),
            #[cfg(feature = "shacl")]
            GroundTerm::Triple(triple) => {
                self.iri(&mut triple.subject);
                self.iri(&mut triple.predicate);
                self.ground(&mut triple.object);
            }
            #[allow(unreachable_patterns)]
            _ => self.fits = false,
        }
    }

    fn name(&mut self, name: &mut NamedNodePattern) {
        match name {
            NamedNodePattern::NamedNode(iri) => self.iri(iri),
            NamedNodePattern::Variable(variable) => self.variable(variable),
        }
    }

    fn iri(&mut self, iri: &mut NamedNode) {
        if let Some(filled) = self.filled(iri.as_str())
            && let Some(filled) = self.fits((self.resolve)(&filled))
        {
            *iri = filled;
        }
    }

    fn literal(&mut self, literal: &mut Literal) {
        let value = self.filled(literal.value());
        let language = literal.language().and_then(|tag| self.filled(tag));
        let mut datatype = literal.datatype().into_owned();
        self.iri(&mut datatype);
        if value.is_none() && language.is_none() && datatype == literal.datatype() {
            return;
        }
        let value = value.unwrap_or_else(|| literal.value().to_string());
        let Some(tag) = literal.language() else {
            *literal = Literal::new_typed_literal(value, datatype);
            return;
        };
        let tag = language.map_or_else(|| tag.to_string(), |tag| tag.to_ascii_lowercase());
        #[cfg(feature = "shacl")]
        if let Some(direction) = literal.direction() {
            *literal =
                Literal::new_directional_language_tagged_literal_unchecked(value, tag, direction);
            return;
        }
        *literal = Literal::new_language_tagged_literal_unchecked(value, tag);
    }

    fn count(&mut self, count: &mut usize) {
        if let Some(filled) = self.filled(&count.to_string())
            && let Some(filled) = self.fits(filled.parse().ok())
        {
            *count = filled;
        }
    }

    fn variable(&mut self, variable: &mut Variable) {
        if let Some(filled) = self.filled_name(variable.as_str()) {
            *variable = Variable::new_unchecked(filled);
        }
        if !is_random(variable.as_str()) {
            return;
        }
        if let Some(known) = self.variables.get(variable) {
            *variable = known.clone();
            return;
        }
        // No query text can name a variable like this.
        let number = Variable::new_unchecked(format!("#{}", self.named));
        self.named += 1;
        let random = std::mem::replace(variable, number.clone());
        self.variables.insert(random, number);
    }

    fn blank(&mut self, blank: &mut BlankNode) {
        if let Some(filled) = self.filled_name(blank.as_str()) {
            *blank = BlankNode::new_unchecked(filled);
        }
        let next = self.blanks.len();
        *blank = self
            .blanks
            .entry(blank.clone())
            .or_insert_with(|| BlankNode::new_unchecked(format!("b{next}")))
            .clone();
    }
}

/// Whether the parser may have made up `name`: a random `u128` in lower-case
/// hex. One in 2^64 is shorter than this. A written name of that form is
/// numbered too, and stays the same name wherever it is used.
fn is_random(name: &str) -> bool {
    (16..=32).contains(&name.len()) && name.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// The number literal for minus applied to an unsigned one.
fn negative(number: &Literal) -> Option<Literal> {
    let datatype = number.datatype();
    let numeric = [xsd::INTEGER, xsd::DECIMAL, xsd::DOUBLE].contains(&datatype);
    let unsigned = number
        .value()
        .starts_with(|c: char| c == '.' || c.is_ascii_digit());
    (numeric && unsigned)
        .then(|| Literal::new_typed_literal(format!("-{}", number.value()), datatype.into_owned()))
}
