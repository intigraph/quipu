//! Typed transport for native mini lifecycle reasons; no new admission rules.
use crate::store::graph_owner::mini_fork::{
    MiniForkRefusal, local::LocalRefusal, merge::MergeRefusal, retire::RetireRefusal,
};

#[path = "mini_quipu_input.rs"]
mod input;
pub use input::InputCause;

/// Native refusal family. Unclassified diagnostics stay unclassified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Registration admission.
    Fork(MiniForkRefusal),
    /// Local member or cursor admission.
    Local(LocalRefusal),
    /// Merge admission.
    Merge(MergeRefusal),
    /// Retirement admission.
    Retire(RetireRefusal),
    /// A write or selection is outside the registered members.
    MembershipMismatch,
    /// A file or owner does not have the expected identity.
    WrongOwner,
    /// A retired mini cannot be written again.
    RetiredFence,
    /// Materialization does not preserve the pinned shapes.
    ShapePinDrift,
    /// Materialization does not preserve the base digest.
    DigestDrift,
    /// A decision names an invalid slot.
    InvalidDecision,
    /// A cursor is outside this store's transaction range.
    CursorRange,
    /// Invalid native input without a more specific reason.
    Invalid,
    /// Invalid native input with an exact, credential-free branch.
    InvalidInput(InputCause),
    /// The requested destination or a sidecar already exists.
    DestinationExists,
    /// A path is outside the protected regular-file namespace.
    ConfinedPath,
    /// Cleanup did not prove removal; a write outcome is unknown.
    CleanupUnknown,
    /// An exclusive recovery lease fences this registration.
    RecoveryFenced,
    /// Recovery lease admission or completion refused.
    RecoveryLease,
}

impl Refusal {
    /// Stable native reason code. This does not infer a reason from a message.
    pub fn code(self) -> &'static str {
        match self {
            Self::Fork(r) => r.code(),
            Self::Local(r) => r.code(),
            Self::Merge(r) => r.code(),
            Self::Retire(r) => r.code(),
            Self::MembershipMismatch => "membership-mismatch",
            Self::WrongOwner => "wrong-owner",
            Self::RetiredFence => "retired-writer-fenced",
            Self::ShapePinDrift => "shape-pin-drift",
            Self::DigestDrift => "digest-drift",
            Self::InvalidDecision => "invalid-decision-slot",
            Self::CursorRange => "cursor-range",
            Self::Invalid | Self::InvalidInput(_) => "invalid-mini-input",
            Self::DestinationExists => "destination-exists",
            Self::ConfinedPath => "confined-path",
            Self::CleanupUnknown => "cleanup-unknown",
            Self::RecoveryFenced => "recovery-fenced",
            Self::RecoveryLease => "recovery-lease-refused",
        }
    }

    /// Bounded explanation from typed native data, never parsed diagnostics.
    pub fn detail(self) -> &'static str {
        match self {
            Self::InvalidInput(cause) => cause.detail(),
            _ => self.code(),
        }
    }

    pub(crate) fn error(self, message: impl Into<String>) -> crate::Error {
        crate::Error::MiniQuipuRefused {
            reason: self,
            message: message.into(),
        }
    }
}

impl crate::Error {
    /// Return the native reason when one is known; never parse diagnostics.
    pub fn mini_quipu_refusal(&self) -> Option<Refusal> {
        match self {
            Self::MiniQuipuRefused { reason, .. } => Some(*reason),
            _ => None,
        }
    }
}
