//! Stored named-query registry (quipu #79).
//!
//! Design: `docs/design/knowledge-packs.md` §2. The compiled-in catalog
//! (`src/mcp/named_query.rs`) is a flat global array with no scoping field, so
//! a consumer cannot ship competency questions with its domain. This is the
//! storable half: same `NamedQuery` / `ParamSpec` shape, owned rather than
//! `&'static`, versioned in #71's close-don't-overwrite style.
//!
//! ## Validation happens at LOAD, not at call
//!
//! A stored query is a definition someone else will invoke, possibly much
//! later, possibly without reading it. Every way it can be malformed is
//! therefore rejected when it is written, while the author is present to fix
//! it:
//!
//! - the template must PARSE, with placeholders substituted;
//! - every `{placeholder}` must have a spec;
//! - a `text` param must stand inside a string, and an `iri` param inside
//!   `<…>` or a double-quoted string, the only places that hold every value of
//!   the kind;
//! - a string that holds a param must not touch another string, a long one must
//!   hold no bare quote of its own kind, and three quotes must open a long one;
//! - an optional param must have a default.
//!
//! That last one closes a latent hole the compiled-in catalog still has: an
//! optional param with no default is simply `continue`d in `render`, leaving
//! `{param}` **verbatim in the SPARQL**. Compiled-in entries are reviewed, so
//! it has never bitten; a stored entry is not, so it is refused here.
//!
//! The rules for strings and places are early messages to the author. That a
//! value stays a value is checked at every ask, by `sparql::template::bind`.

use rusqlite::OptionalExtension;
use rusqlite::params;

use crate::error::{Error, Result};
use crate::sparql::template;

use super::Store;

/// A stored parameter spec — the owned twin of `mcp::named_query::ParamSpec`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredParam {
    /// Placeholder name; appears in the template as `{name}`.
    pub name: String,
    /// `iri` | `text` | `int`.
    pub kind: String,
    /// Whether the caller must supply it.
    pub required: bool,
    /// Value used when an optional param is omitted.
    pub default: Option<String>,
    /// Human-readable description for the self-describing catalog.
    pub description: String,
}

/// A stored named query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredQuery {
    /// Stable identifier the caller passes as `name`.
    pub name: String,
    /// What the query answers.
    pub description: String,
    /// SPARQL template with `{param}` placeholders.
    pub template: String,
    /// Dataset scope (#69). `None` = global.
    pub dataset: Option<String>,
    /// Parameter specs, in display order.
    pub params: Vec<StoredParam>,
}

/// A stand-in value used only to make the template parseable during validation.
///
/// **Must mirror `ParamKind::render` exactly.** That renderer emits BARE
/// values — the *template* supplies the `<>` around an IRI and the `'…'` around
/// text (`<{entity}>`, `'{needle}'`). A probe that wrapped them would validate
/// `<<urn:probe>>`, i.e. a string production can never generate: the check
/// would reject good templates and, worse, could accept bad ones for the same
/// reason. Any change to `ParamKind::render` needs a matching change here.
fn probe_value(kind: &str) -> &'static str {
    match kind {
        "iri" => "urn:probe",
        "int" => "1",
        _ => "probe",
    }
}

/// A rendered value of `kind` that parses only where NO value of the kind can
/// leave the place its placeholder stands in. It must be one that
/// `ParamKind::render` can produce.
///
/// - `iri`: `~` is legal in an IRI, a string and a comment and starts no SPARQL
///   token, so the first one refuses every other place. `'''` ends both
///   single-quoted forms, and the second `~` then refuses what follows. A
///   double quote cannot occur in an IRI value.
/// - `text`: an escaped quote is legal in a string and a comment only.
/// - `int`: none. A parsed `i64` is digits and at most one minus, which cannot
///   end a string, an IRI or a comment.
fn awkward_value(kind: &str) -> Option<&'static str> {
    match kind {
        "iri" => Some("urn:~'''~"),
        "text" => Some("\\\""),
        _ => None,
    }
}

