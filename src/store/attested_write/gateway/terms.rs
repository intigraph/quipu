//! Inspect one snapshot completely before reporting either a match or absence.
use super::*;
use crate::attest_gateway::{
    MAX_LIFETIME_SECS,
    terms::{GrantQuery, GrantTerms},
};
use crate::writer_scope::denied;
use sha2::{Digest, Sha256};

const MAX_ROWS: i64 = 256;
const MAX_BYTES: usize = 16 * 1024 * 1024;

fn matches_query(grant: &Grant, query: &GrantQuery) -> Result<bool> {
    let Some(pattern) = &grant.pattern else {
        return Ok(false);
    };
    let pin = &pattern.request;
    let (Some(TypedValue::Int(revision)), Some(TypedValue::Str(raw))) =
        (&pin.head.o, &pin.manifest.o)
    else {
        return Err(denied());
    };
    let hash = format!("{:x}", Sha256::digest(raw.as_bytes()));
    Ok(pin.head.graph == query.request_graph
        && pin.head.s == query.request_id
        && *revision == query.request_revision
        && hash == query.manifest_sha256
        && grant.answer.graph == query.answer_graph
        && grant.answer.store_id == query.audience
        && grant.signer == query.signer)
}

impl Store {
    /// Read the stored terms, including expired and revoked grants. Multiple
    /// bindings cannot be disambiguated by the public fields, so refuse them.
    pub fn attest_grant_terms(&self, query: GrantQuery) -> Result<Option<GrantTerms>> {
        let mut stmt = self.conn.prepare(
            "SELECT payload,id,revision,principal,credential_id,proposal_sha256,
                    valid_from,valid_until,revoked FROM attest_gateway_grants LIMIT ?1",
        )?;
        let mut rows = stmt.query([MAX_ROWS + 1])?;
        let mut remaining = MAX_BYTES;
        let mut found = None;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            count += 1;
            if count > MAX_ROWS {
                return Err(denied());
            }
            let raw = row.get_ref(0)?.as_str().map_err(|_| denied())?;
            remaining = remaining.checked_sub(raw.len()).ok_or_else(denied)?;
            let grant: Grant = serde_json::from_str(raw).map_err(|_| denied())?;
            grant.validate_with_cap(MAX_LIFETIME_SECS)?;
            if row.get::<_, String>(1)? != grant.id
                || row.get::<_, i64>(2)? != grant.revision as i64
                || row.get::<_, String>(3)? != grant.principal
                || row.get::<_, String>(4)? != grant.credential_id
                || row.get::<_, String>(5)? != grant.proposal_sha256
                || row.get::<_, i64>(6)? != grant.valid_from as i64
                || row.get::<_, i64>(7)? != grant.valid_until as i64
                || row.get::<_, i64>(8)? != i64::from(grant.revoked)
            {
                return Err(denied());
            }
            if matches_query(&grant, &query)? {
                if found.is_some() {
                    return Err(denied());
                }
                found = Some((grant.valid_from, grant.valid_until, grant.revoked));
            }
        }
        Ok(found.map(|(valid_from, valid_until, revoked)| GrantTerms {
            query,
            valid_from,
            valid_until,
            revoked,
        }))
    }
}
