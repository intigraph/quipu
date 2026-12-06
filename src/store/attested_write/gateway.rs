//! Gateway policy is checked under the SAME native writer barrier as the nonce.
use std::collections::BTreeMap;

use crate::attest_gateway::Grant;
use crate::crew_credentials::CrewPrincipal;

use super::*;

mod selection;

impl Store {
    /// Configure this store connection; server and owner CLI load the same policy.
    pub fn set_attest_gateway_max_lifetime_secs(&mut self, cap: u64) -> Result<()> {
        if !(1..=crate::attest_gateway::MAX_LIFETIME_SECS).contains(&cap) {
            return Err(crate::writer_scope::denied());
        }
        self.attest_gateway_max_lifetime_secs = cap;
        Ok(())
    }

    /// Owner-local policy read-back; never exported as RDF or an HTTP route.
    pub fn attest_gateway_grant_status(&self, id: &str) -> Result<Option<Grant>> {
        let payload: Option<String> = self
            .conn
            .query_row(
                "SELECT payload FROM attest_gateway_grants WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        payload
            .map(|p| serde_json::from_str(&p).map_err(|_| crate::writer_scope::denied()))
            .transpose()
    }

    fn gateway_instances(
        &self,
        grant: &Grant,
    ) -> Result<BTreeMap<String, crate::writer_scope::GraphInstance>> {
        std::iter::once(&grant.answer)
            .chain(&grant.context)
            .map(|pin| Ok((pin.graph.clone(), self.writer_graph_instance(&pin.graph)?)))
            .collect()
    }

    /// Operator-only immutable revision. No HTTP/MCP enrollment surface.
    /// Revocation remains possible after expiry or graph replacement.
    pub fn attest_gateway_grant_apply(
        &mut self,
        grant: &Grant,
        proposal: Option<&Proposal>,
    ) -> Result<()> {
        if crate::transaction_auth::current_identity().is_some() || !self.conn.is_autocommit() {
            return Err(crate::writer_scope::denied());
        }
        self.ensure_ownership_writable()?;
        grant.validate_with_cap(self.attest_gateway_max_lifetime_secs)?;
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let result = (|| {
            if !grant.revoked {
                let proposal = proposal.ok_or_else(crate::writer_scope::denied)?;
                grant.check_with_cap(
                    &CrewPrincipal {
                        iri: grant.principal.clone(),
                        credential_id: grant.credential_id.clone(),
                    },
                    proposal,
                    &self.gateway_instances(grant)?,
                    crate::time::epoch_secs(),
                    self.attest_gateway_max_lifetime_secs,
                )?;
                self.attest_scope(proposal)?;
                self.gateway_manifest(grant)?;
                let other = self.gateway_conflict(grant)?;
                if other {
                    return Err(crate::writer_scope::denied());
                }
            }
            let previous: Option<i64> = self
                .conn
                .query_row(
                    "SELECT revision FROM attest_gateway_grants WHERE id=?1",
                    [&grant.id],
                    |r| r.get(0),
                )
                .optional()?;
            if previous.is_some_and(|r| r >= grant.revision as i64) {
                return Err(crate::writer_scope::denied());
            }
            self.conn.execute(
                "INSERT INTO attest_gateway_grants VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,principal=excluded.principal,credential_id=excluded.credential_id,proposal_sha256=excluded.proposal_sha256,valid_from=excluded.valid_from,valid_until=excluded.valid_until,revoked=excluded.revoked,payload=excluded.payload",
                params![grant.id,grant.revision as i64,grant.principal,grant.credential_id,grant.proposal_sha256,grant.valid_from as i64,grant.valid_until as i64,grant.revoked,serde_json::to_string(grant).map_err(|_|crate::writer_scope::denied())?])?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                let committed =
                    crate::store::release::settle(&self.conn, self.conn.execute_batch("COMMIT"));
                if committed.is_err() {
                    let _ = self.conn.execute_batch("ROLLBACK");
                }
                committed.map_err(Error::from)
            }
            Err(error) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(error)
            }
        }
    }

    pub(super) fn attest_gateway_authorize(
        &mut self,
        proposal: &Proposal,
    ) -> Result<Option<Grant>> {
        let Some(principal) = crate::attest_gateway::carrier::current()? else {
            return Ok(None);
        };
        if self.conn.is_autocommit() {
            return Err(crate::writer_scope::denied());
        }
        let grant = self.gateway_select(&principal, proposal)?;
        let grant = grant.ok_or_else(crate::writer_scope::denied)?;
        self.gateway_manifest(&grant)?;
        Ok(Some(grant))
    }