impl StoredQuery {
    /// Reject every way this definition could be malformed (see module docs).
    ///
    /// # Errors
    /// Unknown kind, duplicate param, `{placeholder}` with no spec, spec with
    /// no placeholder, optional param with no default, a template that does not
    /// parse once substituted, or a param that stands where one of its values
    /// could become query syntax.
    pub fn validate(&self) -> Result<()> {
        self.check_definition()?;
        self.check_param_places()
    }

    /// Every check but the places of the params. A definition stored before
    /// that check existed must still leave the store in a pack or a share, so
    /// EXPORT stops here; whatever takes a definition in calls [`validate`].
    ///
    /// [`validate`]: Self::validate
    pub(crate) fn check_definition(&self) -> Result<()> {
        let mut seen: Vec<&str> = Vec::new();
        for p in &self.params {
            if !matches!(p.kind.as_str(), "iri" | "text" | "int") {
                return Err(Error::InvalidValue(format!(
                    "query '{}': param '{}' has kind '{}'; expected iri|text|int",
                    self.name, p.name, p.kind
                )));
            }
            if seen.contains(&p.name.as_str()) {
                return Err(Error::InvalidValue(format!(
                    "query '{}': param '{}' is declared twice",
                    self.name, p.name
                )));
            }
            seen.push(&p.name);
            // The latent hole, closed for stored entries: `render` skips an
            // omitted optional with no default, leaving `{param}` verbatim in
            // the SPARQL that then goes to the parser.
            if !p.required && p.default.is_none() {
                return Err(Error::InvalidValue(format!(
                    "query '{}': param '{}' is optional but has no default. An \
                     omitted optional with no default leaves '{{{}}}' verbatim in \
                     the rendered SPARQL — make it required, or give it a default.",
                    self.name, p.name, p.name
                )));
            }
        }

        let found = template::placeholders(&self.template);
        for (_, ph) in &found {
            if !self.params.iter().any(|p| p.name == *ph) {
                return Err(Error::InvalidValue(format!(
                    "query '{}': template references '{{{ph}}}' but no param spec \
                     declares it",
                    self.name
                )));
            }
        }
        for p in &self.params {
            if !found.iter().any(|(_, ph)| *ph == p.name) {
                return Err(Error::InvalidValue(format!(
                    "query '{}': param '{}' is declared but never used in the \
                     template",
                    self.name, p.name
                )));
            }
        }

        // Substitute probes and PARSE. A template that only parses for some
        // argument values is not a template, and finding that out at call time
        // means finding out in someone else's session.
        crate::sparql_structure::parse_query(crate::sparql::sparql_parser(), &self.probe_sparql())?
            .map_err(|e| {
                Error::InvalidValue(format!(
                    "query '{}': template does not parse as SPARQL: {e}",
                    self.name
                ))
            })?;

        Ok(())
    }

    /// Refuse a param that stands where one of its values could become query
    /// syntax. The parser decides, on [`awkward_value`]. (A placeholder in a
    /// comment is accepted: no rendered value holds a line break.)
    ///
    /// The strings must also pass [`template::string_faults`], or an empty value
    /// could move where they begin and end.
    fn check_param_places(&self) -> Result<()> {
        if let Some(fault) = self.string_faults().first() {
            return Err(Error::InvalidValue(format!(
                "query '{}': {fault}",
                self.name
            )));
        }
        self.check_each_param()
    }

    pub(crate) fn string_faults(&self) -> Vec<template::StringFault> {
        template::string_faults(&self.template, &self.values(|p| probe_value(&p.kind)))
    }

    /// Try the awkward value of each param, with the other texts filled and
    /// empty.
    pub(crate) fn check_each_param(&self) -> Result<()> {
        for p in &self.params {
            let Some(awkward) = awkward_value(&p.kind) else {
                continue;
            };
            for text in [probe_value("text"), ""] {
                let probe = self.probe_with(|q| {
                    if q.name == p.name {
                        awkward
                    } else if q.kind == "text" {
                        text
                    } else {
                        probe_value(&q.kind)
                    }
                });
                if crate::sparql_structure::parse_query(crate::sparql::sparql_parser(), &probe)?
                    .is_ok()
                {
                    continue;
                }
                let name = &p.name;
                let place = if p.kind == "iri" {
                    format!(
                        "stands where its value could become query syntax: an IRI \
                         may hold an apostrophe and other SPARQL characters. Write \
                         every use inside <...>, whole (<{{{name}}}>) or as part of a \
                         longer IRI, or inside double quotes."
                    )
                } else {
                    format!(
                        "stands outside a string, where its value could \
                         become query syntax. Quote every use \
                         ('{{{name}}}'); for an IRI, declare it iri and write \
                         <{{{name}}}>."
                    )
                };
                return Err(Error::InvalidValue(format!(
                    "query '{}': {} param '{name}' {place}",
                    self.name, p.kind
                )));
            }
        }
        Ok(())
    }
}

