//! Catch-up planning: which claims of a member differ from the fenced cut.
use super::GraphFact;
use std::collections::BTreeMap;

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
