//! Shared, exact diagnostics for retryable composed-read capture contention.
use super::Error;

/// Another operation holds a selected participant's commit fence.
pub const COMMIT_FENCE: &str = "graph owner: strict participant commit fence occupied";
/// Every reserved participant reader is occupied.
pub const READ_POOL: &str = "graph owner: strict participant read pool occupied";
/// Every reserved reader of one owner is occupied.
pub const OWNER_POOL: &str = "graph owner: owner read pool full; no writer fallback";
/// Every reserved composition connection is occupied.
pub const COMPOSITION_POOL: &str =
    "graph-set composition refused: composition connection pool occupied";
/// ROOT committed between the participant and attached snapshots.
pub const ROOT_CUT: &str =
    "graph-set composition refused: legacy committed cut changed during capture";

/// Retry only known capture races, never a missing owner or an authority denial.
pub fn is_transient(error: &Error) -> bool {
    matches!(error, Error::PolicyDenied(message)
        if matches!(message.as_str(), COMMIT_FENCE | READ_POOL | OWNER_POOL | COMPOSITION_POOL | ROOT_CUT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_capture_reasons_are_retryable() {
        for reason in [
            COMMIT_FENCE,
            READ_POOL,
            OWNER_POOL,
            COMPOSITION_POOL,
            ROOT_CUT,
        ] {
            assert!(is_transient(&Error::PolicyDenied(reason.into())));
            assert!(!is_transient(&Error::PolicyDenied(format!(
                "foreign: {reason}"
            ))));
            assert!(!is_transient(&Error::Store(reason.into())));
        }
        for reason in [
            "owner unavailable",
            "composed read denied",
            "strict capture deadline expired",
        ] {
            assert!(!is_transient(&Error::PolicyDenied(reason.into())));
        }
    }
}
