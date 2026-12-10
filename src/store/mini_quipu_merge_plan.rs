//! Mini-Quipu M3 planning: open `theirs` read-only and plan one member with
//! the fork path's own `Store::fork_merge`, carrying terms into the home
//! dictionary by IRI and literal value (never by term id).
use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::params;

use super::super::{MergeBase, MiniForkEntry, classified, live_digest_with_budget};
use super::{MergeRefusal, refused};
use crate::{
    Result, Store,
    merge_core::selection::Mode,
    schema::ROOT_GRAPH_IRI,
    store::forks_merge::{ForkMerge, ForkResolutions},
    types::{Fact, Value},
};
/// The mini-Quipu file on a read-only connection, after step 1.
pub(super) fn open_theirs(path: &Path, entry: &MiniForkEntry, cold: bool) -> Result<Store> {
    open_theirs_with(path, entry, cold, || {})
}

/// The hook controls a concurrent commit after the pin check in snapshot tests.
pub(super) fn open_theirs_with(
    path: &Path,
    entry: &MiniForkEntry,
    cold: bool,
    after_pin: impl FnOnce(),
) -> Result<Store> {
    let mini = super::super::local::read::open(path, entry, cold)?;
    super::super::local::refresh::check_local(&mini)?;
    // Pin verification, planning and carriage must read one SQLite snapshot.
    mini.conn.execute_batch("BEGIN DEFERRED")?;
    // Admission checks the live registry, including removals and rows whose
    // recorded transaction lies beyond the data head.
    let shapes = mini.get_combined_shapes()?.unwrap_or_default();
    if crate::client_changeset::digest(shapes.as_bytes()) != entry.shapes_hash {
        return Err(classified(
            crate::mini_quipu_refusal::Refusal::ShapePinDrift,
            "current mini-Quipu shapes differ from the recorded shapes revision",
        ));
    }
    after_pin();
    crate::mini_declaration_binding::verify(&mini.conn)?;
    Ok(mini)
}

pub(super) fn graph_of(store: &Store, iri: &str) -> Result<Option<i64>> {
    if iri == ROOT_GRAPH_IRI {
        return Ok(Some(crate::schema::ROOT_GRAPH));
    }
    store.committed_graph_id(iri)
}

fn term(home: &Store, iri: &str, read_only: bool) -> Result<i64> {
    if read_only {
        home.query_ref(iri)
    } else {
        home.intern(iri)
    }
}

/// A mini-Quipu value as the same RDF term in the home dictionary.
fn carry(home: &Store, mini: &Store, v: &Value, read_only: bool) -> Result<Value> {
    match v {
        Value::Ref(id) => Ok(Value::Ref(term(home, &mini.resolve(*id)?, read_only)?)),
        other => Ok(other.clone()),
    }
}

/// Carry a mini-Quipu fact into home terms.
pub(super) fn carried(home: &Store, mini: &Store, f: Fact, read_only: bool) -> Result<Fact> {
    Ok(Fact {
        entity: term(home, &mini.resolve(f.entity)?, read_only)?,
        attribute: term(home, &mini.resolve(f.attribute)?, read_only)?,
        value: carry(home, mini, &f.value, read_only)?,
        ..f
    })
}

/// Plan one writable member exactly as fork promote plans ROOT against its
/// fork graph: base at the cut (the home cut, or the mini-Quipu's own state
/// at the last merged head), ours now, theirs from the file.
pub(super) fn plan_member(
    home: &Store,
    mini: &Store,
    graph: &str,
    (base, cut): (&MergeBase, i64),
    resolved: Option<&ForkResolutions>,
    mode: Mode,
    td: Option<&str>,
) -> Result<(i64, i64, ForkMerge)> {
    plan_member_with(home, mini, graph, (base, cut), resolved, mode, td, false)
}

