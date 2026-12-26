//! Which challenges a grant revision has open, and which one was committed.
//!
//! One `attest_gateway_uses` row per challenge: `consumed=0` is open,
//! `consumed=1` is the one admitted commit. Issuing a challenge spends
//! nothing, so a dismissed prompt or a reopened page can ask again. The store
//! admits a single committed row per grant revision by a unique index.
//! Every method here runs inside the native writer savepoint.
use rusqlite::{Transaction, TransactionBehavior};

use super::*;

/// Open challenges one grant revision may have. Each ends by itself after
/// `CHALLENGE_SECS`, so a full set clears with time.
const MAX_OPEN: i64 = 16;

const TABLE: &str = "CREATE TABLE IF NOT EXISTS attest_gateway_uses (
       grant_id TEXT NOT NULL, revision INTEGER NOT NULL,
       nonce TEXT NOT NULL PRIMARY KEY, consumed INTEGER NOT NULL DEFAULT 0);
     CREATE UNIQUE INDEX IF NOT EXISTS attest_gateway_committed
       ON attest_gateway_uses(grant_id,revision) WHERE consumed=1;
     CREATE INDEX IF NOT EXISTS attest_gateway_open
       ON attest_gateway_uses(grant_id,revision) WHERE consumed=0;";

/// Earlier versions keyed the table by grant revision, so the first challenge
/// used the grant up. Rebuild it under the new key with every row unchanged.
/// Names and columns stay the same: the version before opens and uses the
/// changed table, and the unique index still stops a second commit there.
/// Layers are already attached here, so the key is asked for in `main`: without
/// the name SQLite answers from an old layer when `main` has no table yet.
pub(in crate::store::attested_write) fn migrate(conn: &rusqlite::Connection) -> Result<()> {
    let keyed_by_grant = || -> rusqlite::Result<bool> {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('attest_gateway_uses','main')
             WHERE name='grant_id' AND pk>0)",
            [],
            |r| r.get(0),
        )
    };
    if keyed_by_grant()? {
        let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
        // Another opener may have rebuilt it while this one waited.
        if keyed_by_grant()? {
            tx.execute_batch(&format!(
                "CREATE TEMP TABLE attest_gateway_uses_kept AS
                   SELECT grant_id,revision,nonce,consumed FROM main.attest_gateway_uses;
                 DROP TABLE main.attest_gateway_uses;
                 {TABLE}
                 INSERT INTO main.attest_gateway_uses(grant_id,revision,nonce,consumed)
                   SELECT grant_id,revision,nonce,consumed FROM temp.attest_gateway_uses_kept;
                 DROP TABLE temp.attest_gateway_uses_kept;"
            ))?;
        }
        tx.commit()?;
    }
    conn.execute_batch(TABLE)?;
    Ok(())
}

impl Store {
    /// A grant revision with a committed challenge is used up for good.
    pub(in crate::store::attested_write) fn attest_gateway_unused(
        &self,
        grant: Option<&Grant>,
    ) -> Result<()> {
        if let Some(grant) = grant {
            let used: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM attest_gateway_uses WHERE grant_id=?1 AND revision=?2 AND consumed=1)",
                params![grant.id, grant.revision as i64],
                |r| r.get(0),
            )?;
            if used {
                return Err(refuse("this grant was already signed"));
            }
        }
        Ok(())
    }

    /// Record one more open challenge; those already open stay valid. Expired
    /// ones of every grant are removed first, so they neither count nor stay.
    pub(in crate::store::attested_write) fn attest_gateway_reserve(
        &self,
        grant: Option<&Grant>,
        nonce: &str,
    ) -> Result<()> {
        let Some(grant) = grant else {
            return Ok(());
        };
        let time = now()?;
        self.conn.execute(
            "DELETE FROM attest_challenges WHERE consumed=0
             AND nonce IN (SELECT nonce FROM attest_gateway_uses WHERE consumed=0)
             AND json_extract(CAST(data AS TEXT),'$.expires_at')<=?1",
            [time],
        )?;
        self.conn.execute(
            "DELETE FROM attest_gateway_uses WHERE consumed=0 AND NOT EXISTS
             (SELECT 1 FROM attest_challenges c WHERE c.nonce=attest_gateway_uses.nonce)",
            [],
        )?;
        let (open, first_end): (i64, Option<i64>) = self.conn.query_row(
            "SELECT COUNT(*),MIN(json_extract(CAST(c.data AS TEXT),'$.expires_at'))
             FROM attest_gateway_uses u JOIN attest_challenges c ON c.nonce=u.nonce
             WHERE u.grant_id=?1 AND u.revision=?2 AND u.consumed=0",
            params![grant.id, grant.revision as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if open >= MAX_OPEN {
            let wait = first_end.map_or(CHALLENGE_SECS, |end| end - time);
            return Err(refuse(&format!(
                "too many open challenges for this grant; retry in {wait} seconds"
            )));
        }
        self.conn.execute(
            "INSERT INTO attest_gateway_uses(grant_id,revision,nonce,consumed) VALUES(?1,?2,?3,0)",
            params![grant.id, grant.revision as i64, nonce],
        )?;
        Ok(())
    }

    pub(in crate::store::attested_write) fn attest_gateway_bind(
        &self,
        grant: Option<&Grant>,
        nonce: &str,
    ) -> Result<()> {
        if let Some(grant) = grant {
            self.attest_gateway_unused(Some(grant))?;
            let valid: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM attest_gateway_uses WHERE grant_id=?1 AND revision=?2 AND nonce=?3 AND consumed=0)",
                params![grant.id, grant.revision as i64, nonce],
                |r| r.get(0),
            )?;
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

    /// The one commit of a grant revision. `attest_gateway_committed` refuses
    /// a second one even if a caller skipped the check above.
    pub(in crate::store::attested_write) fn attest_gateway_consume(
        &self,
        grant: Option<&Grant>,
        nonce: &str,
    ) -> Result<()> {
        if let Some(grant) = grant
            && self.conn.execute(
                "UPDATE attest_gateway_uses SET consumed=1 WHERE grant_id=?1 AND revision=?2 AND nonce=?3 AND consumed=0",
                params![grant.id, grant.revision as i64, nonce],
            )? != 1
        {
            return Err(crate::writer_scope::denied());
        }
        Ok(())
    }
}
