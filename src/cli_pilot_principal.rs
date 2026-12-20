//! CLI principal verification for `pilot enroll` and `pilot retire`.
//!
//! The infrastructure-identity scoped registry is the server's
//! `[quipu.server] scoped_writer_credentials_file`: a verifier-only JSON file
//! whose entries each name a `principal` IRI. It is enabled when the witness
//! configuration (a full server config) names it, or when the operator passes
//! `--identity-registry FILE`. Once enabled, every CLI principal must be one
//! the registry lists, or the verb refuses before any read of the witness or
//! any local write. While it is disabled the CLI strings are still accepted,
//! and the receipt says, verbatim, that they were not verified.
use quipu::crew_credentials::CredentialRegistry;
use serde_json::{Value as Json, json};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Upper bound on the registry file, the same as the server's own loader.
const MAX_REGISTRY_BYTES: u64 = 1024 * 1024;

/// The audience every scoped-writer registry entry is bound to.
const AUDIENCE: &str = "quipu";

/// Recorded verbatim in the receipt when no registry is enabled.
pub(super) const UNVERIFIED: &str = "principal unverified: no infrastructure-identity scoped \
registry is enabled, so the CLI principal strings were accepted as given and were not checked \
against any registry";

/// Pick the enabled registry, if any. The witness configuration's own
/// `scoped_writer_credentials_file` and an explicit `--identity-registry`
/// must agree when both are present.
pub(super) fn registry_path(
    configured: Option<PathBuf>,
    flag: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    let flag = flag.map(PathBuf::from);
    match (configured, flag) {
        (Some(a), Some(b)) if a != b => Err(
            "--identity-registry differs from the witness configuration's \
             scoped_writer_credentials_file"
                .into(),
        ),
        (a, b) => Ok(a.or(b)),
    }
}

fn load(path: &Path) -> Result<CredentialRegistry, String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|_| "identity registry cannot be inspected".to_string())?;
    if !meta.file_type().is_file() {
        return Err("identity registry is a symlink or not a regular file".into());
    }
    if meta.permissions().mode() & 0o022 != 0 {
        return Err("identity registry is writable by group or other".into());
    }
    if meta.len() > MAX_REGISTRY_BYTES {
        return Err("identity registry exceeds its size bound".into());
    }
    let bytes = std::fs::read(path).map_err(|_| "identity registry cannot be read".to_string())?;
    // Parse errors never echo file contents.
    CredentialRegistry::parse_scoped(&bytes, AUDIENCE)
        .map_err(|e| format!("identity registry: {e}"))
}

/// Check each `(flag, principal)` against the enabled registry, or record
/// that they were unverified. Refusals name the flag, never the value.
pub(super) fn verify(registry: Option<&Path>, principals: &[(&str, &str)]) -> Result<Json, String> {
    let named: serde_json::Map<String, Json> = principals
        .iter()
        .map(|(flag, value)| ((*flag).to_string(), json!(value)))
        .collect();
    let Some(path) = registry else {
        return Ok(json!({"state": "unverified", "note": UNVERIFIED, "principals": named}));
    };
    let registry = load(path)?;
    for (flag, principal) in principals {
        if !registry.lists_principal(principal) {
            return Err(format!(
                "{flag} is not listed in the infrastructure-identity scoped registry"
            ));
        }
    }
    Ok(json!({
        "state": "verified",
        "registry": path.display().to_string(),
        "principals": named,
    }))
}