impl StoredQuery {
    /// The template with every placeholder replaced by a kind-correct stand-in.
    ///
    /// Parseable exactly when the template is, which is what lets a share
    /// inspect a query's FORM and targeted classes without rendering real
    /// arguments — and without evaluating anything (aegis-fxpbys.2).
    pub(crate) fn probe_sparql(&self) -> String {
        self.probe_with(|p| probe_value(&p.kind))
    }

    fn probe_with(&self, value: impl Fn(&StoredParam) -> &'static str) -> String {
        template::fill(&self.template, &self.values(value))
    }

    fn values(
        &self,
        value: impl Fn(&StoredParam) -> &'static str,
    ) -> std::collections::BTreeMap<&str, String> {
        self.params
            .iter()
            .map(|p| (p.name.as_str(), value(p).to_string()))
            .collect()
    }

    /// Build executable SPARQL by validating and substituting `args`.
    ///
    /// # Errors
    /// A missing required param, a value the kind rejects, or a value that would
    /// change the query itself and not only a value in it.
    pub fn render(&self, args: &std::collections::BTreeMap<String, String>) -> Result<String> {
        Ok(self.bind(args)?.text)
    }

    /// [`Self::render`], with what the text was checked against.
    ///
    /// Renders through `ParamKind::render` — the SAME function the compiled-in
    /// catalog uses — so a stored query and an identical builtin one produce
    /// byte-identical SPARQL. A second renderer would drift, and the drift
    /// would surface as two queries that look the same behaving differently.
    pub(crate) fn bind(
        &self,
        args: &std::collections::BTreeMap<String, String>,
    ) -> Result<template::Bound> {
        let mut values = std::collections::BTreeMap::new();
        for spec in &self.params {
            let raw = match args.get(&spec.name) {
                Some(v) => v.clone(),
                None => match &spec.default {
                    Some(d) => d.clone(),
                    // Unreachable for a STORED query — `validate` refuses an
                    // optional with no default at load. Kept as a refusal
                    // rather than a `continue`, because a `continue` here is
                    // exactly the hole that leaves `{param}` in the SPARQL.
                    None => {
                        return Err(Error::InvalidValue(format!(
                            "named query '{}' requires param '{}'",
                            self.name, spec.name
                        )));
                    }
                },
            };
            let kind =
                crate::mcp::named_query::ParamKind::from_label(&spec.kind).ok_or_else(|| {
                    Error::InvalidValue(format!(
                        "named query '{}': param '{}' has unknown kind '{}'",
                        self.name, spec.name, spec.kind
                    ))
                })?;
            let value = crate::mcp::iri_param::render(kind, &self.template, &spec.name, &raw)?;
            values.insert(spec.name.as_str(), value);
        }
        template::bind(&self.name, &self.template, &values)
    }

    /// The self-describing catalog entry, flagged `stored` so a caller can tell
    /// it from a compiled-in one.
    #[must_use]
    pub fn to_catalog_json(&self) -> serde_json::Value {
        let params: Vec<serde_json::Value> = self
            .params
            .iter()
            .map(|p| {
                serde_json::json!({
                    "name": p.name,
                    "type": p.kind,
                    "required": p.required,
                    "default": p.default,
                    "description": p.description,
                })
            })
            .collect();
        serde_json::json!({
            "name": self.name,
            "description": self.description,
            "params": params,
            "dataset": self.dataset,
            "source": "stored",
        })
    }
}

