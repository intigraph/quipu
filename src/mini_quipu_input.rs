//! Credential-free, bounded native input refusal causes. No caller values.

/// The exact native branch that refused mini input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputCause {
    /// name, identity, epoch and timestamp are required.
    RequiredFields,
    /// graph set is empty or exceeds its bound.
    GraphSetBound,
    /// duplicate graph-set member.
    DuplicateMember,
    /// a fork needs at least one writable member.
    WritableRequired,
    /// no registry entry to remove.
    RegistryAbsent,
    /// the registry entry to remove is absent or not open.
    RegistryNotOpen,
    /// writable members are routed; record on their owner.
    RoutedOwner,
    /// member graph is absent from the home owner.
    HomeMemberAbsent,
    /// base row budget exceeded.
    BaseRowBound,
    /// bounded base intervals unsupported.
    BoundedIntervals,
    /// member graph is absent.
    MemberAbsent,
    /// blank-node subjects are not copied into a mini-Quipu.
    BlankSubject,
    /// the mini-Quipu path is not UTF-8.
    PathEncoding,
    /// invalid identity-qualified receipt cursor.
    ReceiptCursor,
    /// receipt belongs to a routed owner.
    ReceiptOwner,
    /// unsupported mini-Quipu schema; migrate with a writer before read-only status.
    StoreSchema,
    /// unsupported mini-Quipu registry entry schema.
    RegistrySchema,
    /// the mini-Quipu file is missing or unreadable.
    FileUnreadable,
    /// the mini-Quipu path must be a regular file, not a symlink.
    RegularFileRequired,
    /// the mini-Quipu has a WAL or unreadable WAL path; close its writer and checkpoint before read-only status.
    WalPresent,
    /// the opened mini-Quipu file moved or cannot be verified.
    FileMoved,
}

impl InputCause {
    /// Fixed explanation, never a path, credential or caller-supplied value.
    pub fn detail(self) -> &'static str {
        match self {
            Self::RequiredFields => "name, identity, epoch and timestamp are required",
            Self::GraphSetBound => "graph set is empty or exceeds its bound",
            Self::DuplicateMember => "duplicate graph-set member",
            Self::WritableRequired => "a fork needs at least one writable member",
            Self::RegistryAbsent => "no registry entry to remove",
            Self::RegistryNotOpen => "the registry entry to remove is absent or not open",
            Self::RoutedOwner => "writable members are routed; record on their owner",
            Self::HomeMemberAbsent => "member graph is absent from the home owner",
            Self::BaseRowBound => "base row budget exceeded",
            Self::BoundedIntervals => "bounded base intervals unsupported",
            Self::MemberAbsent => "member graph is absent",
            Self::BlankSubject => "blank-node subjects are not copied into a mini-Quipu",
            Self::PathEncoding => "the mini-Quipu path is not UTF-8",
            Self::ReceiptCursor => "invalid identity-qualified receipt cursor",
            Self::ReceiptOwner => "receipt belongs to a routed owner",
            Self::StoreSchema => {
                "unsupported mini-Quipu schema; migrate with a writer before read-only status"
            }
            Self::RegistrySchema => "unsupported mini-Quipu registry entry schema",
            Self::FileUnreadable => "the mini-Quipu file is missing or unreadable",
            Self::RegularFileRequired => {
                "the mini-Quipu path must be a regular file, not a symlink"
            }
            Self::WalPresent => {
                "the mini-Quipu has a WAL or unreadable WAL path; close its writer and checkpoint before read-only status"
            }
            Self::FileMoved => "the opened mini-Quipu file moved or cannot be verified",
        }
    }
}