    /// Last check before native RELEASE; no lease survives that transaction.
    pub(super) fn attest_gateway_recheck(&mut self, proof: Option<&Grant>) -> Result<()> {
        let gateway = crate::transaction_auth::current_identity()
            .is_some_and(|i| i.auth_class == "attest_gateway");
        let Some(proof) = proof else {
            return if gateway {
                Err(crate::writer_scope::denied())
            } else {
                Ok(())
            };
        };
        let identity =
            crate::transaction_auth::current_identity().ok_or_else(crate::writer_scope::denied)?;
        let payload: Option<String> = self
            .conn
            .query_row(
                "SELECT payload FROM attest_gateway_grants WHERE id=?1",
                [&proof.id],
                |r| r.get(0),
            )
            .optional()?;
        let current: Grant =
            serde_json::from_str(&payload.ok_or_else(crate::writer_scope::denied)?)
                .map_err(|_| crate::writer_scope::denied())?;
        let now = crate::time::epoch_secs();
        if !gateway
            || self.conn.is_autocommit()
            || current != *proof
            || current.revoked
            || identity.principal != current.principal
            || identity.credential_id.as_deref() != Some(current.credential_id.as_str())
            || now < current.valid_from
            || now >= current.valid_until
            || self.gateway_instances(&current)?
                != std::iter::once(&current.answer)
                    .chain(&current.context)
                    .map(|pin| (pin.graph.clone(), pin.clone()))
                    .collect()
        {
            return Err(crate::writer_scope::denied());
        }
        current.check_common_with_cap(
            &CrewPrincipal {
                iri: identity.principal,
                credential_id: identity
                    .credential_id
                    .ok_or_else(crate::writer_scope::denied)?,
            },
            &self.gateway_instances(&current)?,
            now,
            self.attest_gateway_max_lifetime_secs,
        )?;
        self.gateway_manifest(&current)?;
        Ok(())
    }
}

impl Store {
    fn gateway_manifest(&mut self, grant: &Grant) -> Result<()> {
        if let Some(pattern) = &grant.pattern {
            self.attest_check_expect(&[
                pattern.request.head.clone(),
                pattern.request.manifest.clone(),
            ])?;
        }
        Ok(())
    }

    /// Reservation is committed with challenge insertion. It is intentionally
    /// never released by a failed/expired commit: the operator must explicitly
    /// replace the grant revision. Lost responses recover by nonce receipt.
    pub(super) fn attest_gateway_reserve(&self, grant: Option<&Grant>, nonce: &str) -> Result<()> {
        if let Some(grant) = grant {
            self.conn.execute("INSERT INTO attest_gateway_uses(grant_id,revision,nonce,consumed) VALUES(?1,?2,?3,0)",
                params![grant.id,grant.revision as i64,nonce])?;
        }
        Ok(())
    }

    pub(super) fn attest_gateway_bind(&self, grant: Option<&Grant>, nonce: &str) -> Result<()> {
        if let Some(grant) = grant {
            let valid: bool = self.conn.query_row("SELECT EXISTS(SELECT 1 FROM attest_gateway_uses WHERE grant_id=?1 AND revision=?2 AND nonce=?3 AND consumed=0)",
                params![grant.id,grant.revision as i64,nonce], |r| r.get(0))?;
            if !valid {
                return Err(crate::writer_scope::denied());
            }
        } else {
            // An operator cannot bypass the stored gateway grant's revocation
            // or replacement by committing its challenge on the ordinary path.
            let gateway: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM attest_gateway_uses WHERE nonce=?1)",
                [nonce],
                |r| r.get(0),
            )?;
            if gateway {
                return Err(crate::writer_scope::denied());
            }
        }
        Ok(())
    }

    pub(super) fn attest_gateway_consume(&self, grant: Option<&Grant>, nonce: &str) -> Result<()> {
        if let Some(grant) = grant
            && self.conn.execute("UPDATE attest_gateway_uses SET consumed=1 WHERE grant_id=?1 AND revision=?2 AND nonce=?3 AND consumed=0",
                params![grant.id,grant.revision as i64,nonce])? != 1
        {
            return Err(crate::writer_scope::denied());
        }
        Ok(())
    }
}
