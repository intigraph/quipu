//! Indexed request selection, bounded by the native proposal expectation budget.
use super::*;

impl Store {
    fn gateway_rows(
        &self,
        principal: &str,
        credential: &str,
        request: &str,
        revision: i64,
        exclude: &str,
    ) -> Result<Vec<String>> {
        let mut statement = self.conn.prepare(
            "SELECT payload FROM attest_gateway_grants WHERE principal=?1 AND credential_id=?2
             AND COALESCE(json_extract(payload,'$.pattern.request.head.s'),'')=?3
             AND COALESCE(json_extract(payload,'$.pattern.request.head.o.value'),0)=?4
             AND revoked=0 AND valid_until>?5 AND id<>?6 LIMIT 2",
        )?;
        Ok(statement
            .query_map(
                params![
                    principal,
                    credential,
                    request,
                    revision,
                    crate::time::epoch_secs() as i64,
                    exclude
                ],
                |r| r.get(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(super) fn gateway_conflict(&self, grant: &Grant) -> Result<bool> {
        let Some(pattern) = &grant.pattern else {
            return Ok(self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM attest_gateway_grants WHERE principal=?1 AND credential_id=?2 AND id<>?3 AND revoked=0 AND valid_until>?4)",
                params![grant.principal,grant.credential_id,grant.id,crate::time::epoch_secs() as i64], |r| r.get(0))?);
        };
        let Some(TypedValue::Int(revision)) = &pattern.request.head.o else {
            return Err(crate::writer_scope::denied());
        };
        for (request, revision) in [("", 0), (pattern.request.head.s.as_str(), *revision)] {
            if !self
                .gateway_rows(
                    &grant.principal,
                    &grant.credential_id,
                    request,
                    revision,
                    &grant.id,
                )?
                .is_empty()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn gateway_select(
        &self,
        principal: &CrewPrincipal,
        proposal: &Proposal,
    ) -> Result<Option<Grant>> {
        let mut keys = std::collections::BTreeSet::from([("", 0)]);
        for expect in &proposal.expect {
            if let Some(TypedValue::Int(revision)) = &expect.o {
                keys.insert((expect.s.as_str(), *revision));
            }
        }
        let mut accepted = None;
        for (request, revision) in keys {
            let rows = self.gateway_rows(
                &principal.iri,
                &principal.credential_id,
                request,
                revision,
                "",
            )?;
            if rows.len() > 1 {
                return Err(crate::writer_scope::denied());
            }
            for payload in rows {
                let grant: Grant =
                    serde_json::from_str(&payload).map_err(|_| crate::writer_scope::denied())?;
                if grant
                    .check_with_cap(
                        principal,
                        proposal,
                        &self.gateway_instances(&grant)?,
                        crate::time::epoch_secs(),
                        self.attest_gateway_max_lifetime_secs,
                    )
                    .is_ok()
                {
                    if accepted.is_some() {
                        return Err(crate::writer_scope::denied());
                    }
                    accepted = Some(grant);
                }
            }
        }
        Ok(accepted)
    }
}