/// Lookup-only carry uses query-local negative IDs for terms absent at home.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_member_with(
    home: &Store,
    mini: &Store,
    graph: &str,
    (base, cut): (&MergeBase, i64),
    resolved: Option<&ForkResolutions>,
    mode: Mode,
    td: Option<&str>,
    read_only: bool,
) -> Result<(i64, i64, ForkMerge)> {
    let g = graph_of(home, graph)?.ok_or_else(|| {
        classified(
            crate::mini_quipu_refusal::Refusal::MembershipMismatch,
            "a writable member is absent at home",
        )
    })?;
    let mg = graph_of(mini, graph)?.ok_or_else(|| {
        classified(
            crate::mini_quipu_refusal::Refusal::MembershipMismatch,
            "a writable member is absent locally",
        )
    })?;
    let theirs = mini
        .current_facts_in_graph(mg)?
        .into_iter()
        .map(|f| carried(home, mini, f, read_only))
        .collect::<Result<Vec<_>>>()?;
    let base = match base {
        MergeBase::Home => home.graph_facts_as_of(g, cut)?,
        MergeBase::Mini { head, .. } => mini
            .graph_facts_as_of(mg, *head)?
            .into_iter()
            .map(|f| carried(home, mini, f, read_only))
            .collect::<Result<Vec<_>>>()?,
    };
    let closes = |e: i64, a: i64| -> Result<BTreeMap<Vec<u8>, String>> {
        let (Some(me), Some(ma)) = (
            mini.lookup(&home.resolve(e)?)?,
            mini.lookup(&home.resolve(a)?)?,
        ) else {
            return Ok(BTreeMap::new());
        };
        let mut out = BTreeMap::new();
        let mut stmt = mini.conn.prepare_cached(
            "SELECT v, valid_to FROM facts WHERE g = ?1 AND e = ?2 AND a = ?3 AND op = 1 \
             AND valid_to IS NOT NULL ORDER BY retracted_tx DESC, rowid DESC",
        )?;
        let rows: Vec<(Vec<u8>, String)> = stmt
            .query_map(params![mg, me, ma], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (v, to) in rows {
            let v = carry(home, mini, &Value::from_bytes(&v)?, read_only)?;
            out.entry(v.term_key()).or_insert(to);
        }
        Ok(out)
    };
    let ours = home.current_facts_in_graph(g)?;
    // A request spans members; the fork core still judges one graph at a time.
    // Its own accepted-slot set scopes decisions without accepting unrelated keys.
    let scoped = if let Some(resolved) = resolved {
        let preview = home.fork_merge(
            base.clone(),
            ours.clone(),
            theirs.clone(),
            None,
            &closes,
            mode,
            None,
        )?;
        Some(
            resolved
                .iter()
                .filter(|(key, _)| preview.resolution_slots.contains(key))
                .map(|(key, values)| (*key, values.clone()))
                .collect::<ForkResolutions>(),
        )
    } else {
        None
    };
    let merge = home.fork_merge(base, ours, theirs, scoped.as_ref(), &closes, mode, td)?;
    Ok((g, mg, merge))
}

/// The mini-Quipu's live state at `head`, checked against `expected`.
pub(super) fn verified_mini(
    mini: &Store,
    entry: &MiniForkEntry,
    head: i64,
    expected: &str,
) -> Result<String> {
    let digest = live_digest_with_budget(mini, head, &entry.writable, entry.base_row_budget)
        .map_err(|_| {
            refused(
                MergeRefusal::BaseUnavailable,
                "the mini-Quipu cannot rebuild its state at the merged head",
            )
        })?;
    if digest != expected {
        return Err(refused(
            MergeRefusal::BaseMismatch,
            "the mini-Quipu's state at the merged head differs from the recorded digest",
        ));
    }
    Ok(digest)
}

/// Step 2 for a later merge. The first merge plans against the home cut. A
/// remainder (the same incoming as the last merge) reuses that merge's base.
/// A new head plans against the mini-Quipu's own state at the last merged
/// head, checked against the digest home recorded (`base-mismatch` if the
/// history was rewritten, `base-unavailable` if it cannot be read), and
/// refuses while the last merge still holds slots (`remainder-pending`).
pub(super) fn later_base(
    mini: &Store,
    entry: &MiniForkEntry,
    incoming: &str,
) -> Result<(MergeBase, Option<String>)> {
    let (head, last) = match (entry.merged_head, entry.last_merge.as_ref()) {
        (None, _) => return Ok((MergeBase::Home, None)),
        (Some(head), Some(last)) => (head, last),
        (Some(head), None) => {
            return Err(refused(
                MergeRefusal::SecondMerge,
                &format!(
                    "the entry was advanced to mini head {head} with no recorded \
                     last merge (an M3-era home cut); re-fork from current home"
                ),
            ));
        }
    };
    if last.incoming == incoming {
        // A remainder reuses the earlier base. A mini base is re-verified:
        // the history may have been rewritten since that merge.
        if let MergeBase::Mini { head, digest } = &last.base {
            verified_mini(mini, entry, *head, digest)?;
        }
        return Ok((last.base.clone(), Some(last.merge_id.clone())));
    }
    if last.held > 0 {
        return Err(refused(
            MergeRefusal::RemainderPending,
            &format!(
                "merge {} still holds {} slot(s); apply its remainder (the same \
                 incoming) first, or re-fork if the mini-Quipu has written since",
                last.merge_id, last.held
            ),
        ));
    }
    let digest = verified_mini(mini, entry, head, &last.head_digest)?;
    Ok((
        MergeBase::Mini { head, digest },
        Some(last.merge_id.clone()),
    ))
}
