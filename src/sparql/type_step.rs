//! Evaluate a constant `rdf:type` pattern over all rows of a nested-loop step.
//!
//! The pattern order can put a sparse pattern before the type. The type then
//! tests the subjects of many rows, and one evaluation per row reads the class
//! hierarchy and prepares its statements every time. Here the hierarchy is read
//! once for the step, and each statement tests up to [`BATCH`] rows.
//!
//! The rows and their order are those of one evaluation per row.

use std::collections::HashSet;

use spargebra::term::{TermPattern, TriplePattern};

use super::pattern_util::check_eval_budget;
use super::rdfs::{
    collect_class_and_subclasses, eval_type_pattern_with_subclasses, expands_subclasses,
    is_rdf_type_pattern, push_visibility,
};
use super::sql_in::sql_ref_in;
use super::{Bindings, TemporalContext};
use crate::error::{Error, Result};
use crate::store::Store;
use crate::types::Value;

/// Rows whose subjects one statement tests.
pub(super) const BATCH: usize = 512;

/// One parameter per class, leaving room under SQLite's 32,766 variable
/// limit for the subject list, predicate and temporal filters.
const CLASS_BATCH: usize = 4096;

/// Extend `rows` by the type pattern `tp`, or `None` when `tp` is not a type
/// pattern that expands over subclasses here.
///
/// `row_limit` is the pushed-down LIMIT, given only for the last pattern.
pub(super) fn eval(
    store: &Store,
    tp: &TriplePattern,
    rows: &[Bindings],
    ctx: &TemporalContext,
    row_limit: Option<usize>,
) -> Result<Option<Vec<Bindings>>> {
    let TermPattern::NamedNode(class) = &tp.object else {
        return Ok(None);
    };
    if !is_rdf_type_pattern(tp) || !expands_subclasses(ctx) {
        return Ok(None);
    }
    if rows.is_empty() || row_limit == Some(0) {
        return Ok(Some(Vec::new()));
    }
    let class_ids = collect_class_and_subclasses(store, class.as_str())?;
    if class_ids.is_empty() {
        // A class that only an attached layer names is matched literally.
        let unknown = store.lookup_all(class.as_str())?.is_empty();
        return Ok(unknown.then(Vec::new));
    }
    let mut out = Output {
        rows: Vec::new(),
        ctx,
        row_limit,
    };
    // Every row of a group binds the same variables, so the first one decides.
    if subject(tp, &rows[0]).is_some() {
        test_subjects(store, tp, rows, &class_ids, &mut out)?;
    } else {
        join_members(store, tp, rows, &class_ids, &mut out)?;
    }
    Ok(Some(out.rows))
}

