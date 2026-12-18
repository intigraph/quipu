//! Heavy-read admission validation, split from `config.rs` for the
//! file-size ratchet.

use super::ServerConfig;

impl ServerConfig {
    /// Validate against actual usable ordinary readers, after point reservation.
    ///
    /// # Errors
    /// Returns an error for unsupported operations or a cap that cannot leave
    /// at least one ordinary reader free for other operations.
    pub fn validate_heavy_reads(&self, ordinary_readers: usize) -> std::result::Result<(), String> {
        if self.heavy_read_operations.is_empty() {
            return Ok(());
        }
        for (index, operation) in self.heavy_read_operations.iter().enumerate() {
            if !crate::request_usage::request_label(operation) {
                return Err(format!(
                    "heavy_read_operations: {operation:?} is not a valid declared label \
                     ([a-z][a-z0-9._-]{{0,63}})"
                ));
            }
            if self.heavy_read_operations[..index].contains(operation) {
                return Err(format!(
                    "heavy_read_operations: {operation:?} is listed twice"
                ));
            }
        }
        if self.heavy_read_permits == 0 || self.heavy_read_permits >= ordinary_readers {
            return Err("heavy reads require 0 < heavy_read_permits < ordinary_readers".into());
        }
        Ok(())
    }
}
