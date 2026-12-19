//! Snapshot capture and common-cut verification for a composition checkout.
use super::*;

impl Checkout {
    /// Verify that ROOT did not commit between the participant snapshot and
    /// this checkout's snapshot. Every routed owner is still fenced, so a
    /// matching ROOT coordinate proves one common committed cut. A race
    /// refuses rather than silently mixing snapshots or waiting for a writer.
    pub(crate) fn verify_legacy_cut(&self, reads: &[CapturedRead<'_>]) -> Result<()> {
        let Some(root) = reads.iter().find(|read| read.legacy) else {
            return Ok(());
        };
        let store = self.store();
        if store.conn.is_autocommit()
            || store.store_id()? != root.route.store_id
            || store.log_epoch()? != root.route.log_epoch
            || store.latest_tx_id()? != root.local_tx
            || store.local_term_space()? != root.store.local_term_space()?
        {
            return Err(Error::PolicyDenied(
                crate::error::capture_contention::ROOT_CUT.into(),
            ));
        }
        Ok(())
    }

    /// ATTACH the selected routed files and begin ONE read snapshot across
    /// `main` and every attachment. The caller holds routed commit fences
    /// and verifies the legacy coordinate before exposing this strict cut.
    pub(crate) fn begin(&mut self, mounts: &[Mount]) -> Result<()> {
        self.begin_inner(
            mounts,
            #[cfg(test)]
            &mut Default::default(),
        )
    }

    fn begin_inner(
        &mut self,
        mounts: &[Mount],
        #[cfg(test)] elapsed: &mut std::time::Duration,
    ) -> Result<()> {
        if !self.aliases.is_empty() || !self.store().conn.is_autocommit() {
            return Err(refused("checkout already began a snapshot"));
        }
        if mounts.len() > self.max_attached {
            return Err(refused(&format!(
                "selection needs {} attached files, over the attachment limit of {}",
                mounts.len(),
                self.max_attached
            )));
        }
        let attachments: Vec<Attachment> = mounts
            .iter()
            .map(|m| Attachment::read_only(&m.alias, &m.path))
            .collect();
        // Record aliases first so a failed ATTACH is still detached on drop.
        self.aliases = mounts.iter().map(|m| m.alias.clone()).collect();
        self.files = mounts
            .iter()
            .map(|m| (m.store_id.clone(), m.alias.clone()))
            .collect();
        let conn = &self.store().conn;
        #[cfg(test)]
        let start = std::time::Instant::now();
        let attached = attach::attach_all(conn, &attachments);
        #[cfg(test)]
        {
            *elapsed = start.elapsed();
        }
        attached?;
        for alias in &self.aliases {
            conn.execute_batch(&format!("PRAGMA {alias}.cache_size=-{ATTACHED_CACHE_KIB}"))?;
        }
        let local = crate::store::local_term_space(conn)?;
        attach::verify_attached_schema(conn, &attachments, local)?;
        conn.execute_batch("BEGIN DEFERRED")?;
        // Touching each schema starts its snapshot now, under the fences.
        let mut schemas = vec!["main".to_owned()];
        schemas.extend(self.aliases.iter().cloned());
        for schema in &schemas {
            conn.query_row(
                &format!("SELECT count(*) FROM {schema}.terms WHERE id = 0"),
                [],
                |_| Ok(()),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "composition_profile_tests.rs"]
mod profile;
