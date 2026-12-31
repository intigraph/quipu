use super::*;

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
        for fact in self.store.current_facts_in_graph(graph)? {
            let iri = self.store.resolve(fact.entity)?;
            let key = revision_key(&iri)?;
            match self.store.resolve(fact.attribute)?.as_str() {
                crate::namespace::RDF_TYPE => {
                    if let crate::Value::Ref(class) = fact.value
                        && self.store.resolve(class)? == REVISION
                    {
                        typed.insert(fact.entity);
                    } else {
                        return Err(denied());
                    }
                    continue;
                }
                RECORD => {}
                _ => return Err(denied()),
            }
            if !recorded.insert(fact.entity) {
                return Err(denied());
            }
            let crate::Value::Str(json) = fact.value else {
                return Err(denied());
            };
            let Ok(grant) = serde_json::from_str::<ReadGrant>(&json) else {
                blocked.insert(key.to_owned());
                continue;
            };
            // A foreign issuer or a broken binding leaves no ID to trust, so
            // both refuse the scan before any other defect is considered.
            if grant.issuer != self.owner || revision_iri(&grant) != iri {
                return Err(denied());
            }
            owner_proven = true;
            if grant.validate(&self.owner).is_err() {
                blocked.insert(key.to_owned());
                continue;
            }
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
