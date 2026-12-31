use std::borrow::Cow;

use rusqlite::types::ValueRef;

use super::*;
use crate::stored_grant::StoredGrant;

const REVISION_PREFIX: &str = "urn:quipu:read-policy:revision:";

pub(super) fn grant_key(id: &str) -> String {
    format!("{:x}", Sha256::digest(id.as_bytes()))
}

fn revision_key(iri: &str) -> Result<&str> {
    let (key, revision) = iri
        .strip_prefix(REVISION_PREFIX)
        .and_then(|suffix| suffix.split_once(':'))
        .ok_or_else(denied)?;
    if key.len() != 64
        || !key
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        || revision.starts_with('0')
        || !revision.bytes().all(|b| b.is_ascii_digit())
        || revision.parse::<u64>().is_err()
    {
        return Err(denied());
    }
    Ok(key)
}

pub(super) fn revision_iri(grant: &ReadGrant) -> String {
    format!(
        "{REVISION_PREFIX}{}:{}",
        grant_key(&grant.id),
        grant.revision
    )
}

fn value(raw: ValueRef<'_>) -> Option<crate::Value> {
    crate::Value::from_bytes(raw.as_blob().ok()?).ok()
}

/// Only a plain string holds a grant; other terms and datatypes do not.
fn text(raw: ValueRef<'_>) -> Option<Cow<'_, str>> {
    match value(raw)? {
        crate::Value::Str(json) => Some(Cow::Owned(json)),
        _ => None,
    }
}

impl OwnerReadPolicy {
    /// Fresh authoritative snapshot; no last-known-good policy fallback.
    pub fn snapshot(&self) -> Result<ReadPolicy> {
        let read = self
            .store
            .conn
            .is_autocommit()
            .then(|| self.store.conn.unchecked_transaction())
            .transpose()?;
        let generation = u64::try_from(self.store.latest_tx_id()?).map_err(|_| denied())?;
        let graph = self.store.committed_graph_id(CONTROL)?.ok_or_else(denied)?;
        // The revision subject binds the ID independently of the payload.
        // Delay filtering until every revision has had a chance to veto it.
        let mut latest: BTreeMap<String, ReadGrant> = BTreeMap::new();
        let mut blocked = BTreeSet::new();
        let mut owner_proven = false;
        let mut typed = BTreeSet::new();
        let mut recorded = BTreeSet::new();
        // Raw values: decoding them here would let one bad value end the scan.
        let mut statement = self.store.conn.prepare(
            "SELECT DISTINCT e, a, v FROM facts
             WHERE op = 1 AND valid_to IS NULL AND g = ?1",
        )?;
        let mut rows = statement.query([graph])?;
        while let Some(row) = rows.next()? {
            // Step 1, trust: ID and revision come from the subject alone.
            let entity: i64 = row.get(0)?;
            let iri = self.store.resolve(entity)?;
            let key = revision_key(&iri)?;
            let raw = row.get_ref(2)?;
            match self.store.resolve(row.get(1)?)?.as_str() {
                crate::namespace::RDF_TYPE => {
                    if let Some(crate::Value::Ref(class)) = value(raw)
                        && self.store.resolve(class)? == REVISION
                    {
                        typed.insert(entity);
                    } else {
                        return Err(denied());
                    }
                    continue;
                }
                RECORD => {}
                _ => return Err(denied()),
            }
            if !recorded.insert(entity) {
                return Err(denied());
            }
            // Step 2, content: nothing in this value can end the scan.
            let stored = StoredGrant::read(raw, text, |g: &ReadGrant| g.validate(&self.owner));
            // A readable record that names a foreign issuer or another key
            // leaves no ID to trust, whatever else is wrong with it.
            if let Some(record) = stored.record() {
                if record.issuer != self.owner || revision_iri(record) != iri {
                    return Err(denied());
                }
                owner_proven = true;
            }
            let StoredGrant::Valid(grant) = stored else {
                blocked.insert(key.to_owned());
                continue;
            };
            match latest.get(key) {
                Some(old) if old.revision == grant.revision => return Err(denied()),
                Some(old) if old.revision > grant.revision => {}
                _ => {
                    latest.insert(key.to_owned(), grant);
                }
            }
        }
        crate::metrics::refusals::BlockedGrants::Read.observe(&blocked);
        // A nonempty policy needs at least one bound record from this issuer,
        // even if that record's ID is blocked from authorizing requests.
        if typed != recorded || (!recorded.is_empty() && !owner_proven) {
            return Err(denied());
        }
        let grants: BTreeMap<_, _> = latest
            .into_iter()
            .filter(|(key, _)| !blocked.contains(key))
            .map(|(_, grant)| (grant.id.clone(), grant))
            .collect();
        let bytes = serde_json::to_vec(&(generation, &grants)).map_err(|_| denied())?;
        let digest = format!("{:x}", Sha256::digest(bytes));
        if let Some(read) = read {
            read.commit()?;
        }
        Ok(ReadPolicy {
            generation,
            digest,
            blocked,
            grants,
        })
    }
}
