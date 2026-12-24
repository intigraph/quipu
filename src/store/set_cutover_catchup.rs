//! Catch-up planning: which claims of a member differ from the fenced cut.
use super::{GraphFact, Store};
use crate::{Result, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Every claim a transaction after `?2` asserted or closed in graph `?1`, with
/// repeats: a plain `UNION` sorts both sides and walks the whole table for it.
pub(super) const TOUCHED_SQL: &str = "SELECT e, a, v FROM facts WHERE tx > ?2 AND +g = ?1 \
     UNION ALL SELECT e, a, v FROM facts WHERE retracted_tx > ?2 AND +g = ?1";

const CLAIM_SQL: &str = "SELECT f.e, f.a, f.v, f.valid_from, t.source \
     FROM facts f JOIN transactions t ON f.tx = t.id \
     WHERE f.e = ?2 AND f.a = ?3 AND f.v = ?4 AND +f.g = ?1 \
       AND f.op = 1 AND f.valid_to IS NULL";

/// The current facts of every claim legacy touched after the prepared cut, as
/// (owner facts, legacy facts). Claims outside this list still equal the
/// prepared copy as long as each later write carried a transaction; the caller
/// proves the whole member and compares in full when that does not hold.
pub(super) fn later_claims(
    legacy: &Store,
    owner: &Store,
    graph: &str,
    prepared_tx: i64,
) -> Result<(Vec<GraphFact>, Vec<GraphFact>)> {
    let (mut old, mut new) = (Vec::new(), Vec::new());
    let (Some(from), Some(to)) = (
        legacy.committed_graph_id(graph)?,
        owner.committed_graph_id(graph)?,
    ) else {
        return Ok((old, new));
    };
    let touched = legacy
        .conn
        .prepare(TOUCHED_SQL)?
        .query_map([from, prepared_tx], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get(2)?))
        })?
        .collect::<std::result::Result<BTreeSet<(i64, i64, Vec<u8>)>, _>>()?;
    // Term ids are file-local. A term the owner lacks has no facts there.
    let local = |id: i64| owner.lookup(&legacy.resolve(id)?);
    for (e, a, v) in touched {
        new.extend(legacy.read_graph_facts(CLAIM_SQL, rusqlite::params![from, e, a, v])?);
        let v = match Value::from_bytes(&v)? {
            Value::Ref(id) => local(id)?.map(|id| Value::Ref(id).to_bytes()),
            _ => Some(v),
        };
        if let (Some(e), Some(a), Some(v)) = (local(e)?, local(a)?, v) {
            old.extend(owner.read_graph_facts(CLAIM_SQL, rusqlite::params![to, e, a, v])?);
        }
    }
    Ok((old, new))
}

/// One retraction closes the current claims of a subject, predicate and
/// object in the graph, whatever their source or valid-from. Facts that share
/// this key are therefore rewritten together or not at all.
type ClaimKey<'f> = (&'f str, &'f str, String);

fn claim_key(f: &GraphFact) -> ClaimKey<'_> {
    (
        f.fact.subject.as_str(),
        f.fact.predicate.as_str(),
        format!("{:?}", f.fact.object),
    )
}

/// Exact per-fact identity, multiplicity included once sorted.
fn fact_identity(f: &GraphFact) -> (String, Option<&str>) {
    (f.fact.canonical(), f.source.as_deref())
}

/// The claims whose facts differ between the owner's current member and the
/// fenced cut, as (facts to retract, facts to assert). A claim with the same
/// facts, multiplicity, valid-from and source on both sides is left alone.
pub(super) fn changed_claims<'f>(
    old: &'f [GraphFact],
    new: &'f [GraphFact],
) -> (Vec<&'f GraphFact>, Vec<&'f GraphFact>) {
    let mut claims: BTreeMap<ClaimKey<'f>, (Vec<&'f GraphFact>, Vec<&'f GraphFact>)> =
        BTreeMap::new();
    for f in old {
        claims.entry(claim_key(f)).or_default().0.push(f);
    }
    for f in new {
        claims.entry(claim_key(f)).or_default().1.push(f);
    }
    let (mut retract, mut assert) = (Vec::new(), Vec::new());
    for (before, after) in claims.into_values() {
        let identities = |side: &[&'f GraphFact]| {
            let mut ids: Vec<_> = side.iter().map(|f| fact_identity(f)).collect();
            ids.sort();
            ids
        };
        if identities(&before) != identities(&after) {
            retract.extend(before);
            assert.extend(after);
        }
    }
    (retract, assert)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::SliceFact;

    fn fact(s: &str, o: &str, source: Option<&str>) -> GraphFact {
        GraphFact {
            source: source.map(Into::into),
            fact: SliceFact {
                subject: s.into(),
                predicate: "urn:p".into(),
                object: Ok(o.into()),
                valid_from: "2026-11-01T00:00:00Z".into(),
            },
        }
    }

    #[test]
    fn only_changed_claims_are_rewritten() {
        let src = Some("snapshot:source");
        let old = [
            fact("urn:same", "urn:o", src),
            fact("urn:gone", "urn:o", src),
            fact("urn:resourced", "urn:o", src),
            fact("urn:twice", "urn:o", src),
            fact("urn:twice", "urn:o", src),
        ];
        let new = [
            fact("urn:same", "urn:o", src),
            fact("urn:resourced", "urn:o", Some("other")),
            fact("urn:twice", "urn:o", src),
            fact("urn:new", "urn:o", src),
        ];
        let (retract, assert) = changed_claims(&old, &new);
        let subjects = |side: &[&GraphFact]| {
            let mut s: Vec<_> = side.iter().map(|f| f.fact.subject.clone()).collect();
            s.sort();
            s
        };
        // An unchanged claim is untouched; a source change or a lost
        // duplicate rewrites the whole claim; arrivals only assert.
        assert_eq!(
            subjects(&retract),
            ["urn:gone", "urn:resourced", "urn:twice", "urn:twice"]
        );
        assert_eq!(subjects(&assert), ["urn:new", "urn:resourced", "urn:twice"]);
        assert_eq!(changed_claims(&old, &old), (Vec::new(), Vec::new()));
    }
}