impl Store {
    /// Store a named query, **closing** any prior version (quipu #79).
    ///
    /// Validated before anything is written — see [`StoredQuery::validate`].
    ///
    /// # Errors
    /// Validation failures, and store errors.
    pub fn query_load(&self, q: &StoredQuery, timestamp: &str) -> Result<()> {
        q.validate()?;
        self.query_carry(q, timestamp)
    }

    /// [`Self::query_load`] for a definition this version already stores, copied
    /// into an export: its param places are not judged again.
    pub(crate) fn query_carry(&self, q: &StoredQuery, timestamp: &str) -> Result<()> {
        q.check_definition()?;
        let tx = self.latest_tx_id()?;
        self.ensure_ownership_writable()?;
        self.conn.execute_batch("SAVEPOINT quipu_query_load")?;
        let result = (|| -> Result<()> {
            self.conn.execute(
                "UPDATE queries SET valid_to = ?2 \
                 WHERE name = ?1 AND valid_to IS NULL AND valid_from < ?2",
                params![q.name, timestamp],
            )?;
            self.conn.execute(
                "DELETE FROM queries WHERE name = ?1 AND valid_from = ?2",
                params![q.name, timestamp],
            )?;
            self.conn.execute(
                "DELETE FROM query_params WHERE name = ?1 AND valid_from = ?2",
                params![q.name, timestamp],
            )?;
            self.conn.execute(
                "INSERT INTO queries (name, description, template, dataset, valid_from, valid_to, tx) \
                 VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6)",
                params![q.name, q.description, q.template, q.dataset, timestamp, tx],
            )?;
            for (ord, p) in q.params.iter().enumerate() {
                self.conn.execute(
                    "INSERT INTO query_params \
                     (name, valid_from, ord, param, kind, required, default_val, description) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        q.name,
                        timestamp,
                        i64::try_from(ord).unwrap_or(i64::MAX),
                        p.name,
                        p.kind,
                        i64::from(p.required),
                        p.default,
                        p.description,
                    ],
                )?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                crate::store::release::release(&self.conn, "quipu_query_load")?;
                Ok(())
            }
            Err(e) => {
                let _ = crate::store::release::rollback_release(&self.conn, "quipu_query_load");
                Err(e)
            }
        }
    }

    /// A stored query by name, current version only.
    pub fn query_get(&self, name: &str) -> Result<Option<StoredQuery>> {
        let row: Option<(String, String, String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT name, description, template, dataset FROM queries \
                 WHERE name = ?1 AND valid_to IS NULL",
                params![name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((name, description, template, dataset)) = row else {
            return Ok(None);
        };
        Ok(Some(StoredQuery {
            params: self.query_params_of(&name)?,
            name,
            description,
            template,
            dataset,
        }))
    }

    fn query_params_of(&self, name: &str) -> Result<Vec<StoredParam>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.param, p.kind, p.required, p.default_val, p.description \
             FROM query_params p JOIN queries q \
               ON q.name = p.name AND q.valid_from = p.valid_from \
             WHERE p.name = ?1 AND q.valid_to IS NULL ORDER BY p.ord",
        )?;
        let out = stmt
            .query_map(params![name], |r| {
                Ok(StoredParam {
                    name: r.get(0)?,
                    kind: r.get(1)?,
                    required: r.get::<_, i64>(2)? != 0,
                    default: r.get(3)?,
                    description: r.get(4)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(out)
    }

    /// Every current stored query, by name.
    pub fn query_list(&self) -> Result<Vec<StoredQuery>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM queries WHERE valid_to IS NULL ORDER BY name")?;
        let names = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut out = Vec::with_capacity(names.len());
        for n in names {
            if let Some(q) = self.query_get(&n)? {
                out.push(q);
            }
        }
        Ok(out)
    }

    /// Close a stored query's current version. **Never deletes** — the prior
    /// definition stays queryable, as #71 established for shapes.
    pub fn query_remove(&self, name: &str, timestamp: &str) -> Result<bool> {
        let affected = self.conn.execute(
            "UPDATE queries SET valid_to = ?2 WHERE name = ?1 AND valid_to IS NULL",
            params![name, timestamp],
        )?;
        Ok(affected > 0)
    }
}

#[cfg(test)]
#[path = "queries_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "queries_admitted_tests.rs"]
mod admitted_tests;
