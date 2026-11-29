//! Historical semantic results must not silently substitute survivors for loss.
use rusqlite::{OptionalExtension, params};

use crate::{Error, Result, Store};

impl Store {
    /// Fail closed for a temporal embedding read before the retained boundary.
    /// Current reads and fact/keyword history do not depend on vector retention.
    pub(crate) fn ensure_vector_history_at(&self, valid_at: Option<&str>) -> Result<()> {
        let Some(at) = valid_at else { return Ok(()) };
        let state: Option<(Option<f64>, f64)> = self
            .conn
            .query_row(
                "SELECT julianday(?1), retained_from_jd FROM vector_retention_state WHERE id = 1",
                params![at],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|_| {
                Error::CannotVerify(
                    "embedding history UNKNOWN: retention metadata is unavailable".into(),
                )
            })?;
        if let Some((at, boundary)) = state {
            let at = at.filter(|value| value.is_finite()).ok_or_else(|| {
                Error::CannotVerify("embedding history UNKNOWN: valid_at is not an instant".into())
            })?;
            if !boundary.is_finite() || at < boundary {
                return Err(Error::CannotVerify(
                    "embedding history UNKNOWN: valid_at precedes the retained embedding window; \
                     surviving or neighbouring embeddings cannot prove historical matches"
                        .into(),
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