/// Keep the rows whose bound subject is in the class.
fn test_subjects(
    store: &Store,
    tp: &TriplePattern,
    rows: &[Bindings],
    class_ids: &[i64],
    out: &mut Output<'_>,
) -> Result<()> {
    for batch in rows.chunks(BATCH) {
        check_eval_budget(out.ctx, 0, out.rows.len())?;
        let members = members_among(store, tp, batch, class_ids, out.ctx)?;
        for row in batch {
            check_eval_budget(out.ctx, 1, out.rows.len())?;
            let member = matches!(subject(tp, row), Some(Value::Ref(id)) if members.contains(id));
            if member && out.push(row.clone())? {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Pair each row with every member: no row binds the subject, so the members
/// are the same for all of them. A constant subject gives one empty member, or
/// none.
fn join_members(
    store: &Store,
    tp: &TriplePattern,
    rows: &[Bindings],
    class_ids: &[i64],
    out: &mut Output<'_>,
) -> Result<()> {
    // No row can use more members than the whole result may hold.
    let budget = out.ctx.materialization_cap.map(|cap| cap.saturating_add(1));
    let limit = match (out.row_limit, budget) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let free = Bindings::default();
    let members = eval_type_pattern_with_subclasses(store, tp, &free, class_ids, out.ctx, limit)?;
    for (i, row) in rows.iter().enumerate() {
        check_eval_budget(out.ctx, i, out.rows.len())?;
        for (j, member) in members.iter().enumerate() {
            check_eval_budget(out.ctx, j, 0)?;
            let mut joined = row.clone();
            joined.extend(member.iter().map(|(k, v)| (k.clone(), v.clone())));
            if out.push(joined)? {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// The canonical ids of the subjects of `rows` that are in the class.
fn members_among(
    store: &Store,
    tp: &TriplePattern,
    rows: &[Bindings],
    class_ids: &[i64],
    ctx: &TemporalContext,
) -> Result<HashSet<i64>> {
    let mut bound = HashSet::new();
    let mut ids: Vec<i64> = Vec::new();
    for row in rows {
        // A literal or a query-only term (a negative id) is in no class.
        if let Some(Value::Ref(id)) = subject(tp, row)
            && *id >= 0
            && bound.insert(*id)
        {
            ids.extend(store.lookup_all(&store.resolve(*id)?)?);
        }
    }
    let mut members = HashSet::new();
    let Some(type_id) = store.lookup(super::rdfs::RDF_TYPE)? else {
        return Ok(members);
    };
    if ids.is_empty() {
        return Ok(members);
    }
    // CROSS JOIN fixes the order: one index seek per subject. With a plain
    // `e IN (…)`, SQLite may read the whole class and filter it instead.
    let list: Vec<String> = ids.iter().map(ToString::to_string).collect();
    let mut params: Vec<Box<dyn rusqlite::types::ToSql>> =
        vec![Box::new(format!("[{}]", list.join(","))), Box::new(type_id)];
    // Union the matches before replaying input rows in their original order.
    for classes in class_ids.chunks(CLASS_BATCH) {
        check_eval_budget(ctx, 0, 0)?;
        params.truncate(2); // Keep only the subjects and predicate.
        let mut conditions = vec![
            "e = subject.value".to_string(),
            "a = ?2".to_string(),
            sql_ref_in(classes, &mut params),
            "op = 1".to_string(),
            "g = 0".to_string(),
        ];
        push_visibility(ctx, &mut conditions, &mut params);
        let sql = format!(
            "SELECT DISTINCT e FROM json_each(?1) AS subject CROSS JOIN facts WHERE {}",
            conditions.join(" AND ")
        );
        let refs: Vec<&dyn rusqlite::types::ToSql> =
            params.iter().map(std::convert::AsRef::as_ref).collect();
        let mut stmt = store.prepare_cached(&sql)?;
        let mut found = stmt.query(refs.as_slice())?;
        while let Some(row) = found.next()? {
            members.insert(store.canonical_id(row.get(0)?)?);
        }
    }
    Ok(members)
}

/// The value `row` gives the subject of `tp`. `None` for a constant subject.
pub(super) fn subject<'a>(tp: &TriplePattern, row: &'a Bindings) -> Option<&'a Value> {
    // An if-chain, not a match: TermPattern's variant set depends on features.
    if let TermPattern::Variable(v) = &tp.subject {
        row.get(v.as_str())
    } else if let TermPattern::BlankNode(b) = &tp.subject {
        row.get(b.as_str())
    } else {
        None
    }
}

/// Result rows under the limits of the nested loop.
struct Output<'a> {
    rows: Vec<Bindings>,
    ctx: &'a TemporalContext,
    row_limit: Option<usize>,
}

impl Output<'_> {
    /// Add one row. True when the pushed-down LIMIT is reached.
    fn push(&mut self, row: Bindings) -> Result<bool> {
        if let Some(cap) = self.ctx.materialization_cap
            && self.rows.len() >= cap
        {
            return Err(Error::QueryComplexity { limit: cap });
        }
        self.rows.push(row);
        Ok(self.row_limit.is_some_and(|cap| self.rows.len() >= cap))
    }
}

#[cfg(test)]
#[path = "type_step_tests.rs"]
mod tests;
