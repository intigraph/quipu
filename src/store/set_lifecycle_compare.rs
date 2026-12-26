//! One read of a set member in both files: two seals and the exact difference.
//!
//! Both sides are streamed into bounded sorts and merged. No fact stays in
//! memory; a difference is kept as the place of its row in its own file.
use super::digest::{Rows, digest_row};
use crate::Result;
use crate::store::Store;
use crate::store::bounded_sort::SortedRows;
use crate::store::routed_reverse::GRAPH_FACTS_SQL;
use std::cmp::Ordering;

/// What one read of a member found in the two files.
pub(in crate::store) struct Compared {
    /// Current-state seal of the legacy member.
    pub legacy: String,
    /// Current-state seal of the owner member.
    pub owner: String,
    pub owner_facts: usize,
    pub difference: Difference,
}

/// Row ids of the facts that only one file holds, multiplicity included.
#[derive(Default)]
pub(in crate::store) struct Difference {
    pub legacy: Vec<i64>,
    pub owner: Vec<i64>,
}

/// Bytes after the seal row: subject length, predicate length, row id. The two
/// lengths make equal rows equal facts even if an invalid IRI contains the
/// separators of the seal row. A seal row is one complete JSON array, so none
/// is a prefix of another and the suffix does not disturb their order.
const SPLIT: usize = 16;
const PLACE: usize = 8;

fn sorted(store: &Store, graph: &str, g: Option<i64>) -> Result<(SortedRows, usize)> {
    let (mut rows, mut facts) = (SortedRows::new(store), 0);
    if let Some(g) = g {
        store.each_graph_row(GRAPH_FACTS_SQL, [g], |place, fact| {
            let mut row = digest_row(store, graph, &fact)?;
            row.reserve_exact(SPLIT + PLACE);
            for length in [fact.fact.subject.len(), fact.fact.predicate.len()] {
                row.extend((length as u64).to_be_bytes());
            }
            row.extend(place.get::<_, i64>(5)?.to_be_bytes());
            facts += 1;
            rows.push(row)
        })?;
    }
    Ok((rows, facts))
}

/// Read the member in both files at the same time, one thread for each file.
pub(in crate::store) fn compare(
    legacy: &mut Store,
    owner: &Store,
    graph: &str,
) -> Result<Compared> {
    let g = owner.routed_graph_id(graph)?;
    let interrupt = legacy.conn.get_interrupt_handle();
    let (left, right) = std::thread::scope(|scope| {
        let reader = scope.spawn(move || {
            let g = legacy.committed_graph_id(graph)?;
            sorted(legacy, graph, g)
        });
        let right = sorted(owner, graph, Some(g));
        if right.is_err() {
            // The refusal is already certain: do not finish the long read.
            interrupt.interrupt();
        }
        (reader.join(), right)
    });
    let (right, owner_facts) = right?;
    let (left, _) = left.map_err(|_| super::refused("legacy reader stopped"))??;
    merge(left, right, owner_facts)
}

fn merge(legacy: SortedRows, owner: SortedRows, owner_facts: usize) -> Result<Compared> {
    let place = |row: &[u8]| {
        let mut id = [0; PLACE];
        id.copy_from_slice(&row[row.len() - PLACE..]);
        i64::from_be_bytes(id)
    };
    let seal = |row: &[u8]| row.len() - PLACE - SPLIT;
    let (mut left, mut right) = (legacy.merged()?, owner.merged()?);
    let (mut old, mut new) = (left.next()?, right.next()?);
    let (mut sealed, mut current) = (Rows::start(), Rows::start());
    let mut difference = Difference::default();
    loop {
        let order = match (&old, &new) {
            (None, None) => break,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(a), Some(b)) => a[..a.len() - PLACE].cmp(&b[..b.len() - PLACE]),
        };
        if let Some(row) = old.take_if(|_| order.is_le()) {
            sealed.add(&row[..seal(&row)]);
            if order.is_lt() {
                difference.legacy.push(place(&row));
            }
            old = left.next()?;
        }
        if let Some(row) = new.take_if(|_| order.is_ge()) {
            current.add(&row[..seal(&row)]);
            if order.is_gt() {
                difference.owner.push(place(&row));
            }
            new = right.next()?;
        }
    }
    Ok(Compared {
        legacy: sealed.finish(),
        owner: current.finish(),
        owner_facts,
        difference,
    })
}
